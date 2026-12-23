use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::blocks::{blocks_data, item_count};
use crate::component_content::{
    identifier, is_component_predicate, is_container_loot, is_debug_stick_state, is_item_predicate,
    is_map_decorations, is_recipe_list,
};
use crate::component_text::is_text;
use crate::error::ProtocolError;
use crate::nbt_scan::{TAG_COMPOUND, skip_network_nbt};
use crate::nbtfile::{Tag, decode_network_nbt};
use crate::network::network_data;
use crate::play::{take_bool, take_f32, take_f64, take_i64, take_string, take_var_int};
use crate::primitives::read_i32;
use crate::static_registries::{
    ATTRIBUTE_REGISTRY, BLOCK_ENTITY_TYPE_REGISTRY, COMPONENT_PREDICATE_TYPE_REGISTRY,
    COMPONENT_TYPE_REGISTRY, ENTITY_TYPE_REGISTRY, MOB_EFFECT_REGISTRY, POTION_REGISTRY,
    SOUND_EVENT_REGISTRY, VILLAGER_TYPE_REGISTRY, static_registry_len, static_registry_name,
};

const MAX_COMPONENT_DEPTH: usize = 512;
const STORED_COMPONENT_DEPTH: usize = 64;
const MAX_NESTED_COUNT: i32 = 99;
const MAX_CHARGE: i32 = 1024;

const MAX_TEXT: usize = 32767;
pub(crate) const ITEM: &str = "minecraft:item";
pub(crate) const BLOCK: &str = "minecraft:block";
const DAMAGE_TYPE: &str = "minecraft:damage_type";
pub(crate) const ENCHANTMENT: &str = "minecraft:enchantment";
const BANNER_PATTERN: &str = "minecraft:banner_pattern";
const TRIM_MATERIAL: &str = "minecraft:trim_material";

enum Shape {
    Unit,
    Bool,
    VarInt,
    Range(i32, i32),
    Id(&'static str),
    Reference(&'static str),
    Int,
    Long,
    Float,
    FloatRange(f32, f32),
    Double,
    Text(usize),
    PlayerName,
    Identifier,
    Compound,
    Content(fn(&Tag, usize) -> bool),
    PartialPredicate,
    Optional(&'static Shape),
    Either(&'static Shape, &'static Shape),
    List(&'static Shape, i32, i32),
    LenientList(&'static Shape, i32),
    Holder(&'static str, &'static Shape),
    HolderSet(&'static str),
    Seq(&'static [Shape]),
    Dispatch(&'static [Shape]),
    LenientDispatch(&'static [Shape]),
    Nested(&'static Shape),
    TypedComponent,
    Stack,
}

use Shape::*;

const ANY: i32 = i32::MAX;
const COUNT: Shape = Range(0, ANY);
const POSITIVE: Shape = Range(1, ANY);
const UNSIGNED_FLOAT: Shape = FloatRange(0.0, f32::MAX);
const POSITIVE_FLOAT: Shape = FloatRange(f32::from_bits(1), f32::MAX);
const RATIO: Shape = FloatRange(0.0, 1.0);
const REACH: Shape = FloatRange(0.0, 64.0);
const STRING: Shape = Text(MAX_TEXT);
const TEXT_NBT: Shape = Content(is_text);

const SOUND: Shape = Holder(SOUND_EVENT_REGISTRY, &Seq(&[Identifier, Optional(&Float)]));
const ENCHANTMENTS: Shape = List(&Seq(&[Id(ENCHANTMENT), Range(1, 255)]), 0, ANY);
static EFFECT_DETAILS: Shape = Seq(&[
    VarInt,
    VarInt,
    Bool,
    Bool,
    Bool,
    Optional(&Nested(&EFFECT_DETAILS)),
]);
const CONSUME_EFFECTS: Shape = List(
    &Dispatch(&[
        Seq(&[
            List(
                &Seq(&[Id(MOB_EFFECT_REGISTRY), Nested(&EFFECT_DETAILS)]),
                0,
                ANY,
            ),
            RATIO,
        ]),
        HolderSet(MOB_EFFECT_REGISTRY),
        Unit,
        Seq(&[POSITIVE_FLOAT, Bool]),
        SOUND,
    ]),
    0,
    ANY,
);
const STATE_MATCHER: Shape = Seq(&[
    STRING,
    Either(&STRING, &Seq(&[Optional(&STRING), Optional(&STRING)])),
]);
const BLOCK_PREDICATES: Shape = List(
    &Seq(&[
        Optional(&HolderSet(BLOCK)),
        Optional(&List(&STATE_MATCHER, 0, ANY)),
        Optional(&Compound),
        List(&TypedComponent, 0, ANY),
        List(&PartialPredicate, 0, 64),
    ]),
    1,
    ANY,
);
const KINETIC_CONDITION: Shape = Optional(&Seq(&[COUNT, Float, Float]));
const TRIM_MATERIAL_HOLDER: Shape = Holder(TRIM_MATERIAL, &Seq(&[Identifier, TEXT_NBT]));
const EXPLOSION: Shape = Seq(&[VarInt, List(&Int, 0, ANY), List(&Int, 0, ANY), Bool, Bool]);
const PROFILE_PROPERTIES: Shape = LenientList(&Seq(&[Text(64), STRING, Optional(&Text(1024))]), 16);
const PROFILE_ID: Shape = Seq(&[Long, Long]);
const INT_PROVIDER: Shape = Either(&Int, &Identifier);
const FLOAT_PROVIDER: Shape = Either(&Float, &Identifier);
const SIGN_LINES: Shape = Seq(&[TEXT_NBT, TEXT_NBT, TEXT_NBT, TEXT_NBT]);
const SIGN_TEXT: Shape = Seq(&[SIGN_LINES, Optional(&SIGN_LINES), VarInt, Bool]);
const ANIMATION: Shape = Seq(&[VarInt, COUNT]);

static COMPONENTS: [(&str, Shape); 122] = [
    ("custom_data", Compound),
    ("max_stack_size", Range(1, 99)),
    ("max_damage", POSITIVE),
    ("damage", COUNT),
    ("unbreakable", Unit),
    ("use_effects", Seq(&[Bool, Bool, RATIO])),
    ("custom_name", TEXT_NBT),
    ("minimum_attack_charge", RATIO),
    ("damage_type", Id(DAMAGE_TYPE)),
    ("item_name", TEXT_NBT),
    ("item_model", Identifier),
    ("lore", List(&TEXT_NBT, 0, 256)),
    ("rarity", VarInt),
    ("enchantments", ENCHANTMENTS),
    ("can_place_on", BLOCK_PREDICATES),
    ("can_break", BLOCK_PREDICATES),
    (
        "attribute_modifiers",
        List(
            &Seq(&[
                Id(ATTRIBUTE_REGISTRY),
                Identifier,
                Double,
                VarInt,
                VarInt,
                LenientDispatch(&[Unit, Unit, TEXT_NBT]),
            ]),
            0,
            ANY,
        ),
    ),
    (
        "custom_model_data",
        Seq(&[
            List(&Float, 0, ANY),
            List(&Bool, 0, ANY),
            List(&STRING, 0, ANY),
            List(&Int, 0, ANY),
        ]),
    ),
    (
        "tooltip_display",
        Seq(&[Bool, List(&Id(COMPONENT_TYPE_REGISTRY), 0, ANY)]),
    ),
    ("repair_cost", COUNT),
    ("creative_slot_lock", Unit),
    ("enchantment_glint_override", Bool),
    ("intangible_projectile", Compound),
    ("food", Seq(&[COUNT, Float, Bool])),
    (
        "consumable",
        Seq(&[UNSIGNED_FLOAT, VarInt, SOUND, Bool, CONSUME_EFFECTS]),
    ),
    ("use_remainder", Stack),
    (
        "use_cooldown",
        Seq(&[POSITIVE_FLOAT, Optional(&Identifier)]),
    ),
    ("damage_resistant", HolderSet(DAMAGE_TYPE)),
    (
        "tool",
        Seq(&[
            List(
                &Seq(&[HolderSet(BLOCK), Optional(&POSITIVE_FLOAT), Optional(&Bool)]),
                0,
                ANY,
            ),
            Float,
            COUNT,
            Bool,
        ]),
    ),
    ("weapon", Seq(&[COUNT, UNSIGNED_FLOAT])),
    (
        "attack_range",
        Seq(&[REACH, REACH, REACH, REACH, RATIO, FloatRange(0.0, 2.0)]),
    ),
    ("enchantable", POSITIVE),
    (
        "equippable",
        Seq(&[
            VarInt,
            SOUND,
            Optional(&Identifier),
            Optional(&Identifier),
            Optional(&HolderSet(ENTITY_TYPE_REGISTRY)),
            Bool,
            Bool,
            Bool,
            Bool,
            Bool,
            SOUND,
        ]),
    ),
    ("repairable", HolderSet(ITEM)),
    ("glider", Unit),
    ("tooltip_style", Identifier),
    ("death_protection", CONSUME_EFFECTS),
    (
        "blocks_attacks",
        Seq(&[
            UNSIGNED_FLOAT,
            UNSIGNED_FLOAT,
            List(
                &Seq(&[
                    POSITIVE_FLOAT,
                    Optional(&HolderSet(DAMAGE_TYPE)),
                    Float,
                    Float,
                ]),
                0,
                ANY,
            ),
            UNSIGNED_FLOAT,
            Float,
            Float,
            Optional(&HolderSet(DAMAGE_TYPE)),
            Optional(&SOUND),
            Optional(&SOUND),
        ]),
    ),
    (
        "piercing_weapon",
        Seq(&[Bool, Bool, Optional(&SOUND), Optional(&SOUND)]),
    ),
    (
        "kinetic_weapon",
        Seq(&[
            COUNT,
            COUNT,
            KINETIC_CONDITION,
            KINETIC_CONDITION,
            KINETIC_CONDITION,
            Float,
            Float,
            Optional(&SOUND),
            Optional(&SOUND),
        ]),
    ),
    ("attack_animation", ANIMATION),
    ("interact_animation", ANIMATION),
    ("additional_trade_cost", VarInt),
    ("block_transformer", Id("minecraft:block_transformer")),
    ("villager_food", POSITIVE),
    ("stored_enchantments", ENCHANTMENTS),
    ("dye", VarInt),
    ("dyed_color", Int),
    ("map_id", VarInt),
    ("map_decorations", Content(is_map_decorations)),
    ("map_post_processing", VarInt),
    ("charged_projectiles", List(&Stack, 0, MAX_CHARGE)),
    ("bundle_contents", List(&Stack, 0, ANY)),
    (
        "potion_contents",
        Seq(&[
            Optional(&Id(POTION_REGISTRY)),
            Optional(&Int),
            List(
                &Seq(&[Id(MOB_EFFECT_REGISTRY), Nested(&EFFECT_DETAILS)]),
                0,
                ANY,
            ),
            Optional(&STRING),
        ]),
    ),
    ("potion_duration_scale", UNSIGNED_FLOAT),
    (
        "suspicious_stew_effects",
        List(&Seq(&[Id(MOB_EFFECT_REGISTRY), VarInt]), 0, ANY),
    ),
    (
        "writable_book_content",
        List(&Seq(&[Text(1024), Optional(&Text(1024))]), 0, 100),
    ),
    (
        "written_book_content",
        Seq(&[
            Text(32),
            Optional(&Text(32)),
            STRING,
            Range(0, 3),
            List(&Seq(&[TEXT_NBT, Optional(&TEXT_NBT)]), 0, ANY),
            Bool,
        ]),
    ),
    (
        "trim",
        Seq(&[
            TRIM_MATERIAL_HOLDER,
            Holder(
                "minecraft:trim_pattern",
                &Seq(&[Identifier, TEXT_NBT, Bool]),
            ),
        ]),
    ),
    ("debug_stick_state", Content(is_debug_stick_state)),
    ("entity_data", Seq(&[VarInt, Compound])),
    ("bucket_entity_data", Compound),
    (
        "block_entity_data",
        Seq(&[Id(BLOCK_ENTITY_TYPE_REGISTRY), Compound]),
    ),
    (
        "instrument",
        Holder(
            "minecraft:instrument",
            &Seq(&[SOUND, UNSIGNED_FLOAT, POSITIVE_FLOAT, COUNT, TEXT_NBT]),
        ),
    ),
    ("provides_trim_material", TRIM_MATERIAL_HOLDER),
    ("ominous_bottle_amplifier", Range(0, 4)),
    ("jukebox_playable", Reference("minecraft:jukebox_song")),
    ("provides_banner_patterns", HolderSet(BANNER_PATTERN)),
    ("recipes", Content(is_recipe_list)),
    (
        "lodestone_tracker",
        Seq(&[Optional(&Seq(&[Identifier, Long])), Bool]),
    ),
    ("firework_explosion", EXPLOSION),
    (
        "fireworks",
        Seq(&[Range(i32::MIN, 255), List(&EXPLOSION, 0, 256)]),
    ),
    (
        "profile",
        Seq(&[
            Either(
                &Seq(&[PROFILE_ID, PlayerName, PROFILE_PROPERTIES]),
                &Seq(&[
                    Optional(&PlayerName),
                    Optional(&PROFILE_ID),
                    PROFILE_PROPERTIES,
                ]),
            ),
            Optional(&Identifier),
            Optional(&Identifier),
            Optional(&Identifier),
            Optional(&Bool),
        ]),
    ),
    ("note_block_sound", Identifier),
    (
        "banner_patterns",
        List(
            &Seq(&[Holder(BANNER_PATTERN, &Seq(&[Identifier, STRING])), VarInt]),
            0,
            ANY,
        ),
    ),
    ("base_color", VarInt),
    (
        "pot_decorations",
        Seq(&[
            Optional(&Stack),
            Optional(&Stack),
            Optional(&Stack),
            Optional(&Stack),
        ]),
    ),
    ("container", List(&Optional(&Stack), 0, 256)),
    ("block_state", List(&Seq(&[STRING, STRING]), 0, ANY)),
    (
        "bees",
        List(&Seq(&[VarInt, Compound, VarInt, VarInt]), 0, ANY),
    ),
    ("sulfur_cube_content", Stack),
    ("lock", Content(is_item_predicate)),
    ("container_loot", Content(is_container_loot)),
    ("break_sound", SOUND),
    ("compostable", INT_PROVIDER),
    ("cooking_fuel", Seq(&[INT_PROVIDER, FLOAT_PROVIDER])),
    ("brewing_fuel", Seq(&[INT_PROVIDER, FLOAT_PROVIDER])),
    (
        "mob_visibility",
        Seq(&[HolderSet(ENTITY_TYPE_REGISTRY), FloatRange(0.0, 10.0)]),
    ),
    ("villager/variant", Id(VILLAGER_TYPE_REGISTRY)),
    ("wolf/variant", Id("minecraft:wolf_variant")),
    ("wolf/sound_variant", Id("minecraft:wolf_sound_variant")),
    ("wolf/collar", VarInt),
    ("fox/variant", VarInt),
    ("salmon/size", VarInt),
    ("parrot/variant", VarInt),
    ("tropical_fish/pattern", VarInt),
    ("tropical_fish/base_color", VarInt),
    ("tropical_fish/pattern_color", VarInt),
    ("mooshroom/variant", VarInt),
    ("rabbit/variant", VarInt),
    ("pig/variant", Id("minecraft:pig_variant")),
    ("pig/sound_variant", Id("minecraft:pig_sound_variant")),
    ("cow/variant", Id("minecraft:cow_variant")),
    ("cow/sound_variant", Id("minecraft:cow_sound_variant")),
    ("chicken/variant", Id("minecraft:chicken_variant")),
    (
        "chicken/sound_variant",
        Id("minecraft:chicken_sound_variant"),
    ),
    (
        "zombie_nautilus/variant",
        Id("minecraft:zombie_nautilus_variant"),
    ),
    ("frog/variant", Id("minecraft:frog_variant")),
    ("horse/variant", VarInt),
    ("painting/variant", Reference("minecraft:painting_variant")),
    ("llama/variant", VarInt),
    ("axolotl/variant", VarInt),
    ("cat/variant", Id("minecraft:cat_variant")),
    ("cat/sound_variant", Id("minecraft:cat_sound_variant")),
    ("cat/collar", VarInt),
    ("sheep/color", VarInt),
    ("shulker/color", VarInt),
    (
        "provides_pottery_pattern",
        Id("minecraft:decorated_pot_pattern"),
    ),
    ("sign_text_front", SIGN_TEXT),
    ("sign_text_back", SIGN_TEXT),
    ("waxed", Unit),
    ("cushion/color", VarInt),
];

static REGISTRY_SIZES: LazyLock<HashMap<&'static str, i32>> = LazyLock::new(|| {
    let mut sizes: HashMap<&'static str, i32> = network_data()
        .registries
        .iter()
        .map(|registry| (registry.id.as_str(), registry.entries.len() as i32))
        .collect();
    sizes.insert(ITEM, item_count());
    sizes.insert(BLOCK, blocks_data().blocks.len() as i32);
    for registry in [
        SOUND_EVENT_REGISTRY,
        BLOCK_ENTITY_TYPE_REGISTRY,
        ENTITY_TYPE_REGISTRY,
        COMPONENT_TYPE_REGISTRY,
        MOB_EFFECT_REGISTRY,
        ATTRIBUTE_REGISTRY,
        POTION_REGISTRY,
        VILLAGER_TYPE_REGISTRY,
        COMPONENT_PREDICATE_TYPE_REGISTRY,
    ] {
        let len = static_registry_len(registry)
            .unwrap_or_else(|| panic!("registre {registry} absent de static_registries.json"));
        sizes.insert(registry, len as i32);
    }
    sizes
});

static TAG_NAMES: LazyLock<HashSet<(&'static str, &'static str)>> = LazyLock::new(|| {
    network_data()
        .tags
        .iter()
        .flat_map(|registry| {
            registry
                .tags
                .iter()
                .map(|tag| (registry.registry.as_str(), tag.name.as_str()))
        })
        .collect()
});

pub fn component_type_id(name: &str) -> Option<i32> {
    crate::static_registries::static_registry_id(COMPONENT_TYPE_REGISTRY, name)
}

pub fn component_name(ty: i32) -> Option<&'static str> {
    crate::static_registries::static_registry_name(COMPONENT_TYPE_REGISTRY, ty)
}

pub(crate) fn check_component(ty: i32, cursor: &mut &[u8]) -> Result<(), ProtocolError> {
    check_typed(ty, cursor, 0)
}

fn check_typed(ty: i32, cursor: &mut &[u8], depth: usize) -> Result<(), ProtocolError> {
    let (_, shape) = usize::try_from(ty)
        .ok()
        .and_then(|index| COMPONENTS.get(index))
        .ok_or(ProtocolError::UnknownComponentType(ty))?;
    check(shape, cursor, depth)
}

pub(crate) fn check_stored(
    ty: i32,
    tag: &Tag,
    depth: usize,
    convert: impl FnOnce(&Tag) -> Option<Vec<u8>>,
) -> bool {
    let depth = depth + STORED_COMPONENT_DEPTH;
    let shape = usize::try_from(ty)
        .ok()
        .and_then(|index| COMPONENTS.get(index));
    match shape {
        Some(_) if depth > MAX_COMPONENT_DEPTH => false,
        Some((_, Content(is_valid))) => is_valid(tag, depth),
        Some((_, shape)) => convert(tag).is_some_and(|value| {
            let mut rest = value.as_slice();
            check(shape, &mut rest, depth).is_ok() && rest.is_empty()
        }),
        None => false,
    }
}

pub(crate) fn is_tag(registry: &str, name: &str) -> bool {
    TAG_NAMES.contains(&(registry, name))
}

fn within(value: i32, min: i32, max: i32) -> Result<i32, ProtocolError> {
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(ProtocolError::InvalidComponentValue)
    }
}

fn registry_size(registry: &str) -> Result<i32, ProtocolError> {
    REGISTRY_SIZES
        .get(registry)
        .copied()
        .ok_or(ProtocolError::InvalidComponentValue)
}

fn take_text(cursor: &mut &[u8], max: usize) -> Result<String, ProtocolError> {
    let text = take_string(cursor, max)?;
    if text.encode_utf16().count() > max {
        return Err(ProtocolError::StringTooLong);
    }
    Ok(text)
}

fn take_identifier(cursor: &mut &[u8]) -> Result<String, ProtocolError> {
    let text = take_string(cursor, MAX_TEXT)?;
    identifier(&text).ok_or(ProtocolError::InvalidComponentValue)
}

fn accepted(valid: bool) -> Result<(), ProtocolError> {
    valid
        .then_some(())
        .ok_or(ProtocolError::InvalidComponentContent)
}

fn take_nbt(cursor: &mut &[u8]) -> Result<Tag, ProtocolError> {
    let mut whole = *cursor;
    skip_network_nbt(cursor)?;
    decode_network_nbt(&mut whole).map_err(|_| ProtocolError::InvalidNbt)
}

fn check_partial_predicate(cursor: &mut &[u8]) -> Result<(), ProtocolError> {
    let by_type = take_bool(cursor)?;
    let ty = take_var_int(cursor)?;
    if by_type {
        let name = static_registry_name(COMPONENT_PREDICATE_TYPE_REGISTRY, ty)
            .ok_or(ProtocolError::InvalidComponentValue)?;
        accepted(is_component_predicate(name, &take_nbt(cursor)?))
    } else {
        within(ty, 0, registry_size(COMPONENT_TYPE_REGISTRY)? - 1)?;
        accepted(skip_network_nbt(cursor)? == TAG_COMPOUND)
    }
}

fn check_items(
    shape: &Shape,
    count: i32,
    cursor: &mut &[u8],
    depth: usize,
) -> Result<(), ProtocolError> {
    for _ in 0..count {
        check(shape, cursor, depth)?;
    }
    Ok(())
}

fn check_stack(cursor: &mut &[u8], depth: usize) -> Result<(), ProtocolError> {
    within(take_var_int(cursor)?, 1, registry_size(ITEM)? - 1)?;
    within(take_var_int(cursor)?, 1, MAX_NESTED_COUNT)?;
    let added = within(take_var_int(cursor)?, 0, ANY)?;
    let removed = within(take_var_int(cursor)?, 0, ANY)?;
    for _ in 0..added {
        check(&TypedComponent, cursor, depth)?;
    }
    check_items(&Id(COMPONENT_TYPE_REGISTRY), removed, cursor, depth)
}

pub(crate) fn book_generation(content: &[u8]) -> Option<(i32, std::ops::Range<usize>)> {
    let mut cursor = content;
    check(
        &Seq(&[Text(32), Optional(&Text(32)), STRING]),
        &mut cursor,
        0,
    )
    .ok()?;
    let start = content.len() - cursor.len();
    let generation = take_var_int(&mut cursor).ok()?;
    Some((generation, start..content.len() - cursor.len()))
}

fn check(shape: &Shape, cursor: &mut &[u8], depth: usize) -> Result<(), ProtocolError> {
    if depth > MAX_COMPONENT_DEPTH {
        return Err(ProtocolError::NestingTooDeep);
    }
    let depth = depth + 1;
    match shape {
        Unit => {}
        Bool => {
            take_bool(cursor)?;
        }
        VarInt => {
            take_var_int(cursor)?;
        }
        Range(min, max) => {
            within(take_var_int(cursor)?, *min, *max)?;
        }
        Id(registry) => {
            within(take_var_int(cursor)?, 0, registry_size(registry)? - 1)?;
        }
        Reference(registry) => {
            within(take_var_int(cursor)?, 1, registry_size(registry)?)?;
        }
        Int => match read_i32(cursor)? {
            Some((_, consumed)) => *cursor = &cursor[consumed..],
            None => return Err(ProtocolError::UnexpectedEof),
        },
        Long => {
            take_i64(cursor)?;
        }
        Float => {
            take_f32(cursor)?;
        }
        FloatRange(min, max) => {
            let value = take_f32(cursor)?;
            if value.total_cmp(min).is_lt() || value.total_cmp(max).is_gt() {
                return Err(ProtocolError::InvalidComponentValue);
            }
        }
        Double => {
            take_f64(cursor)?;
        }
        Text(max) => {
            take_text(cursor, *max)?;
        }
        PlayerName => {
            let name = take_string(cursor, crate::MAX_USERNAME_LEN)?;
            if !name.chars().all(|c| ('!'..='~').contains(&c)) {
                return Err(ProtocolError::InvalidComponentValue);
            }
        }
        Identifier => {
            take_identifier(cursor)?;
        }
        Compound => accepted(skip_network_nbt(cursor)? == TAG_COMPOUND)?,
        Content(is_valid) => accepted(is_valid(&take_nbt(cursor)?, depth))?,
        PartialPredicate => check_partial_predicate(cursor)?,
        Optional(inner) => {
            if take_bool(cursor)? {
                check(inner, cursor, depth)?;
            }
        }
        Either(left, right) => {
            let side = if take_bool(cursor)? { left } else { right };
            check(side, cursor, depth)?;
        }
        List(inner, min, max) => {
            let count = take_var_int(cursor)?;
            if count < 0 {
                return Err(ProtocolError::PrefixedArrayLengthNegative);
            }
            if count > *max {
                return Err(ProtocolError::PrefixedArrayTooLong);
            }
            within(count, *min, *max)?;
            check_items(inner, count, cursor, depth)?;
        }
        LenientList(inner, max) => {
            let count = take_var_int(cursor)?;
            if count > *max {
                return Err(ProtocolError::PrefixedArrayTooLong);
            }
            check_items(inner, count, cursor, depth)?;
        }
        Holder(registry, direct) => {
            if within(take_var_int(cursor)?, 0, registry_size(registry)?)? == 0 {
                check(direct, cursor, depth)?;
            }
        }
        HolderSet(registry) => {
            let raw = within(take_var_int(cursor)?, 0, ANY)?;
            if raw == 0 {
                let tag = take_identifier(cursor)?;
                if !is_tag(registry, &tag) {
                    return Err(ProtocolError::InvalidComponentValue);
                }
            } else {
                check_items(&Id(registry), raw - 1, cursor, depth)?;
            }
        }
        Seq(parts) => {
            for part in *parts {
                check(part, cursor, depth)?;
            }
        }
        Dispatch(cases) => {
            let raw = take_var_int(cursor)?;
            let case = usize::try_from(raw)
                .ok()
                .and_then(|index| cases.get(index))
                .ok_or(ProtocolError::InvalidComponentValue)?;
            check(case, cursor, depth)?;
        }
        LenientDispatch(cases) => {
            let raw = take_var_int(cursor)?;
            if let Some(case) = usize::try_from(raw).ok().and_then(|index| cases.get(index)) {
                check(case, cursor, depth)?;
            }
        }
        Nested(inner) => check(inner, cursor, depth)?,
        TypedComponent => {
            let ty = take_var_int(cursor)?;
            check_typed(ty, cursor, depth)?;
        }
        Stack => check_stack(cursor, depth)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORPUS: &str = include_str!("../tests/data/components-26.3.txt");

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn disagreements(corpus: &str) -> Vec<String> {
        let mut out = Vec::new();
        for line in corpus.lines() {
            let mut fields = line.split(' ');
            let ty: i32 = fields.next().unwrap().parse().unwrap();
            let verdict = fields.next().unwrap();
            let expected: usize = fields.next().unwrap().parse().unwrap();
            let bytes = unhex(fields.next().unwrap());
            let mut cursor = bytes.as_slice();
            let outcome = check_component(ty, &mut cursor);
            let consumed = bytes.len() - cursor.len();
            let agrees = match verdict {
                "y" => outcome.is_ok() && consumed == expected,
                "n" | "r" => outcome.is_err(),
                "s" => outcome.is_err(),
                other => panic!("verdict inconnu : {other}"),
            };
            if !agrees {
                out.push(format!("{line} -> {outcome:?} apres {consumed} octets"));
            }
        }
        out
    }

    #[test]
    fn table_follows_the_component_registry() {
        for (index, (name, _)) in COMPONENTS.iter().enumerate() {
            assert_eq!(
                component_name(index as i32),
                Some(format!("minecraft:{name}").as_str())
            );
        }
        assert_eq!(component_name(COMPONENTS.len() as i32), None);
        assert_eq!(component_name(-1), None);
    }

    #[test]
    fn verdicts_match_the_reference_server() {
        let covered: HashSet<&str> = CORPUS
            .lines()
            .filter(|line| line.split(' ').nth(1) == Some("y"))
            .filter_map(|line| line.split(' ').next())
            .collect();
        assert_eq!(covered.len(), COMPONENTS.len());
        let found = disagreements(CORPUS);
        assert!(found.is_empty(), "{}\n{}", found.len(), found.join("\n"));
    }
}
