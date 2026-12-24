use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::{Component, ItemStack, hover_name};

use super::ItemEntities;
use crate::commands::{Being, Nature, Place, outline};
use crate::item_slot::slot_of;
use crate::playerdata::write_stack;

const KIND: &str = "minecraft:item";
const EYES: f64 = 0.2125;

fn name_of(stack: &ItemStack) -> Component {
    match stack {
        ItemStack::Item {
            item, components, ..
        } => hover_name(*item, components),
        ItemStack::Empty => Component::translate("entity.minecraft.item"),
    }
}

impl ItemEntities {
    pub(crate) fn census(&self, crowd: &mut Vec<Being>) {
        let store = self.lock();
        crowd.extend(store.items.iter().map(|(&id, item)| {
            let ids = (id, item.presence.uuid());
            let kind = (KIND, Nature::Item);
            Being::of_body(ids, kind, name_of(&item.stack), &item.body, EYES)
        }));
    }

    pub(crate) fn portray(&self, id: i32) -> Option<Compound> {
        let store = self.lock();
        let item = store.items.get(&id)?;
        let mut told = outline(KIND, item.presence.uuid(), &item.body, [0.0; 2]);
        let short = |value: i32| Tag::Short(value.clamp(0, i32::from(i16::MAX)) as i16);
        told.set("Age", short(item.age));
        told.set("Health", short(item.wear.health));
        told.set("PickupDelay", short(item.pickup_delay));
        let stack = slot_of(item.stack.clone());
        let stack = stack.and_then(|stack| write_stack(Compound::new(), &stack));
        told.set("Item", Tag::Compound(stack?));
        Some(told)
    }

    pub(crate) fn discard(&self, id: i32) {
        self.lock().remove(id);
    }

    pub(crate) fn shift(&self, id: i32, place: &Place) {
        let mut store = self.lock();
        let Some(item) = store.items.get_mut(&id) else {
            return;
        };
        item.body.pos = place.pos;
        item.body.velocity = place.slowed(item.body.velocity);
        item.body.on_ground = true;
        item.needs_sync = true;
    }
}
