use verdigris_protocol::Component;
use verdigris_protocol::nbtfile::{Compound, Tag};

use super::ExperienceOrbs;
use crate::commands::{Being, Nature, Place, outline};
use crate::orb_physics::EYE_HEIGHT;

const KIND: &str = "minecraft:experience_orb";

impl ExperienceOrbs {
    pub(crate) fn census(&self, crowd: &mut Vec<Being>) {
        let store = self.lock();
        crowd.extend(store.orbs.iter().map(|(&id, orb)| {
            let ids = (id, orb.presence.uuid());
            let name = Component::translate("entity.minecraft.experience_orb");
            let kind = (KIND, Nature::Orb);
            Being::of_body(ids, kind, name, &orb.drift.body, f64::from(EYE_HEIGHT))
        }));
    }

    pub(crate) fn portray(&self, id: i32) -> Option<Compound> {
        let store = self.lock();
        let orb = store.orbs.get(&id)?;
        let mut told = outline(KIND, orb.presence.uuid(), &orb.drift.body, [0.0; 2]);
        told.set("Age", Tag::Short(orb.age as i16));
        told.set("Count", Tag::Int(orb.count));
        told.set("Value", Tag::Short(orb.value as i16));
        Some(told)
    }

    pub(crate) fn discard(&self, id: i32) {
        self.lock().remove(id);
    }

    pub(crate) fn shift(&self, id: i32, place: &Place) {
        let mut store = self.lock();
        let Some(orb) = store.orbs.get_mut(&id) else {
            return;
        };
        let body = &mut orb.drift.body;
        body.pos = place.pos;
        body.velocity = place.slowed(body.velocity);
        body.on_ground = true;
        orb.needs_sync = true;
    }
}
