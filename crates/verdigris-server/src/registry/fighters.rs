use verdigris_protocol::ItemStack;
use verdigris_protocol::combat::AttributeSnapshot;

use super::{OutboundSender, PlayerRegistry, observer_senders};

const FIRST_PIECE: i8 = 2;

impl PlayerRegistry {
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
