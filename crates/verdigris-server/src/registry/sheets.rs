use super::{OutboundSender, PlayerRegistry, Slot};
use crate::surroundings::Posture;

#[derive(Debug, Clone)]
pub(crate) struct Sheet {
    pub(crate) uuid: u128,
    pub(crate) entity_id: i32,
    pub(crate) rank: i32,
    pub(crate) name: String,
    pub(crate) mode: i32,
    pub(crate) level: i32,
    pub(crate) pos: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) posture: Posture,
    pub(crate) alive: bool,
    pub(crate) sender: OutboundSender,
}

fn sheet(uuid: u128, slot: &Slot) -> Sheet {
    Sheet {
        uuid,
        entity_id: slot.entity_id,
        rank: slot.rank,
        name: slot.name.clone(),
        mode: slot.game_mode,
        level: slot.experience.level(),
        pos: [slot.x, slot.y, slot.z],
        yaw: slot.yaw,
        pitch: slot.pitch,
        posture: slot.posture,
        alive: slot.meta.vitals.health > 0.0,
        sender: slot.sender.clone(),
    }
}

impl PlayerRegistry {
    pub(crate) fn sheets(&self) -> Vec<Sheet> {
        let slots = self.slots.lock().unwrap();
        let sheets = slots.iter().map(|(&uuid, slot)| sheet(uuid, slot));
        let mut sheets: Vec<Sheet> = sheets.collect();
        drop(slots);
        sheets.sort_by_key(|sheet| sheet.rank);
        sheets
    }

    pub(crate) fn sheet_of(&self, uuid: u128) -> Option<Sheet> {
        let slots = self.slots.lock().unwrap();
        slots.get(&uuid).map(|slot| sheet(uuid, slot))
    }

    pub(crate) fn sheet_named(&self, name: &str) -> Option<Sheet> {
        let mut sheets = self.sheets().into_iter();
        sheets.find(|sheet| sheet.name.eq_ignore_ascii_case(name))
    }
}
