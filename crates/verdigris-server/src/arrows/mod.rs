mod aim;
mod census;
mod flight;
mod lodging;
mod range;
mod record;
#[cfg(test)]
mod replay;
mod shot;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trial;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tracing::debug;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    ENTITY_TYPE_REGISTRY, EntityDataValue, ItemStack, World, set_entity_data_payload,
    static_registry_id, take_item_entity_payload,
};

pub(crate) use self::aim::{fan, glance, swung};
pub(crate) use self::flight::{Arrow, Pickup, Ruling, SCORCH_TICKS, Strike};
use self::range::{Order, Range};
pub(crate) use self::record::{Record, is_readable, read};
use self::shot::kind_of;
pub(crate) use self::shot::{ARROW, Shooter, Shot};
use crate::creatures::lodging::{ChunkPos, Lodging};
use crate::creatures::{Ground, Random, title, unlit};
use crate::feud::Foe;
use crate::frame_arc;
use crate::item_entity::Taken;
use crate::player::ItemSlot;
use crate::presence::{Look, Presence, surroundings_loaded};
use crate::registry::{ControlMsg, Outbound, OutboundSender, PlayerRegistry, Watcher};
use crate::target::Target;
use crate::teleport::{next_rand, seed_rng};

const FIRE_INDEX: u8 = 0;
const CRITICAL_INDEX: u8 = 8;
const PIERCING_INDEX: u8 = 9;
const PLANTED_INDEX: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Guise {
    burning: bool,
    critical: bool,
    piercing: i8,
    planted: bool,
}

impl Guise {
    fn of(arrow: &Arrow) -> Self {
        Guise {
            burning: arrow.burning > 0,
            critical: arrow.critical,
            piercing: arrow.pierce as i8,
            planted: arrow.planted,
        }
    }

    fn changes(&self, before: &Guise) -> Vec<(u8, EntityDataValue)> {
        let flag = |on: bool| EntityDataValue::Byte(i8::from(on));
        let mut changed = Vec::new();
        if self.burning != before.burning {
            changed.push((FIRE_INDEX, flag(self.burning)));
        }
        if self.critical != before.critical {
            changed.push((CRITICAL_INDEX, flag(self.critical)));
        }
        if self.piercing != before.piercing {
            changed.push((PIERCING_INDEX, EntityDataValue::Byte(self.piercing)));
        }
        if self.planted != before.planted {
            changed.push((PLANTED_INDEX, EntityDataValue::Bool(self.planted)));
        }
        changed
    }
}

fn data_frame(id: i32, changes: &[(u8, EntityDataValue)]) -> Option<Arc<[u8]>> {
    if changes.is_empty() {
        return None;
    }
    let payload = set_entity_data_payload(id, changes);
    frame_arc(play_cb::SET_ENTITY_DATA, &payload)
}

fn look_of(arrow: &Arrow) -> Look {
    let [yaw, pitch] = arrow.look;
    Look {
        yaw,
        pitch,
        head: 0.0,
    }
}

struct Link {
    presence: Presence,
    arrow: Arrow,
    weapon: Option<ItemSlot>,
    owner: Option<u128>,
    shown: Guise,
    active: bool,
    lodging: Lodging,
}

impl Link {
    fn meet(&mut self, watchers: &[Watcher<'_>], tick: u64) {
        let guise = Guise::of(&self.arrow).changes(&Guise::default());
        let show = |id| data_frame(id, &guise);
        self.active = self
            .presence
            .update_viewers(&self.arrow.body, watchers, tick, show);
    }

    fn show(&mut self) {
        let arrow = &mut self.arrow;
        let guise = Guise::of(arrow);
        let changes = guise.changes(&self.shown);
        self.presence.turn(look_of(arrow));
        self.presence
            .synchronize(&arrow.body, arrow.jolted || !changes.is_empty());
        arrow.jolted = false;
        self.presence
            .broadcast(data_frame(self.presence.id(), &changes));
        self.shown = guise;
    }
}

struct Listener {
    id: i32,
    pos: [f64; 3],
    sender: OutboundSender,
}

struct Store {
    arrows: BTreeMap<i32, Link>,
    rng: u64,
    tick: u64,
    listeners: Vec<Listener>,
    sender: OutboundSender,
    verdicts: UnboundedReceiver<Outbound>,
    emptied: HashSet<ChunkPos>,
}

pub(crate) struct Arrows {
    store: Mutex<Store>,
}

impl Store {
    fn add(
        &mut self,
        arrow: Arrow,
        weapon: Option<ItemSlot>,
        owner: Option<u128>,
        owner_id: i32,
    ) -> Option<&mut Link> {
        let kind = static_registry_id(ENTITY_TYPE_REGISTRY, kind_of(&arrow.ammo))?;
        let look = look_of(&arrow);
        let presence = Presence::shot(kind, owner_id, look, &arrow.body, &mut self.rng);
        let id = presence.id();
        debug!(entity = id, "flèche");
        let link = Link {
            presence,
            arrow,
            weapon,
            owner,
            shown: Guise::default(),
            active: false,
            lodging: Lodging::default(),
        };
        Some(self.arrows.entry(id).or_insert(link))
    }

    fn meet(&mut self, watchers: &[Watcher<'_>]) {
        self.tick += 1;
        let listeners = watchers.iter().map(|watcher| Listener {
            id: watcher.entity_id,
            pos: [watcher.x, watcher.y, watcher.z],
            sender: watcher.sender.clone(),
        });
        self.listeners = listeners.collect();
        for link in self.arrows.values_mut() {
            link.meet(watchers, self.tick);
            if link.arrow.awaited().is_none() {
                link.show();
            }
        }
    }

    fn heard(&mut self) -> HashMap<i32, bool> {
        let mut heard = HashMap::new();
        while let Ok(told) = self.verdicts.try_recv() {
            if let Outbound::Control(ControlMsg::Outcome { ticket, verdict }) = told {
                heard.insert(ticket as i32, verdict.accepted);
            }
        }
        heard
    }

    fn fly(
        &mut self,
        registry: &PlayerRegistry,
        world: &World,
        fighters: &[(i32, Target)],
    ) -> Vec<Order> {
        let heard = self.heard();
        let ground = Ground::new(world, &unlit);
        let mut orders = Vec::new();
        for (&id, link) in &mut self.arrows {
            let arrow = &mut link.arrow;
            let mut range = Range {
                registry,
                ground: &ground,
                fighters,
                listeners: &self.listeners,
                verdicts: &self.sender,
                orders: &mut orders,
                rng: &mut self.rng,
                id,
                owner: link.owner,
            };
            if !arrow.freed && arrow.shooter.is_none() {
                arrow.shooter = range.author().map(|(prey, _)| prey);
            }
            if let Some(prey) = arrow.awaited() {
                let Some(&accepted) = heard.get(&id) else {
                    continue;
                };
                if accepted {
                    range.congratulate(prey);
                    arrow.resume(Ruling::Accepted, &mut range);
                } else {
                    arrow.resume(Ruling::Refused, &mut range);
                }
            }
            if link.active
                && !arrow.gone
                && arrow.awaited().is_none()
                && surroundings_loaded(&arrow.body, world)
            {
                arrow.tick(&mut range);
            }
        }
        self.sweep();
        orders
    }

    fn sweep(&mut self) {
        let emptied = &mut self.emptied;
        self.arrows.retain(|_, link| {
            if link.arrow.gone {
                link.presence.broadcast(link.presence.removal_frame());
                emptied.extend(link.lodging.home());
            }
            !link.arrow.gone
        });
    }
}

impl Arrows {
    pub(crate) fn new() -> Self {
        let (sender, verdicts) = unbounded_channel();
        Arrows {
            store: Mutex::new(Store {
                arrows: BTreeMap::new(),
                rng: seed_rng(),
                tick: 0,
                listeners: Vec::new(),
                sender,
                verdicts,
                emptied: HashSet::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn launch(&self, registry: &PlayerRegistry, shot: Shot) -> Option<i32> {
        let shooter = shot.shooter.and_then(|prey| registry.shooter(prey));
        let drift = shooter.map_or([0.0; 3], |shooter| shooter.drift);
        let uuid = shooter.map(|shooter| shooter.uuid);
        let entity_id = shooter.map_or(0, |shooter| shooter.entity_id);
        registry.with_watchers(|watchers| {
            let mut store = self.lock();
            let dice = Random::seeded(next_rand(&mut store.rng) as i64);
            let arrow = shot.loosed(drift, dice);
            let tick = store.tick;
            let link = store.add(arrow, shot.weapon, uuid, entity_id)?;
            link.meet(watchers, tick);
            Some(link.presence.id())
        })
    }

    pub(crate) fn tick(&self, registry: &PlayerRegistry, world: &World) {
        if self.lock().arrows.is_empty() {
            return;
        }
        registry.with_watchers(|watchers| self.lock().meet(watchers));
        let fighters = registry.fighters();
        let orders = self.lock().fly(registry, world, &fighters);
        for order in orders {
            registry.assault(order.victim, order.source, order.amount, order.assault);
        }
    }

    pub(crate) fn foe(&self, id: i32) -> Option<Foe> {
        let store = self.lock();
        let link = store.arrows.get(&id)?;
        let uuid = link.presence.uuid();
        Some(Foe {
            uuid,
            title: title(kind_of(&link.arrow.ammo), uuid, &link.lodging.rest),
            beast: Some(id),
        })
    }

    pub(crate) fn within_reach(&self, area: &Aabb, collector: i32, creative: bool) -> Vec<i32> {
        let store = self.lock();
        let gathered = |link: &Link| match link.arrow.pickup {
            Pickup::Never => false,
            Pickup::Anyone => true,
            Pickup::Creative => creative,
        };
        let near = store.arrows.iter().filter(|(_, link)| {
            link.arrow.planted
                && link.arrow.shake <= 0
                && gathered(link)
                && link.presence.is_shown_to(collector, store.tick)
                && area.intersects(&link.arrow.body.bounds())
        });
        near.map(|(&id, _)| id).collect()
    }

    pub(crate) fn take(
        &self,
        id: i32,
        collector: i32,
        keep: impl FnOnce(ItemStack) -> ItemStack,
    ) -> Option<Taken> {
        let mut store = self.lock();
        let link = store.arrows.get(&id)?;
        if link.arrow.pickup == Pickup::Anyone && keep(link.arrow.ammo.clone()) != ItemStack::Empty
        {
            return None;
        }
        let link = store.arrows.remove(&id)?;
        store.emptied.extend(link.lodging.home());
        let others = Some(collector);
        let taken = take_item_entity_payload(id, collector, 1);
        let aftermath = link.presence.removal_frame();
        link.presence
            .broadcast_except(others, frame_arc(play_cb::TAKE_ITEM_ENTITY, &taken));
        link.presence.broadcast_except(others, aftermath.clone());
        Some(Taken {
            amount: 1,
            aftermath,
        })
    }
}
