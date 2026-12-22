use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::warn;

pub(crate) const PENDING_PER_ADDRESS: usize = 32;
const IPV6_HOST_BITS: u32 = 64;

#[derive(Default)]
struct Waiting {
    places: usize,
    reported: bool,
}

type Rooms = Mutex<HashMap<IpAddr, Waiting>>;

pub(crate) struct Gate {
    limit: usize,
    rooms: Arc<Rooms>,
}

pub(crate) struct Place {
    address: IpAddr,
    rooms: Arc<Rooms>,
}

fn lock(rooms: &Rooms) -> MutexGuard<'_, HashMap<IpAddr, Waiting>> {
    rooms.lock().unwrap_or_else(PoisonError::into_inner)
}

fn origin(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let network = address.to_bits() >> IPV6_HOST_BITS << IPV6_HOST_BITS;
            IpAddr::V6(Ipv6Addr::from_bits(network))
        }
        address => address,
    }
}

impl Gate {
    pub(crate) fn new(limit: usize) -> Self {
        Gate {
            limit,
            rooms: Arc::default(),
        }
    }

    pub(crate) fn enter(&self, address: IpAddr) -> Option<Place> {
        let address = origin(address);
        let mut rooms = lock(&self.rooms);
        let waiting = rooms.entry(address).or_default();
        if self.limit > 0 && waiting.places >= self.limit {
            if !waiting.reported {
                waiting.reported = true;
                warn!(%address, limite = self.limit, "trop d'entrées en attente, connexions refusées");
            }
            return None;
        }
        waiting.places += 1;
        Some(Place {
            address,
            rooms: Arc::clone(&self.rooms),
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Entry::Occupied(mut waiting) = lock(&self.rooms).entry(self.address) {
            waiting.get_mut().places -= 1;
            if waiting.get().places == 0 {
                waiting.remove();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> IpAddr {
        address.parse().unwrap()
    }

    #[test]
    fn an_address_waits_its_turn_without_holding_the_others() {
        let gate = Gate::new(2);
        let first = gate.enter(at("192.0.2.1"));
        let second = gate.enter(at("::ffff:192.0.2.1"));
        assert!(first.is_some() && second.is_some());
        assert!(gate.enter(at("192.0.2.1")).is_none());
        assert!(gate.enter(at("192.0.2.2")).is_some());
        drop(first);
        assert!(gate.enter(at("192.0.2.1")).is_some());
        drop(second);
        assert!(lock(&gate.rooms).is_empty());
    }

    #[test]
    fn an_ipv6_network_counts_as_one_address() {
        let gate = Gate::new(1);
        let held = gate.enter(at("2001:db8:0:1::1"));
        assert!(held.is_some());
        assert!(gate.enter(at("2001:db8:0:1:ffff::2")).is_none());
        assert!(gate.enter(at("2001:db8:0:2::1")).is_some());
    }

    #[test]
    fn zero_lifts_the_limit() {
        let gate = Gate::new(0);
        let held: Vec<_> = (0..100).map(|_| gate.enter(at("192.0.2.1"))).collect();
        assert!(held.iter().all(Option::is_some));
    }
}
