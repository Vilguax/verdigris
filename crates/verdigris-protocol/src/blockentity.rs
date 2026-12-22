use std::ops::Range;
use std::sync::LazyLock;

use crate::blocks::{block_states_of_name, max_stack_size};
use crate::furnace::{FURNACE_INPUT, FURNACE_SLOTS, Furnace, FurnaceKind, FurnaceTick};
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
        ItemStack::Item { count, item, .. } if count > 0 => {
            is_storable(item, count).then_some(stack)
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
    furnace: Option<Furnace>,
}

fn same_kind(a: &ItemStack, b: &ItemStack) -> bool {
    match (a, b) {
        (
            ItemStack::Item {
                item: a,
                components: with,
                ..
            },
            ItemStack::Item {
                item: b,
                components: other,
                ..
            },
        ) => a == b && with == other,
        _ => false,
    }
}

impl BlockEntity {
    pub fn empty(kind: i32) -> Self {
        BlockEntity {
            kind,
            slots: [const { ItemStack::Empty }; CONTAINER_SLOTS],
            furnace: FurnaceKind::of_block_entity_type(kind).map(Furnace::new),
        }
    }

    pub fn kind(&self) -> i32 {
        self.kind
    }

    pub fn slot_count(&self) -> usize {
        if self.furnace.is_some() {
            FURNACE_SLOTS
        } else {
            CONTAINER_SLOTS
        }
    }

    pub fn furnace(&self) -> Option<&Furnace> {
        self.furnace.as_ref()
    }

    pub fn furnace_mut(&mut self) -> Option<&mut Furnace> {
        self.furnace.as_mut()
    }

    pub(crate) fn tick_furnace(&mut self) -> Option<FurnaceTick> {
        let furnace = self.furnace.as_mut()?;
        Some(furnace.tick(&mut self.slots[..FURNACE_SLOTS]))
    }

    pub fn slot(&self, index: usize) -> ItemStack {
        self.slots.get(index).cloned().unwrap_or(ItemStack::Empty)
    }

    pub fn slots(&self) -> [ItemStack; CONTAINER_SLOTS] {
        self.slots.clone()
    }

    pub fn set_slot(&mut self, index: usize, stack: ItemStack) -> bool {
        let count = self.slot_count();
        match (self.slots[..count].get_mut(index), storable_stack(stack)) {
            (Some(slot), Some(stack)) => {
                if index == FURNACE_INPUT
                    && let Some(furnace) = self.furnace.as_mut()
                    && *slot != stack
                    && !same_kind(slot, &stack)
                {
                    furnace.input_replaced(&stack);
                }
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
            .map(|(index, stack)| (index, stack.clone()))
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

static TYPE_OF_STATE: LazyLock<Vec<Option<i32>>> = LazyLock::new(|| {
    let furnaces = FurnaceKind::ALL.map(|kind| (kind.states(), kind.block_entity_type()));
    let mut types = Vec::new();
    for (states, ty) in CONTAINER_TABLE.iter().cloned().chain(furnaces) {
        let states = states.start as usize..states.end as usize;
        types.resize(types.len().max(states.end), None);
        types[states].fill(Some(ty));
    }
    types
});

pub fn block_entity_type(state: i32) -> Option<i32> {
    let types: &[Option<i32>] = &TYPE_OF_STATE;
    *types.get(usize::try_from(state).ok()?)?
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
        assert!(be.set_slot(0, ItemStack::new(1, 64)));
        assert!(be.set_slot(1, ItemStack::new(5, 0)));
        assert!(be.set_slot(2, ItemStack::new(5, -3)));
        assert!(!be.set_slot(27, ItemStack::new(1, 1)));
        assert_eq!(be.slot(0), ItemStack::new(1, 64));
        assert_eq!(be.slot(1), ItemStack::Empty);
        assert_eq!(be.slot(2), ItemStack::Empty);
        assert_eq!(be.slot(27), ItemStack::Empty);
        let non_empty: Vec<(usize, ItemStack)> = be.non_empty_slots().collect();
        assert_eq!(non_empty, vec![(0, ItemStack::new(1, 64))]);
    }

    #[test]
    fn slots_refuse_stacks_the_disk_format_rejects() {
        let mut be = BlockEntity::empty(1);
        let kept = ItemStack::new(1, 99);
        assert!(be.set_slot(0, kept.clone()));
        for (count, item) in [(100, 1), (1, 0), (1, -1), (1, 1658)] {
            assert!(!be.set_slot(0, ItemStack::new(item, count)));
            assert_eq!(be.slot(0), kept);
        }
    }
}
