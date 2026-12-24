use verdigris_protocol::damage::GENERIC_KILL;
use verdigris_protocol::nbtfile::{Compound, Tag};

use super::super::health::{Hit, hurt};
use super::super::spoils::Toll;
use super::renown::title;
use super::{Creatures, hand_over};
use crate::commands::{Being, Nature, Place};
use crate::registry::PlayerRegistry;
use crate::rules::Rule;

const TAGS: &str = "Tags";

pub(crate) fn tags_in(rest: &Compound) -> Vec<String> {
    let tags = rest.get(TAGS).and_then(Tag::as_list).unwrap_or_default();
    tags.iter().filter_map(Tag::as_text).collect()
}

impl Creatures {
    pub(crate) fn census(&self, crowd: &mut Vec<Being>) {
        let store = self.lock();
        for (slot, link) in store.links.iter().enumerate() {
            let Some(creature) = store.herd.get(slot).filter(|_| !link.gone) else {
                continue;
            };
            let (kind, uuid) = (creature.species.name, link.presence.uuid());
            crowd.push(Being {
                id: creature.id,
                uuid,
                rank: creature.id,
                kind,
                nature: Nature::Creature,
                title: title(kind, uuid, &link.lodging.rest),
                pos: creature.pos,
                yaw: creature.yaw,
                pitch: creature.pitch,
                eyes: f64::from(creature.build().eye),
                bounds: creature.bounds(),
                alive: creature.is_alive(),
                tags: tags_in(&link.lodging.rest),
            });
        }
    }

    pub(crate) fn portray(&self, id: i32) -> Option<Compound> {
        let store = self.lock();
        store.portray(store.slot_of(id)?)
    }

    pub(crate) fn shift(&self, id: i32, place: &Place) {
        let mut store = self.lock();
        let Some(slot) = store.slot_of(id) else {
            return;
        };
        store.herd.unseat(slot);
        let Some(mut creature) = store.herd.take(slot) else {
            return;
        };
        creature.pos = place.pos;
        creature.velocity = place.slowed(creature.velocity);
        creature.turn(place.yaw);
        creature.pitch = place.pitch;
        creature.on_ground = true;
        creature.shoved = true;
        if let Some(mind) = &mut creature.mind {
            mind.limbs.navigator.halt();
        }
        store.herd.put_back(slot, creature);
    }

    pub(crate) fn slay(&self, registry: &PlayerRegistry, id: i32) {
        let now = registry.time_snapshot().0;
        let mut guard = self.lock();
        let store = &mut *guard;
        let Some(slot) = store.slot_of(id) else {
            return;
        };
        let Some(victim) = store.herd.get_mut(slot) else {
            return;
        };
        victim.now = now;
        victim.difficulty = registry.difficulty().value;
        let mut toll = Toll {
            notes: &mut store.notes,
            dice: &mut store.dice,
            sequences: &registry.sequences,
            yields: registry.rules.allows(Rule::MobDrops),
        };
        hurt(victim, &Hit::of(GENERIC_KILL, f32::MAX), &mut toll);
        let at = victim.pos;
        store.tell(slot, at);
        let gifts = std::mem::take(&mut store.gifts);
        drop(guard);
        for gift in gifts {
            hand_over(registry, gift);
        }
    }
}
