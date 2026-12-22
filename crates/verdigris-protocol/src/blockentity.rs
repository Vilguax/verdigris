use std::ops::Range;
use std::sync::LazyLock;

use crate::blocks::{block_states_of_name, max_stack_size};
use crate::carriers;
use crate::components::{ItemComponents, component_ids};
use crate::furnace::{FURNACE_INPUT, FURNACE_SLOTS, Furnace, FurnaceKind, FurnaceTick};
use crate::nbtfile::{Compound, Tag};
use crate::play::ItemStack;
use crate::static_registries::{
    BLOCK_ENTITY_TYPE_REGISTRY, ENTITY_TYPE_REGISTRY, static_registry_id, static_registry_name,
};

pub const CONTAINER_SLOTS: usize = 27;
pub const MAX_STACK_COUNT: i32 = 99;
pub const MAX_LOOT_TABLE_LEN: usize = 255;

const CONTAINER_BLOCKS: [&str; 3] = [
    "minecraft:chest",
    "minecraft:trapped_chest",
    "minecraft:barrel",
];
const SPAWNER: (&str, &str) = ("minecraft:spawner", "minecraft:mob_spawner");
const BRUSHABLE: [(&str, &str); 2] = [
    ("minecraft:suspicious_sand", "minecraft:brushable_block"),
    ("minecraft:suspicious_gravel", "minecraft:brushable_block"),
];
const SPAWNER_FIELDS: [(&str, i16); 7] = [
    ("Delay", 20),
    ("MinSpawnDelay", 200),
    ("MaxSpawnDelay", 800),
    ("SpawnCount", 4),
    ("MaxNearbyEntities", 6),
    ("RequiredPlayerRange", 16),
    ("SpawnRange", 4),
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
pub struct PendingLoot {
    pub table: String,
    pub seed: i64,
}

pub trait LootSource: Send + Sync {
    fn fill(&self, loot: &PendingLoot, biome: u16, slots: &mut [ItemStack]);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEntity {
    kind: i32,
    slots: [ItemStack; CONTAINER_SLOTS],
    furnace: Option<Furnace>,
    loot: Option<PendingLoot>,
    creature: Option<i32>,
    pub(crate) carried: ItemComponents,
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
            loot: None,
            creature: None,
            carried: ItemComponents::EMPTY,
        }
    }

    pub fn kind(&self) -> i32 {
        self.kind
    }

    pub fn slot_count(&self) -> usize {
        if self.furnace.is_some() {
            FURNACE_SLOTS
        } else if is_container_block_entity_type(self.kind) {
            CONTAINER_SLOTS
        } else {
            carriers::slots_of(self.kind)
        }
    }

    pub fn carried(&self) -> &ItemComponents {
        &self.carried
    }

    pub fn custom_name(&self) -> Option<&[u8]> {
        self.carried.get(component_ids().custom_name)
    }

    pub(crate) fn draws_loot(&self) -> bool {
        is_container_block_entity_type(self.kind) || carriers::draws_loot(self.kind)
    }

    pub fn loot(&self) -> Option<&PendingLoot> {
        self.loot.as_ref()
    }

    pub fn set_loot(&mut self, loot: PendingLoot) -> bool {
        let holds = self.draws_loot() || self.kind == OTHER_TYPES.brushable;
        let named = (1..=MAX_LOOT_TABLE_LEN).contains(&loot.table.len());
        if holds && named {
            self.loot = Some(loot);
        }
        holds && named
    }

    pub(crate) fn unpack(&mut self, source: &dyn LootSource, biome: u16) -> bool {
        if !self.draws_loot() {
            return false;
        }
        let Some(loot) = self.loot.take() else {
            return false;
        };
        let count = self.slot_count();
        source.fill(&loot, biome, &mut self.slots[..count]);
        true
    }

    pub fn creature(&self) -> Option<i32> {
        self.creature
    }

    pub fn set_creature(&mut self, creature: i32) -> bool {
        let known = self.kind == OTHER_TYPES.spawner
            && static_registry_name(ENTITY_TYPE_REGISTRY, creature).is_some();
        if known {
            self.creature = Some(creature);
        }
        known
    }

    pub fn update_tag(&self) -> Option<Tag> {
        if self.kind != OTHER_TYPES.spawner {
            return self.carrier_tag();
        }
        let mut entity = Compound::new();
        if let Some(name) = self
            .creature
            .and_then(|creature| static_registry_name(ENTITY_TYPE_REGISTRY, creature))
        {
            entity.set("id", Tag::text(name));
        }
        let mut spawn = Compound::new();
        spawn.set("entity", Tag::Compound(entity));
        let mut tag = Compound::new();
        for (name, value) in SPAWNER_FIELDS {
            tag.set(name, Tag::Short(value));
        }
        tag.set("SpawnData", Tag::Compound(spawn));
        Some(Tag::Compound(tag))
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

    pub(crate) fn clear_slots(&mut self) {
        self.slots.fill(ItemStack::Empty);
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

fn states_and_type(block: &str, ty: &str) -> (Range<i32>, i32) {
    let states = block_states_of_name(block)
        .unwrap_or_else(|| panic!("bloc à entité {block} absent de blocks.json"));
    let ty = static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, ty).unwrap_or_else(|| {
        panic!("type de block entity {ty} absent du registre {BLOCK_ENTITY_TYPE_REGISTRY}")
    });
    (states, ty)
}

static CONTAINER_TABLE: LazyLock<Vec<(Range<i32>, i32)>> = LazyLock::new(|| {
    CONTAINER_BLOCKS
        .iter()
        .map(|name| states_and_type(name, name))
        .collect()
});

struct OtherTypes {
    states: Vec<(Range<i32>, i32)>,
    spawner: i32,
    brushable: i32,
}

static OTHER_TYPES: LazyLock<OtherTypes> = LazyLock::new(|| {
    let spawner = states_and_type(SPAWNER.0, SPAWNER.1);
    let brushable = BRUSHABLE.map(|(block, ty)| states_and_type(block, ty));
    OtherTypes {
        spawner: spawner.1,
        brushable: brushable[0].1,
        states: brushable.into_iter().chain([spawner]).collect(),
    }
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
    let others = OTHER_TYPES.states.iter().cloned();
    for (states, ty) in CONTAINER_TABLE
        .iter()
        .cloned()
        .chain(furnaces)
        .chain(others)
        .chain(carriers::carrier_states())
    {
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
