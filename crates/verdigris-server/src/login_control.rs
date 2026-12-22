use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::timeout;
use tracing::warn;
use verdigris_protocol::Component;

use crate::announce_departure;
use crate::registry::{ControlMsg, Outbound, PlayerRegistry};

const DUPLICATE_BUDGET: Duration = Duration::from_secs(2);
const DISCONNECT_DUPLICATE_LOGIN: &str = "multiplayer.disconnect.duplicate_login";
const DISCONNECT_SERVER_FULL: &str = "multiplayer.disconnect.server_full";

pub(crate) fn duplicate_login() -> Component {
    Component::translate(DISCONNECT_DUPLICATE_LOGIN)
}

#[derive(Default)]
struct Pending {
    next: u64,
    logins: BTreeMap<u64, u128>,
}

#[derive(Clone, Default)]
pub(crate) struct Seats(Arc<Mutex<Pending>>);

pub(crate) struct Seat {
    seats: Seats,
    id: u64,
}

impl Seats {
    fn take(
        &self,
        uuid: u128,
        limit: Option<usize>,
        playing: impl FnOnce() -> Vec<u128>,
    ) -> Option<Seat> {
        let mut pending = self.0.lock().unwrap();
        if let Some(limit) = limit {
            let mut taken: HashSet<u128> = pending.logins.values().copied().collect();
            taken.extend(playing());
            taken.remove(&uuid);
            if taken.len() >= limit {
                return None;
            }
        }
        pending.logins.retain(|_, other| *other != uuid);
        let id = pending.next;
        pending.next += 1;
        pending.logins.insert(id, uuid);
        Some(Seat {
            seats: self.clone(),
            id,
        })
    }
}

impl Seat {
    pub(crate) fn settle<T>(self, enter: impl FnOnce() -> T) -> Option<T> {
        let mut pending = self.seats.0.lock().unwrap();
        pending.logins.remove(&self.id)?;
        Some(enter())
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.seats.0.lock() {
            pending.logins.remove(&self.id);
        }
    }
}

pub(crate) fn refusal(
    registry: &PlayerRegistry,
    uuid: u128,
    name: &str,
    address: IpAddr,
) -> Option<Component> {
    let op = registry.is_op(uuid, name);
    registry.access()?.refusal(uuid, op, address)
}

pub(crate) async fn admit(
    registry: &PlayerRegistry,
    uuid: u128,
    name: &str,
    address: IpAddr,
) -> Result<Seat, Box<Component>> {
    if let Some(reason) = refusal(registry, uuid, name, address) {
        return Err(Box::new(reason));
    }
    let limited = registry.access().is_some_and(|access| {
        let op = access.op(uuid);
        !op.is_some_and(|op| op.bypasses_player_limit)
    });
    let limit = limited.then(|| usize::try_from(registry.max_players()).unwrap_or(0));
    let seat = registry
        .seats
        .take(uuid, limit, || registry.uuids())
        .ok_or_else(|| Box::new(Component::translate(DISCONNECT_SERVER_FULL)))?;
    replace_session(registry, uuid).await;
    Ok(seat)
}

async fn replace_session(registry: &PlayerRegistry, uuid: u128) {
    let Some((entity_id, sender)) = registry.session_of(uuid) else {
        return;
    };
    let _ = sender.send(Outbound::Control(ControlMsg::Disconnect {
        reason: Box::new(duplicate_login()),
    }));
    let gone = registry.wait_until(|| !registry.owns(uuid, entity_id));
    if timeout(DUPLICATE_BUDGET, gone).await.is_ok() {
        return;
    }
    if let Some(departure) = registry.depart_entity(uuid, entity_id) {
        warn!(
            player = %departure.name,
            "session précédente sans réponse, retirée sans attendre son fichier joueur"
        );
        announce_departure(registry, uuid, &departure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::AccessLists;
    use std::net::Ipv4Addr;
    use std::path::Path;
    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::offline_uuid;

    #[tokio::test]
    async fn a_player_named_in_the_environment_enters_a_new_server() {
        let access = AccessLists::load(Path::new("dossier-absent"));
        let registry =
            PlayerRegistry::with_permissions("", 1, vec!["Chef".to_owned()], 0).with_access(access);
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let enter = |name: &'static str| admit(&registry, offline_uuid(name), name, address);
        assert!(enter("chef").await.is_ok());
        let refused = enter("Passant").await.err().unwrap();
        assert_eq!(
            *refused,
            Component::translate("multiplayer.disconnect.not_whitelisted")
        );
    }

    #[tokio::test]
    async fn a_session_that_does_not_answer_is_removed() {
        let registry = PlayerRegistry::with_permissions("", 1, Vec::new(), 0);
        let (sender, mut inbox) = unbounded_channel();
        registry.register(5, 40, (0.0, 0.0, 0.0), "Verdi".to_owned(), 0, 0, sender);
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let seat = admit(&registry, 5, "Verdi", address).await.ok().unwrap();
        assert!(matches!(
            inbox.try_recv(),
            Ok(Outbound::Control(ControlMsg::Disconnect { reason })) if *reason == duplicate_login()
        ));
        assert_eq!(registry.count(), 0);
        let (sender, _inbox) = unbounded_channel();
        seat.settle(|| registry.register(5, 41, (0.0, 0.0, 0.0), "Verdi".to_owned(), 0, 0, sender));
        assert!(
            registry.depart_entity(5, 40).is_none(),
            "l'ancien n'efface rien"
        );
        assert!(registry.owns(5, 41));
    }

    #[test]
    fn seats_count_players_and_pending_logins_once() {
        let seats = Seats::default();
        let alice = seats.take(1, Some(2), || vec![7]).unwrap();
        assert!(seats.take(2, Some(2), || vec![7]).is_none());
        assert!(seats.take(2, None, || vec![7]).is_some(), "sans limite");
        assert!(seats.take(2, Some(2), || vec![1]).is_some(), "même joueur");
        drop(alice);
        assert!(seats.take(2, Some(2), || vec![7]).is_some());
        assert!(seats.take(3, Some(0), Vec::new).is_none());
    }

    #[test]
    fn a_newer_login_takes_the_seat_of_the_same_player() {
        let seats = Seats::default();
        let first = seats.take(1, Some(1), Vec::new).unwrap();
        let second = seats.take(1, Some(1), Vec::new).unwrap();
        assert_eq!(first.settle(|| "premier"), None);
        assert_eq!(second.settle(|| "second"), Some("second"));
        assert!(seats.0.lock().unwrap().logins.is_empty());
    }

    #[test]
    fn a_replaced_seat_does_not_free_the_new_one() {
        let seats = Seats::default();
        let first = seats.take(1, Some(1), Vec::new).unwrap();
        let second = seats.take(1, Some(1), Vec::new).unwrap();
        drop(first);
        assert!(seats.take(2, Some(1), Vec::new).is_none());
        drop(second);
        assert!(seats.take(2, Some(1), Vec::new).is_some());
    }
}
