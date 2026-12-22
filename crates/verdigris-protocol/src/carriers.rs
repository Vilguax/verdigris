use std::ops::Range;
use std::sync::LazyLock;

use crate::blockentity::{BlockEntity, PendingLoot};
use crate::blocks::{
    block_item_of_state, block_states_of_name, blocks_data, default_state_of_name, item_id_of_name,
    property_of, state_to_block, with_property,
};
use crate::component_nbt::{component_from_nbt, component_to_nbt, components_to_nbt};
use crate::component_shape::component_type_id;
use crate::components::ItemComponents;
use crate::error::ProtocolError;
use crate::nbtfile::{Compound, Tag, encode_network_nbt};
use crate::play::{ItemStack, take_bool, take_var_int};
use crate::static_registries::{BLOCK_ENTITY_TYPE_REGISTRY, static_registry_id};
use crate::varint::write_var_int;

const MAX_CLIENT_TAG: usize = 64 * 1024;
const PISTON_HEAD: &str = "minecraft:piston_head";
const BRICK: &str = "minecraft:brick";
const HONEY_LEVEL: &str = "honey_level";
const POT_SIDES: [&str; 4] = ["back", "left", "right", "front"];

struct Family {
    entity: &'static str,
    slots: usize,
    draws_loot: bool,
    blocks: &'static [&'static str],
}

const fn family(
    entity: &'static str,
    slots: usize,
    draws_loot: bool,
    blocks: &'static [&'static str],
) -> Family {
    Family {
        entity,
        slots,
        draws_loot,
        blocks,
    }
}

const FAMILIES: [Family; 14] = [
    family("minecraft:banner", 0, false, &["_banner"]),
    family("minecraft:beacon", 0, false, &["beacon"]),
    family("minecraft:beehive", 0, false, &["bee_nest", "beehive"]),
    family("minecraft:brewing_stand", 5, false, &["brewing_stand"]),
    family("minecraft:chest", 27, true, &["copper_chest"]),
    family(
        "minecraft:copper_golem_statue",
        0,
        false,
        &["copper_golem_statue"],
    ),
    family("minecraft:crafter", 9, true, &["crafter"]),
    family("minecraft:decorated_pot", 1, false, &["decorated_pot"]),
    family("minecraft:dispenser", 9, true, &["dispenser"]),
    family("minecraft:dropper", 9, true, &["dropper"]),
    family(
        "minecraft:enchanting_table",
        0,
        false,
        &["enchanting_table"],
    ),
    family("minecraft:hopper", 5, true, &["hopper"]),
    family("minecraft:shulker_box", 27, true, &["shulker_box"]),
    family("minecraft:skull", 0, false, &["_skull", "_head"]),
];

impl Family {
    fn kind(&self) -> i32 {
        static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, self.entity)
            .unwrap_or_else(|| panic!("type de block entity {} absent", self.entity))
    }

    fn holds(&self, block: &str) -> bool {
        block != PISTON_HEAD && self.blocks.iter().any(|suffix| block.ends_with(suffix))
    }
}

struct Ids {
    banner: i32,
    beacon: i32,
    hive: i32,
    pot: i32,
    statue: i32,
    shulker_box: i32,
    skull: i32,
    banner_patterns: i32,
    block_entity_data: i32,
    block_state: i32,
    container: i32,
    container_loot: i32,
    bees: i32,
    custom_name: i32,
    lock: i32,
    note_block_sound: i32,
    pot_decorations: i32,
    profile: i32,
}

static IDS: LazyLock<Ids> = LazyLock::new(|| {
    let kind = |name: &str| {
        static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, name)
            .unwrap_or_else(|| panic!("type de block entity {name} absent"))
    };
    let component = |name: &str| {
        component_type_id(name).unwrap_or_else(|| panic!("type de composant {name} absent"))
    };
    Ids {
        banner: kind("minecraft:banner"),
        beacon: kind("minecraft:beacon"),
        hive: kind("minecraft:beehive"),
        pot: kind("minecraft:decorated_pot"),
        statue: kind("minecraft:copper_golem_statue"),
        shulker_box: kind("minecraft:shulker_box"),
        skull: kind("minecraft:skull"),
        banner_patterns: component("minecraft:banner_patterns"),
        block_entity_data: component("minecraft:block_entity_data"),
        block_state: component("minecraft:block_state"),
        container: component("minecraft:container"),
        container_loot: component("minecraft:container_loot"),
        bees: component("minecraft:bees"),
        custom_name: component("minecraft:custom_name"),
        lock: component("minecraft:lock"),
        note_block_sound: component("minecraft:note_block_sound"),
        pot_decorations: component("minecraft:pot_decorations"),
        profile: component("minecraft:profile"),
    }
});

static KINDS: LazyLock<Vec<(i32, &'static Family)>> = LazyLock::new(|| {
    FAMILIES
        .iter()
        .map(|family| (family.kind(), family))
        .collect()
});

fn family_of(kind: i32) -> Option<&'static Family> {
    KINDS
        .iter()
        .find(|&&(known, _)| known == kind)
        .map(|&(_, family)| family)
}

pub(crate) fn carrier_states() -> impl Iterator<Item = (Range<i32>, i32)> {
    blocks_data().blocks.iter().filter_map(|block| {
        let family = FAMILIES.iter().find(|family| family.holds(&block.name))?;
        Some((block_states_of_name(&block.name)?, family.kind()))
    })
}

pub(crate) fn slots_of(kind: i32) -> usize {
    family_of(kind).map_or(0, |family| family.slots)
}

pub(crate) fn draws_loot(kind: i32) -> bool {
    family_of(kind).is_some_and(|family| family.draws_loot)
}

fn write_contents(slots: &[ItemStack]) -> Vec<u8> {
    let used = slots
        .iter()
        .rposition(|stack| *stack != ItemStack::Empty)
        .map_or(0, |last| last + 1);
    let mut out = Vec::new();
    write_var_int(used as i32, &mut out);
    for stack in &slots[..used] {
        match stack {
            ItemStack::Empty => out.push(0),
            ItemStack::Item {
                count,
                item,
                components,
            } => {
                out.push(1);
                write_var_int(*item, &mut out);
                write_var_int(*count, &mut out);
                components.write(&mut out);
            }
        }
    }
    out
}

fn read_contents(mut value: &[u8], slots: usize) -> Result<Vec<ItemStack>, ProtocolError> {
    let held = take_var_int(&mut value)?.clamp(0, slots as i32);
    read_stacks(&mut value, held as usize)
}

fn read_stacks(cursor: &mut &[u8], count: usize) -> Result<Vec<ItemStack>, ProtocolError> {
    let mut stacks = Vec::with_capacity(count);
    for _ in 0..count {
        stacks.push(if take_bool(cursor)? {
            let item = take_var_int(cursor)?;
            let count = take_var_int(cursor)?;
            ItemStack::with_components(item, count, ItemComponents::read(cursor)?)
        } else {
            ItemStack::Empty
        });
    }
    Ok(stacks)
}

fn read_loot(value: &[u8]) -> Option<PendingLoot> {
    let tag = component_to_nbt(IDS.container_loot, value)?;
    let fields = tag.as_compound()?;
    let seed = match fields.get("seed") {
        Some(Tag::Long(seed)) => *seed,
        Some(seed) => i64::from(seed.as_i32()?),
        None => 0,
    };
    Some(PendingLoot {
        table: fields.get("loot_table")?.as_text()?,
        seed,
    })
}

fn stack_tag(stack: &ItemStack) -> Option<Tag> {
    let contents = component_to_nbt(IDS.container, &write_contents(std::slice::from_ref(stack)))?;
    let slot = contents.as_list()?.first()?.as_compound()?;
    let mut item = slot.get("item")?.as_compound()?.clone();
    if item.get("count").is_none() {
        item.set("count", Tag::Int(1));
    }
    Some(Tag::Compound(item))
}

impl BlockEntity {
    fn absorbs(&self, component: i32) -> bool {
        component == IDS.block_state
            || component == IDS.block_entity_data
            || component == IDS.container && self.slot_count() > 0
            || component == IDS.container_loot && self.draws_loot()
    }

    pub fn dress(&mut self, item: &ItemComponents) {
        self.carried = item.keeping(|component| !self.absorbs(component));
        if self.slot_count() > 0
            && let Some(value) = item.get(IDS.container)
            && let Ok(stacks) = read_contents(value, self.slot_count())
        {
            for (index, stack) in stacks.into_iter().enumerate() {
                self.set_slot(index, stack);
            }
        }
        if let Some(loot) = item.get(IDS.container_loot).and_then(read_loot) {
            self.set_loot(loot);
        }
    }

    pub(crate) fn restore_carried(&mut self, carried: ItemComponents) -> bool {
        let fits = !carried.is_empty()
            && carried.removed().is_empty()
            && !carried
                .added()
                .any(|(component, _)| self.absorbs(component));
        if fits {
            self.carried = carried;
        }
        fits
    }

    fn packed(&self) -> Option<ItemComponents> {
        if self.non_empty_slots().next().is_none() {
            return Some(self.carried.clone());
        }
        let contents = write_contents(&self.slots()[..self.slot_count()]);
        self.carried.with(IDS.container, contents).ok()
    }

    pub fn components(&self) -> ItemComponents {
        self.packed().unwrap_or_else(|| self.carried.clone())
    }

    pub fn keeps_contents(&self) -> bool {
        self.kind() == IDS.shulker_box && self.packed().is_some()
    }

    pub fn creative_item(&self, state: i32) -> Option<ItemStack> {
        let filled = |components: &ItemComponents, ty: i32| {
            components.get(ty).is_some_and(|value| value != [0])
        };
        let mut components = self.packed()?;
        let kept = if self.kind() == IDS.shulker_box {
            filled(&components, IDS.container)
        } else if self.kind() == IDS.hive {
            components = state_onto_item(state, &[HONEY_LEVEL.to_owned()], &components);
            filled(&components, IDS.bees) || filled(&components, IDS.block_state)
        } else {
            false
        };
        let item = block_item_of_state(state)?;
        kept.then(|| ItemStack::with_components(item, 1, components))
    }

    fn shown(&self, names: &[(&str, i32)]) -> Compound {
        let mut tag = Compound::new();
        for &(name, component) in names {
            let value = self.carried.get(component);
            if let Some(value) = value.and_then(|value| component_to_nbt(component, value)) {
                tag.set(name, value);
            }
        }
        tag
    }

    pub(crate) fn carrier_tag(&self) -> Option<Tag> {
        let ids = &*IDS;
        let kind = self.kind();
        let tag = if kind == ids.banner {
            let own = [
                ("CustomName", ids.custom_name),
                ("patterns", ids.banner_patterns),
            ];
            let mut tag = self.shown(&own);
            let rest = |component| own.iter().all(|&(_, known)| known != component);
            let (rest, _) = components_to_nbt(&self.carried.keeping(rest));
            tag.set("components", Tag::Compound(rest));
            tag
        } else if kind == ids.skull {
            self.shown(&[
                ("custom_name", ids.custom_name),
                ("note_block_sound", ids.note_block_sound),
                ("profile", ids.profile),
            ])
        } else if kind == ids.beacon {
            let mut tag = self.shown(&[("CustomName", ids.custom_name), ("lock", ids.lock)]);
            tag.set("Levels", Tag::Int(0));
            tag
        } else if kind == ids.pot {
            let mut tag = self.shown(&[("sherds", ids.pot_decorations)]);
            if tag.is_empty() {
                let mut brick = Compound::new();
                brick.set("id", Tag::text(BRICK));
                let mut sherds = Compound::new();
                for side in POT_SIDES {
                    sherds.set(side, Tag::Compound(brick.clone()));
                }
                tag.set("sherds", Tag::Compound(sherds));
            }
            if let Some(item) = stack_tag(&self.slot(0)) {
                tag.set("item", item);
            }
            tag
        } else if kind == ids.statue {
            Compound::new()
        } else {
            return None;
        };
        Some(Tag::Compound(tag))
    }

    pub fn network_tag(&self) -> Option<Vec<u8>> {
        let mut encoded = Vec::new();
        encode_network_nbt(&self.update_tag()?, 0, &mut encoded).ok()?;
        (encoded.len() <= MAX_CLIENT_TAG).then_some(encoded)
    }
}

pub fn state_from_item(state: i32, components: &ItemComponents) -> i32 {
    let ty = IDS.block_state;
    let wanted = components
        .get(ty)
        .and_then(|value| component_to_nbt(ty, value));
    let Some(Tag::Compound(wanted)) = wanted else {
        return state;
    };
    wanted.iter().fold(state, |state, (name, value)| {
        name.to_text()
            .zip(value.as_text())
            .and_then(|(name, value)| with_property(state, &name, &value))
            .unwrap_or(state)
    })
}

pub fn state_onto_item(
    state: i32,
    properties: &[String],
    components: &ItemComponents,
) -> ItemComponents {
    let default = default_state_of_name(&state_to_block(state).name).unwrap_or(state);
    if properties
        .iter()
        .all(|name| property_of(state, name) == property_of(default, name))
    {
        return components.clone();
    }
    let mut kept = Compound::new();
    for name in properties {
        if let Some(value) = property_of(state, name) {
            kept.set(name, Tag::text(value));
        }
    }
    component_from_nbt(IDS.block_state, &Tag::Compound(kept))
        .and_then(|value| components.with(IDS.block_state, value).ok())
        .unwrap_or_else(|| components.clone())
}

pub fn pot_sherds(components: &ItemComponents) -> Vec<ItemStack> {
    match components.get(IDS.pot_decorations) {
        Some(mut painted) => read_stacks(&mut painted, POT_SIDES.len()).unwrap_or_default(),
        None => {
            let brick = item_id_of_name(BRICK).unwrap_or_default();
            vec![ItemStack::new(brick, 1); POT_SIDES.len()]
        }
    }
}
