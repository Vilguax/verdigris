use std::sync::Arc;
use std::sync::atomic::Ordering;

use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat::AttributeSnapshot;
use verdigris_protocol::{ItemStack, PLAYER_ENTITY_TYPE, Pose};

use super::{
    ControlMsg, Outbound, OutboundSender, PlayerRegistry, Slot, is_spectator, observer_senders,
};
use crate::arrows::{Pickup, Shooter, Shot};
use crate::assault::Assault;
use crate::feud::Foe;
use crate::player::{CROUCHING_HEIGHT, HALF_WIDTH, STANDING_HEIGHT};
use crate::smash::Wave;
use crate::target::{Prey, Target};
use crate::vitals::DamageSource;

const FIRST_PIECE: i8 = 2;

fn sighted(uuid: u128, slot: &Slot) -> Target {
    let height = if slot.meta.pose == Pose::Crouching {
        CROUCHING_HEIGHT
    } else {
        STANDING_HEIGHT
    };
    Target {
        prey: Prey::Player(uuid),
        entity_type: PLAYER_ENTITY_TYPE,
        feet: [slot.x, slot.y, slot.z],
        half: HALF_WIDTH,
        height,
        on_ground: slot.on_ground,
        drift: slot.drift,
        alive: slot.meta.vitals.health > 0.0,
        spectator: is_spectator(slot.game_mode),
    }
}

impl PlayerRegistry {
    pub fn with_pvp(self, allowed: bool) -> Self {
        self.pvp.store(allowed, Ordering::Relaxed);
        self
    }

    pub(crate) fn pvp(&self) -> bool {
        self.pvp.load(Ordering::Relaxed)
    }

    pub(crate) fn target(&self, entity_id: i32) -> Option<Target> {
        let slots = self.slots.lock().unwrap();
        slots
            .iter()
            .find(|(_, slot)| slot.ready && slot.entity_id == entity_id)
            .map(|(&uuid, slot)| sighted(uuid, slot))
    }

    pub(crate) fn foe(&self, entity_id: i32) -> Option<Foe> {
        let slots = self.slots.lock().unwrap();
        slots
            .iter()
            .find(|(_, slot)| slot.entity_id == entity_id)
            .map(|(&uuid, slot)| Foe::player(uuid, &slot.name))
    }

    pub(crate) fn mainhand_of(&self, uuid: u128) -> Option<ItemStack> {
        let slots = self.slots.lock().unwrap();
        slots.get(&uuid).map(|slot| slot.mainhand.clone())
    }

    pub(crate) fn targets(&self) -> Vec<Target> {
        let fighters = self.fighters().into_iter();
        fighters.map(|(_, fighter)| fighter).collect()
    }

    pub(crate) fn fighters(&self) -> Vec<(i32, Target)> {
        let slots = self.slots.lock().unwrap();
        slots
            .iter()
            .filter(|(_, slot)| slot.ready)
            .map(|(&uuid, slot)| (slot.entity_id, sighted(uuid, slot)))
            .collect()
    }

    pub(crate) fn shooter(&self, prey: Prey) -> Option<Shooter> {
        let uuid = match prey {
            Prey::Player(uuid) => uuid,
            Prey::Creature(entity_id) => {
                return Some(Shooter {
                    uuid: self.creatures.uuid_of(entity_id)?,
                    entity_id,
                    drift: [0.0; 3],
                });
            }
        };
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(&uuid)?;
        let [x, y, z] = slot.drift;
        Some(Shooter {
            uuid,
            entity_id: slot.entity_id,
            drift: [x, if slot.on_ground { 0.0 } else { y }, z],
        })
    }

    pub fn loose_arrow(
        &self,
        shooter: Option<i32>,
        from: [f64; 3],
        toward: [f64; 3],
        power: f32,
    ) -> Option<i32> {
        let shooter = shooter.and_then(|id| self.target(id).or_else(|| self.creatures.target(id)));
        let prey = shooter.map(|shooter| shooter.prey);
        let shot = Shot {
            shooter: prey,
            pickup: match prey {
                Some(Prey::Player(_)) => Pickup::Anyone,
                _ => Pickup::Never,
            },
            ..Shot::new(from, toward, power, 0.0)
        };
        self.arrows.launch(self, shot)
    }

    pub fn draw_bow(&self, creature: i32, victim: i32) -> Option<i32> {
        let target = self.target(victim);
        let target = target.or_else(|| self.creatures.target(victim))?;
        let (from, weapon) = self.creatures.draw(creature)?;
        let difficulty = self.difficulty().value;
        let shot = Shot {
            weapon,
            ..Shot::of_creature(creature, from, &target, difficulty)
        };
        self.arrows.launch(self, shot)
    }

    pub(crate) fn targets_within(&self, area: &Aabb) -> Vec<Target> {
        let mut found = self.targets();
        found.retain(|target| area.intersects(&target.bounds()));
        found.extend(self.creatures.within(area));
        found
    }

    pub(crate) fn update_drift(&self, uuid: u128, drift: [f64; 3]) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            slot.drift = drift;
        }
    }

    pub(crate) fn shove(&self, prey: Prey, wave: Wave) {
        match prey {
            Prey::Player(uuid) => {
                if let Some(sender) = self.sender_of(uuid) {
                    let _ = sender.send(Outbound::Control(ControlMsg::Shove(wave)));
                }
            }
            Prey::Creature(id) => self.creatures.shove(id, wave),
        }
    }

    pub(crate) fn assault(
        &self,
        uuid: u128,
        source: DamageSource,
        amount: f32,
        assault: Arc<Assault>,
    ) {
        let Some(sender) = self.sender_of(uuid) else {
            return;
        };
        let _ = sender.send(Outbound::Control(ControlMsg::Hurt {
            source,
            amount,
            assault: Some(assault),
        }));
    }

    pub(crate) fn update_armor(
        &self,
        uuid: u128,
        pieces: &[(i8, ItemStack)],
    ) -> Option<(i32, Vec<OutboundSender>)> {
        if pieces.is_empty() {
            return None;
        }
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(&uuid)?;
        for (place, stack) in pieces {
            let index = usize::try_from(place - FIRST_PIECE).ok()?;
            *slot.armor.get_mut(index)? = stack.clone();
        }
        let entity_id = slot.entity_id;
        let observers = slot.observers.clone();
        Some((entity_id, observer_senders(&slots, &observers)))
    }

    pub(crate) fn update_attributes(&self, uuid: u128, attributes: Vec<AttributeSnapshot>) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            slot.attributes = attributes;
        }
    }
}
