use std::sync::Arc;
use std::sync::atomic::Ordering;

use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat::AttributeSnapshot;
use verdigris_protocol::{ItemStack, Pose};

use super::{
    ControlMsg, Outbound, OutboundSender, PlayerRegistry, Slot, is_spectator, observer_senders,
};
use crate::assault::Assault;
use crate::feud::Foe;
use crate::player::{CROUCHING_HEIGHT, HALF_WIDTH, STANDING_HEIGHT};
use crate::smash::Wave;
use crate::vitals::DamageSource;

const FIRST_PIECE: i8 = 2;

#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub(crate) uuid: u128,
    pub(crate) feet: [f64; 3],
    pub(crate) on_ground: bool,
    pub(crate) drift: [f64; 3],
    height: f64,
    alive: bool,
    game_mode: i32,
}

impl Target {
    fn of(uuid: u128, slot: &Slot) -> Self {
        let height = if slot.meta.pose == Pose::Crouching {
            CROUCHING_HEIGHT
        } else {
            STANDING_HEIGHT
        };
        Target {
            uuid,
            feet: [slot.x, slot.y, slot.z],
            on_ground: slot.on_ground,
            drift: slot.drift,
            height,
            alive: slot.meta.vitals.health > 0.0,
            game_mode: slot.game_mode,
        }
    }

    pub(crate) fn bounds(&self) -> Aabb {
        let [x, y, z] = self.feet;
        Aabb {
            min: [x - HALF_WIDTH, y, z - HALF_WIDTH],
            max: [x + HALF_WIDTH, y + self.height, z + HALF_WIDTH],
        }
    }

    pub(crate) fn middle(&self) -> [f64; 3] {
        let [x, y, z] = self.feet;
        [x, y + self.height * 0.5, z]
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive
    }

    pub(crate) fn is_spectator(&self) -> bool {
        is_spectator(self.game_mode)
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
            .map(|(&uuid, slot)| Target::of(uuid, slot))
    }

    pub(crate) fn foe(&self, entity_id: i32) -> Option<Foe> {
        let slots = self.slots.lock().unwrap();
        slots
            .iter()
            .find(|(_, slot)| slot.entity_id == entity_id)
            .map(|(&uuid, slot)| Foe {
                uuid,
                name: slot.name.clone(),
            })
    }

    pub(crate) fn mainhand_of(&self, uuid: u128) -> Option<ItemStack> {
        let slots = self.slots.lock().unwrap();
        slots.get(&uuid).map(|slot| slot.mainhand.clone())
    }

    pub(crate) fn targets(&self) -> Vec<Target> {
        let slots = self.slots.lock().unwrap();
        slots
            .iter()
            .filter(|(_, slot)| slot.ready)
            .map(|(&uuid, slot)| Target::of(uuid, slot))
            .collect()
    }

    pub(crate) fn update_drift(&self, uuid: u128, drift: [f64; 3]) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(&uuid) {
            slot.drift = drift;
        }
    }

    pub(crate) fn shove(&self, uuid: u128, wave: Wave) {
        if let Some(sender) = self.sender_of(uuid) {
            let _ = sender.send(Outbound::Control(ControlMsg::Shove(wave)));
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
