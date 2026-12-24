use verdigris_protocol::Component;
use verdigris_protocol::nbtfile::{Compound, decode_nbt};

use super::shot::kind_of;
use super::{Arrows, record};
use crate::commands::{Being, Nature, Place};
use crate::creatures::{tags_in, title};

const EYES: f64 = 0.13;

impl Arrows {
    pub(crate) fn census(&self, crowd: &mut Vec<Being>) {
        let store = self.lock();
        crowd.extend(store.arrows.iter().map(|(&id, link)| {
            let (arrow, uuid) = (&link.arrow, link.presence.uuid());
            let kind = kind_of(&arrow.ammo);
            let rest = &link.lodging.rest;
            let (ids, plain) = ((id, uuid), Component::text(""));
            Being {
                title: title(kind, uuid, rest),
                yaw: arrow.look[0],
                pitch: arrow.look[1],
                tags: tags_in(rest),
                ..Being::of_body(ids, (kind, Nature::Arrow), plain, &arrow.body, EYES)
            }
        }));
    }

    pub(crate) fn portray(&self, id: i32) -> Option<Compound> {
        let store = self.lock();
        let written = record::write(store.arrows.get(&id)?)?;
        decode_nbt(&written).ok()
    }

    pub(crate) fn discard(&self, id: i32) {
        let mut store = self.lock();
        if let Some(link) = store.arrows.get_mut(&id) {
            link.arrow.gone = true;
            store.sweep();
        }
    }

    pub(crate) fn shift(&self, id: i32, place: &Place) {
        let mut store = self.lock();
        let Some(link) = store.arrows.get_mut(&id) else {
            return;
        };
        let arrow = &mut link.arrow;
        arrow.body.pos = place.pos;
        arrow.body.velocity = place.slowed(arrow.body.velocity);
        arrow.body.on_ground = true;
        arrow.look = [place.yaw, place.pitch];
        arrow.jolted = true;
    }
}
