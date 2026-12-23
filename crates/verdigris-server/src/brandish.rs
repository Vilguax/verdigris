use tracing::debug;

use verdigris_protocol::combat::{cooldown_payload, packet_ids::clientbound as combat_ids};
use verdigris_protocol::combat_tables::combat_traits;
use verdigris_protocol::{GameMode, UseItem, item_name_of_id};

use crate::eating::{self, Hand};
use crate::player::{ItemSlot, PlayerState};
use crate::survival::{self, Noise, play_sound_to_others, send};
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, Session, publish_orientation};
use crate::{bow, crossbow, quiver, spear};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Raised {
    pub(crate) hand: Hand,
    pub(crate) item: i32,
    pub(crate) ticks: i32,
}

impl Raised {
    fn begin(player: &PlayerState, hand: Hand) -> Option<Self> {
        let held = hand.held(player)?;
        let traits = combat_traits(held.item, &held.components);
        let ready = player.mode != GameMode::Spectator
            && (traits.blocking.is_some()
                || traits.kinetic.is_some()
                || is_loadable(&held) && quiver::is_supplied(player))
            && !player.fighter.cooldowns.holds(held.item);
        ready.then_some(Raised {
            hand,
            item: held.item,
            ticks: 0,
        })
    }

    fn is_held(&self, player: &PlayerState) -> bool {
        let held = self.hand.held(player);
        player.mode != GameMode::Spectator && held.is_some_and(|held| held.item == self.item)
    }
}

fn is_loadable(held: &ItemSlot) -> bool {
    bow::is_bow(held.item)
        || crossbow::is_crossbow(held.item) && crossbow::charge_of(held).is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Cooldowns(Vec<(i32, i32)>);

impl Cooldowns {
    pub(crate) fn holds(&self, item: i32) -> bool {
        self.0.iter().any(|&(held, _)| held == item)
    }

    pub(crate) fn begin(&mut self, item: i32, ticks: i32) {
        self.0.retain(|&(held, _)| held != item);
        self.0.push((item, ticks));
    }

    fn tick(&mut self) -> Vec<i32> {
        let mut over = Vec::new();
        self.0.retain_mut(|(item, left)| {
            *left -= 1;
            if *left <= 0 {
                over.push(*item);
            }
            *left > 0
        });
        over
    }
}

fn war_cry(player: &PlayerState, hand: Hand) -> Option<String> {
    let held = hand.held(player)?;
    combat_traits(held.item, &held.components).kinetic?.sound
}

pub(crate) fn face(session: &mut Session<'_>, packet: &UseItem) {
    let aimed = packet.yaw.is_finite() && packet.pitch.is_finite();
    let hand = Hand::from_id(packet.hand).filter(|_| aimed && packet.sequence >= 0);
    if hand.is_some_and(|hand| hand.held(&session.player).is_some()) {
        session.player.yaw = packet.yaw;
        session.player.pitch = packet.pitch;
        publish_orientation(session);
    }
}

pub(crate) async fn release(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let raised = session.player.survival.raised;
    match raised.filter(|raised| raised.is_held(&session.player)) {
        Some(raised) if bow::is_bow(raised.item) => bow::release(session, raised),
        Some(raised) if crossbow::is_crossbow(raised.item) => crossbow::release(session, raised),
        _ => return eating::stop(stream, framing, session).await,
    }
    session.player.survival.let_go();
    false
}

pub(crate) async fn start(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    packet: &UseItem,
) -> bool {
    if packet.sequence < 0 || session.player.survival.is_using() {
        return false;
    }
    let Some(raised) =
        Hand::from_id(packet.hand).and_then(|hand| Raised::begin(&session.player, hand))
    else {
        return false;
    };
    debug!(player = %session.player.name, objet = raised.item, "objet levé");
    session.player.survival.using_item = raised.hand.flags();
    session.player.survival.raised = Some(raised);
    session.player.fighter.engagements.contacts.clear();
    if crossbow::is_crossbow(raised.item) {
        session.registry.cues.rearm();
    }
    if let Some(event) = war_cry(&session.player, raised.hand) {
        play_sound_to_others(session, Noise::of_player(&event));
    }
    survival::publish_data(stream, framing, session).await
}

pub(crate) async fn advance(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    if let Some(raised) = session.player.survival.raised {
        if raised.is_held(&session.player) {
            if spear::ram(stream, framing, session, raised).await {
                return true;
            }
            if crossbow::is_crossbow(raised.item) {
                crossbow::advance(session, raised);
            }
            session.player.survival.raised = Some(Raised {
                ticks: raised.ticks.saturating_add(1),
                ..raised
            });
        } else {
            session.player.survival.let_go();
        }
    }
    for item in session.player.fighter.cooldowns.tick() {
        if show_cooldown(stream, framing, item, 0).await {
            return true;
        }
    }
    false
}

pub(crate) async fn disable(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    ticks: i32,
) -> bool {
    let Some(raised) = session.player.survival.raised else {
        return false;
    };
    session.player.survival.let_go();
    session.player.fighter.cooldowns.begin(raised.item, ticks);
    show_cooldown(stream, framing, raised.item, ticks).await
}

async fn show_cooldown(stream: &mut TcpStream, framing: &Framing, item: i32, ticks: i32) -> bool {
    let Some(group) = item_name_of_id(item) else {
        return false;
    };
    let payload = cooldown_payload(group, ticks);
    send(stream, framing, combat_ids::COOLDOWN, &payload).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::{ItemStack, item_id_of_name};

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    #[test]
    fn bouclier_leve_dans_les_deux_mains() {
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        player.set_window_slot(45, ItemStack::new(id("shield"), 1));
        player.set_window_slot(36, ItemStack::new(id("diamond_sword"), 1));
        assert_eq!(Raised::begin(&player, Hand::Main), None);
        let raised = Raised::begin(&player, Hand::Off).unwrap();
        assert_eq!((raised.item, raised.ticks), (id("shield"), 0));
        assert!(raised.is_held(&player));
        player.fighter.cooldowns.begin(id("shield"), 2);
        assert_eq!(Raised::begin(&player, Hand::Off), None);
        player.set_window_slot(45, ItemStack::Empty);
        assert!(!raised.is_held(&player));
        player.set_window_slot(36, ItemStack::new(id("iron_spear"), 1));
        assert!(Raised::begin(&player, Hand::Main).is_some(), "lance levée");
        assert!(war_cry(&player, Hand::Main).is_some());
        player.mode = GameMode::Spectator;
        assert_eq!(Raised::begin(&player, Hand::Main), None);
        player.set_window_slot(45, ItemStack::new(id("shield"), 1));
        assert!(!raised.is_held(&player));
    }

    #[test]
    fn arc_leve_seulement_avec_une_munition() {
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        player.set_window_slot(36, ItemStack::new(id("bow"), 1));
        assert_eq!(Raised::begin(&player, Hand::Main), None);
        player.set_window_slot(20, ItemStack::new(id("tipped_arrow"), 1));
        assert!(Raised::begin(&player, Hand::Main).is_some());
        player.set_window_slot(20, ItemStack::Empty);
        player.mode = GameMode::Creative;
        assert!(Raised::begin(&player, Hand::Main).is_some());
    }

    #[test]
    fn recharge_comptee_en_ticks() {
        let mut cooldowns = Cooldowns::default();
        cooldowns.begin(7, 5);
        cooldowns.begin(7, 3);
        assert_eq!((cooldowns.tick(), cooldowns.tick()), (vec![], vec![]));
        assert!(cooldowns.holds(7));
        assert_eq!(cooldowns.tick(), [7]);
        assert!(!cooldowns.holds(7) && cooldowns.tick().is_empty());
    }
}
