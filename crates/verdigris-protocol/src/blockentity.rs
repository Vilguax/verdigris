use std::ops::Range;
use std::sync::LazyLock;

use crate::blocks::{block_states_of_name, max_stack_size};
use crate::play::ItemStack;
use crate::static_registries::{BLOCK_ENTITY_TYPE_REGISTRY, static_registry_id};

pub const CONTAINER_SLOTS: usize = 27;
pub const MAX_STACK_COUNT: i32 = 99;

const CONTAINER_BLOCKS: [&str; 3] = [
    "minecraft:chest",
    "minecraft:trapped_chest",
    "minecraft:barrel",
];

fn storable_stack(stack: ItemStack) -> Option<ItemStack> {
    match stack {
        ItemStack::Item { count, item } if count > 0 => {
            is_storable(item, count).then_some(ItemStack::Item { count, item })
        }
        _ => Some(ItemStack::Empty),
    }
}

pub fn is_storable(item: i32, count: i32) -> bool {
    item > 0 && max_stack_size(item) > 0 && (1..=MAX_STACK_COUNT).contains(&count)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEntity {
    kind: i32,
    slots: [ItemStack; CONTAINER_SLOTS],
}

impl BlockEntity {
    pub fn empty(kind: i32) -> Self {
        BlockEntity {
            kind,
            slots: [ItemStack::Empty; CONTAINER_SLOTS],
        }
    }

    pub fn kind(&self) -> i32 {
        self.kind
    }

    pub fn slot(&self, index: usize) -> ItemStack {
        self.slots.get(index).copied().unwrap_or(ItemStack::Empty)
    }

    pub fn slots(&self) -> [ItemStack; CONTAINER_SLOTS] {
        self.slots
    }

    pub fn set_slot(&mut self, index: usize, stack: ItemStack) -> bool {
        match (self.slots.get_mut(index), storable_stack(stack)) {
            (Some(slot), Some(stack)) => {
                *slot = stack;
                true
            }
            _ => false,
        }
    }

    pub fn non_empty_slots(&self) -> impl Iterator<Item = (usize, ItemStack)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, stack)| !matches!(stack, ItemStack::Empty))
            .map(|(index, &stack)| (index, stack))
    }
}

static CONTAINER_TABLE: LazyLock<Vec<(Range<i32>, i32)>> = LazyLock::new(|| {
    CONTAINER_BLOCKS
        .iter()
        .map(|name| {
            let states = block_states_of_name(name)
                .unwrap_or_else(|| panic!("bloc conteneur {name} absent de blocks.json"));
            let ty = static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, name).unwrap_or_else(|| {
                panic!(
                    "type de block entity {name} absent du registre {BLOCK_ENTITY_TYPE_REGISTRY}"
                )
            });
            (states, ty)
        })
        .collect()
});

pub fn container_block_entity_type(state: i32) -> Option<i32> {
    CONTAINER_TABLE
        .iter()
        .find(|(states, _)| states.contains(&state))
        .map(|&(_, ty)| ty)
}

pub fn is_container_block_entity_type(ty: i32) -> bool {
    CONTAINER_TABLE.iter().any(|&(_, known)| known == ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{block_id_of_name, state_to_block};

    #[test]
    fn container_blocks_resolve_to_known_ids_and_types() {
        assert_eq!(block_id_of_name("minecraft:chest"), Some(245));
        assert_eq!(block_id_of_name("minecraft:trapped_chest"), Some(523));
        assert_eq!(block_id_of_name("minecraft:barrel"), Some(929));

        let first_chest = block_states_of_name("minecraft:chest").unwrap().start;
        let first_trapped = block_states_of_name("minecraft:trapped_chest")
            .unwrap()
            .start;
        let first_barrel = block_states_of_name("minecraft:barrel").unwrap().start;
        assert_eq!(container_block_entity_type(first_chest), Some(1));
        assert_eq!(container_block_entity_type(first_trapped), Some(2));
        assert_eq!(container_block_entity_type(first_barrel), Some(26));
    }

    #[test]
    fn container_state_counts_match_registry() {
        let chest = block_states_of_name("minecraft:chest").unwrap();
        let trapped = block_states_of_name("minecraft:trapped_chest").unwrap();
        let barrel = block_states_of_name("minecraft:barrel").unwrap();
        assert_eq!(chest.end - chest.start, 24);
        assert_eq!(trapped.end - trapped.start, 24);
        assert_eq!(barrel.end - barrel.start, 12);
    }

    #[test]
    fn every_container_state_maps_to_its_type() {
        for state in block_states_of_name("minecraft:chest").unwrap() {
            assert_eq!(container_block_entity_type(state), Some(1));
        }
        for state in block_states_of_name("minecraft:trapped_chest").unwrap() {
            assert_eq!(container_block_entity_type(state), Some(2));
        }
        for state in block_states_of_name("minecraft:barrel").unwrap() {
            assert_eq!(container_block_entity_type(state), Some(26));
        }
    }

    #[test]
    fn non_container_states_are_rejected() {
        assert_eq!(container_block_entity_type(0), None);
        assert_eq!(container_block_entity_type(6866), None);
        assert_ne!(state_to_block(6866).name, "minecraft:chest");
    }

    #[test]
    fn container_types_are_recognised_and_others_refused() {
        assert!(is_container_block_entity_type(1));
        assert!(is_container_block_entity_type(2));
        assert!(is_container_block_entity_type(26));
        assert!(!is_container_block_entity_type(0));
        assert!(!is_container_block_entity_type(3));
        assert!(!is_container_block_entity_type(-1));
    }

    #[test]
    fn slots_normalise_non_positive_counts() {
        let mut be = BlockEntity::empty(1);
        assert!(be.set_slot(0, ItemStack::Item { count: 64, item: 1 }));
        assert!(be.set_slot(1, ItemStack::Item { count: 0, item: 5 }));
        assert!(be.set_slot(2, ItemStack::Item { count: -3, item: 5 }));
        assert!(!be.set_slot(27, ItemStack::Item { count: 1, item: 1 }));
        assert_eq!(be.slot(0), ItemStack::Item { count: 64, item: 1 });
        assert_eq!(be.slot(1), ItemStack::Empty);
        assert_eq!(be.slot(2), ItemStack::Empty);
        assert_eq!(be.slot(27), ItemStack::Empty);
        let non_empty: Vec<(usize, ItemStack)> = be.non_empty_slots().collect();
        assert_eq!(non_empty, vec![(0, ItemStack::Item { count: 64, item: 1 })]);
    }

    #[test]
    fn slots_refuse_stacks_the_disk_format_rejects() {
        let mut be = BlockEntity::empty(1);
        let kept = ItemStack::Item { count: 99, item: 1 };
        assert!(be.set_slot(0, kept));
        for (count, item) in [(100, 1), (1, 0), (1, -1), (1, 1658)] {
            assert!(!be.set_slot(0, ItemStack::Item { count, item }));
            assert_eq!(be.slot(0), kept);
        }
    }
}
