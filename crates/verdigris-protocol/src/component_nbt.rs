use crate::blocks::{block_id_of_name, blocks_data, item_id_of_name, item_name_of_id};
use crate::component_shape::{component_name, component_type_id};
use crate::components::ItemComponents;
use crate::container::take_i32;
use crate::nbtfile::{Compound, Tag, TagList, decode_network_nbt, encode_network_nbt};
use crate::network::network_data;
use crate::play::{take_bool, take_f32, take_f64, take_i64, take_string, take_var_int};
use crate::primitives::write_string;
use crate::static_registries::{
    ATTRIBUTE_REGISTRY, BLOCK_ENTITY_TYPE_REGISTRY, COMPONENT_TYPE_REGISTRY, ENTITY_TYPE_REGISTRY,
    MOB_EFFECT_REGISTRY, POTION_REGISTRY, SOUND_EVENT_REGISTRY, VILLAGER_TYPE_REGISTRY,
    static_registry_id, static_registry_name,
};
use crate::varint::write_var_int;

const ITEM: &str = "minecraft:item";
const BLOCK: &str = "minecraft:block";
const DAMAGE_TYPE: &str = "minecraft:damage_type";
const ENCHANTMENT: &str = "minecraft:enchantment";
const BANNER_PATTERN: &str = "minecraft:banner_pattern";
const REMOVED: char = '!';
const MAX_TEXT: usize = 32767;
const FILE_DEPTH: usize = 16;
const MAX_FORM_DEPTH: usize = 64;

pub(crate) enum Form {
    Unit,
    Bool,
    Number,
    SmallNumber,
    Int,
    Float,
    Double,
    Text,
    Id,
    Nbt,
    Name(&'static str),
    Choice(&'static [&'static str]),
    Codes(&'static [(i32, &'static str)]),
    Holder(&'static str, &'static [Field]),
    HolderSet(&'static str),
    List(&'static Form),
    Four(&'static Form),
    Levels(&'static str),
    Pairs,
    Typed(&'static str),
    Variant(&'static [(&'static str, &'static [Field])]),
    Record(&'static [Field]),
    BlockPos,
    Uuid,
    Profile,
    Stack,
    Slots,
}

pub(crate) enum Presence {
    Always,
    Optional,
    Omitted(&'static [u8]),
    Written(&'static [u8]),
}

pub(crate) struct Field(
    pub(crate) &'static str,
    pub(crate) &'static Form,
    pub(crate) Presence,
);

use Form::*;
use Presence::*;

const COLORS: Form = Choice(&[
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
]);
const SOUND: Form = Holder(
    SOUND_EVENT_REGISTRY,
    &[
        Field("sound_id", &Id, Always),
        Field("range", &Float, Optional),
    ],
);
static PROFILE_PROPERTIES: Form = List(&Record(&[
    Field("name", &Text, Always),
    Field("value", &Text, Always),
    Field("signature", &Text, Optional),
]));
static SKIN_MODEL: Form = Choice(&["wide", "slim"]);
static RESOLVED_PROFILE: [Field; 7] = [
    Field("id", &Uuid, Always),
    Field("name", &Text, Always),
    Field("properties", &PROFILE_PROPERTIES, Omitted(&[0])),
    Field("texture", &Id, Optional),
    Field("cape", &Id, Optional),
    Field("elytra", &Id, Optional),
    Field("model", &SKIN_MODEL, Optional),
];
static PARTIAL_PROFILE: [Field; 7] = [
    Field("name", &Text, Optional),
    Field("id", &Uuid, Optional),
    Field("properties", &PROFILE_PROPERTIES, Omitted(&[0])),
    Field("texture", &Id, Optional),
    Field("cape", &Id, Optional),
    Field("elytra", &Id, Optional),
    Field("model", &SKIN_MODEL, Optional),
];
const RAW_TEXT: Form = Record(&[
    Field("raw", &Text, Always),
    Field("filtered", &Text, Optional),
]);
const RAW_NBT: Form = Record(&[
    Field("raw", &Nbt, Always),
    Field("filtered", &Nbt, Optional),
]);
static HIDDEN_EFFECT: Form = Record(&[
    Field("amplifier", &SmallNumber, Omitted(&[0])),
    Field("duration", &Number, Omitted(&[0])),
    Field("ambient", &Bool, Omitted(&[0])),
    Field("show_particles", &Bool, Omitted(&[1])),
    Field("show_icon", &Bool, Written(&[1])),
    Field("hidden_effect", &HIDDEN_EFFECT, Optional),
]);
const EFFECTS: Form = List(&Record(&[
    Field("id", &Name(MOB_EFFECT_REGISTRY), Always),
    Field("amplifier", &SmallNumber, Omitted(&[0])),
    Field("duration", &Number, Omitted(&[0])),
    Field("ambient", &Bool, Omitted(&[0])),
    Field("show_particles", &Bool, Omitted(&[1])),
    Field("show_icon", &Bool, Written(&[1])),
    Field("hidden_effect", &HIDDEN_EFFECT, Optional),
]));
const CONSUME_EFFECTS: Form = List(&Variant(&[
    (
        "minecraft:apply_effects",
        &[
            Field("effects", &EFFECTS, Always),
            Field("probability", &Float, Omitted(&[0x3F, 0x80, 0, 0])),
        ],
    ),
    (
        "minecraft:remove_effects",
        &[Field("effects", &HolderSet(MOB_EFFECT_REGISTRY), Always)],
    ),
    ("minecraft:clear_all_effects", &[]),
    (
        "minecraft:teleport_randomly",
        &[
            Field("diameter", &Float, Omitted(&[0x41, 0x80, 0, 0])),
            Field("directional_particles", &Bool, Omitted(&[1])),
        ],
    ),
    ("minecraft:play_sound", &[Field("sound", &SOUND, Always)]),
]));
const EXPLOSION: Form = Record(&[
    Field(
        "shape",
        &Choice(&["small_ball", "large_ball", "star", "creeper", "burst"]),
        Always,
    ),
    Field("colors", &List(&Int), Omitted(&[0])),
    Field("fade_colors", &List(&Int), Omitted(&[0])),
    Field("has_trail", &Bool, Omitted(&[0])),
    Field("has_twinkle", &Bool, Omitted(&[0])),
]);
const SIGN_TEXT: Form = Record(&[
    Field("messages", &Four(&Nbt), Always),
    Field("filtered_messages", &Four(&Nbt), Optional),
    Field("color", &COLORS, Written(&[15])),
    Field("has_glowing_text", &Bool, Written(&[0])),
]);

static FORMS: [(&str, Form); 107] = [
    ("custom_data", Nbt),
    ("max_stack_size", Number),
    ("max_damage", Number),
    ("damage", Number),
    ("unbreakable", Unit),
    (
        "use_effects",
        Record(&[
            Field("can_sprint", &Bool, Omitted(&[0])),
            Field("interact_vibrations", &Bool, Omitted(&[1])),
            Field(
                "speed_multiplier",
                &Float,
                Omitted(&[0x3E, 0x4C, 0xCC, 0xCD]),
            ),
        ]),
    ),
    ("custom_name", Nbt),
    ("minimum_attack_charge", Float),
    ("damage_type", Name(DAMAGE_TYPE)),
    ("item_name", Nbt),
    ("item_model", Id),
    ("lore", List(&Nbt)),
    ("rarity", Choice(&["common", "uncommon", "rare", "epic"])),
    ("enchantments", Levels(ENCHANTMENT)),
    (
        "attribute_modifiers",
        List(&Record(&[
            Field("type", &Name(ATTRIBUTE_REGISTRY), Always),
            Field("id", &Id, Always),
            Field("amount", &Double, Always),
            Field(
                "operation",
                &Choice(&["add_value", "add_multiplied_base", "add_multiplied_total"]),
                Always,
            ),
            Field(
                "slot",
                &Choice(&[
                    "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor",
                    "body", "saddle",
                ]),
                Omitted(&[0]),
            ),
            Field(
                "display",
                &Variant(&[
                    ("default", &[]),
                    ("hidden", &[]),
                    ("override", &[Field("value", &Nbt, Always)]),
                ]),
                Omitted(&[0]),
            ),
        ])),
    ),
    (
        "custom_model_data",
        Record(&[
            Field("floats", &List(&Float), Omitted(&[0])),
            Field("flags", &List(&Bool), Omitted(&[0])),
            Field("strings", &List(&Text), Omitted(&[0])),
            Field("colors", &List(&Int), Omitted(&[0])),
        ]),
    ),
    (
        "tooltip_display",
        Record(&[
            Field("hide_tooltip", &Bool, Omitted(&[0])),
            Field(
                "hidden_components",
                &List(&Name(COMPONENT_TYPE_REGISTRY)),
                Omitted(&[0]),
            ),
        ]),
    ),
    ("repair_cost", Number),
    ("enchantment_glint_override", Bool),
    ("intangible_projectile", Nbt),
    (
        "food",
        Record(&[
            Field("nutrition", &Number, Always),
            Field("saturation", &Float, Always),
            Field("can_always_eat", &Bool, Omitted(&[0])),
        ]),
    ),
    (
        "consumable",
        Record(&[
            Field(
                "consume_seconds",
                &Float,
                Omitted(&[0x3F, 0xCC, 0xCC, 0xCD]),
            ),
            Field(
                "animation",
                &Choice(&[
                    "none",
                    "eat",
                    "drink",
                    "block",
                    "bow",
                    "trident",
                    "crossbow",
                    "spyglass",
                    "toot_horn",
                    "brush",
                    "bundle",
                    "spear",
                ]),
                Omitted(&[1]),
            ),
            Field("sound", &SOUND, Omitted(&[0xBF, 0x05])),
            Field("has_consume_particles", &Bool, Omitted(&[1])),
            Field("on_consume_effects", &CONSUME_EFFECTS, Omitted(&[0])),
        ]),
    ),
    ("use_remainder", Stack),
    (
        "use_cooldown",
        Record(&[
            Field("seconds", &Float, Always),
            Field("cooldown_group", &Id, Optional),
        ]),
    ),
    (
        "damage_resistant",
        Record(&[Field("types", &HolderSet(DAMAGE_TYPE), Always)]),
    ),
    (
        "tool",
        Record(&[
            Field(
                "rules",
                &List(&Record(&[
                    Field("blocks", &HolderSet(BLOCK), Always),
                    Field("speed", &Float, Optional),
                    Field("correct_for_drops", &Bool, Optional),
                ])),
                Always,
            ),
            Field("default_mining_speed", &Float, Omitted(&[0x3F, 0x80, 0, 0])),
            Field("damage_per_block", &Number, Omitted(&[1])),
            Field("can_destroy_blocks_in_creative", &Bool, Omitted(&[1])),
        ]),
    ),
    (
        "weapon",
        Record(&[
            Field("item_damage_per_attack", &Number, Omitted(&[1])),
            Field("disable_blocking_for_seconds", &Float, Omitted(&[0; 4])),
        ]),
    ),
    (
        "attack_range",
        Record(&[
            Field("min_reach", &Float, Omitted(&[0; 4])),
            Field("max_reach", &Float, Omitted(&[0x40, 0x40, 0, 0])),
            Field("min_creative_reach", &Float, Omitted(&[0; 4])),
            Field("max_creative_reach", &Float, Omitted(&[0x40, 0xA0, 0, 0])),
            Field("hitbox_margin", &Float, Omitted(&[0x3E, 0x99, 0x99, 0x9A])),
            Field("mob_factor", &Float, Omitted(&[0x3F, 0x80, 0, 0])),
        ]),
    ),
    (
        "equippable",
        Record(&[
            Field(
                "slot",
                &Choice(&[
                    "mainhand", "feet", "legs", "chest", "head", "offhand", "body", "saddle",
                ]),
                Always,
            ),
            Field("equip_sound", &SOUND, Omitted(&[0x47])),
            Field("asset_id", &Id, Optional),
            Field("camera_overlay", &Id, Optional),
            Field(
                "allowed_entities",
                &HolderSet(ENTITY_TYPE_REGISTRY),
                Optional,
            ),
            Field("dispensable", &Bool, Omitted(&[1])),
            Field("swappable", &Bool, Omitted(&[1])),
            Field("damage_on_hurt", &Bool, Omitted(&[1])),
            Field("equip_on_interact", &Bool, Omitted(&[0])),
            Field("can_be_sheared", &Bool, Omitted(&[0])),
            Field("shearing_sound", &SOUND, Omitted(&[0xA8, 0x0B])),
        ]),
    ),
    ("enchantable", Record(&[Field("value", &Number, Always)])),
    (
        "repairable",
        Record(&[Field("items", &HolderSet(ITEM), Always)]),
    ),
    ("glider", Unit),
    ("tooltip_style", Id),
    (
        "death_protection",
        Record(&[Field("death_effects", &CONSUME_EFFECTS, Omitted(&[0]))]),
    ),
    (
        "villager_food",
        Record(&[Field("nutrition", &Number, Always)]),
    ),
    ("stored_enchantments", Levels(ENCHANTMENT)),
    ("dye", COLORS),
    ("dyed_color", Int),
    ("map_id", Number),
    ("map_decorations", Nbt),
    ("charged_projectiles", List(&Stack)),
    ("bundle_contents", List(&Stack)),
    (
        "potion_contents",
        Record(&[
            Field("potion", &Name(POTION_REGISTRY), Optional),
            Field("custom_color", &Int, Optional),
            Field("custom_effects", &EFFECTS, Omitted(&[0])),
            Field("custom_name", &Text, Optional),
        ]),
    ),
    ("potion_duration_scale", Float),
    (
        "suspicious_stew_effects",
        List(&Record(&[
            Field("id", &Name(MOB_EFFECT_REGISTRY), Always),
            Field("duration", &Number, Omitted(&[0xA0, 0x01])),
        ])),
    ),
    (
        "writable_book_content",
        Record(&[Field("pages", &List(&RAW_TEXT), Omitted(&[0]))]),
    ),
    (
        "written_book_content",
        Record(&[
            Field("title", &RAW_TEXT, Always),
            Field("author", &Text, Always),
            Field("generation", &Number, Omitted(&[0])),
            Field("pages", &List(&RAW_NBT), Omitted(&[0])),
            Field("resolved", &Bool, Omitted(&[0])),
        ]),
    ),
    (
        "trim",
        Record(&[
            Field("material", &Holder("minecraft:trim_material", &[]), Always),
            Field("pattern", &Holder("minecraft:trim_pattern", &[]), Always),
        ]),
    ),
    ("debug_stick_state", Nbt),
    ("entity_data", Typed(ENTITY_TYPE_REGISTRY)),
    ("bucket_entity_data", Nbt),
    ("block_entity_data", Typed(BLOCK_ENTITY_TYPE_REGISTRY)),
    ("instrument", Holder("minecraft:instrument", &[])),
    (
        "provides_trim_material",
        Holder("minecraft:trim_material", &[]),
    ),
    ("ominous_bottle_amplifier", Number),
    ("jukebox_playable", Holder("minecraft:jukebox_song", &[])),
    ("provides_banner_patterns", HolderSet(BANNER_PATTERN)),
    ("recipes", Nbt),
    (
        "lodestone_tracker",
        Record(&[
            Field(
                "target",
                &Record(&[
                    Field("dimension", &Id, Always),
                    Field("pos", &BlockPos, Always),
                ]),
                Optional,
            ),
            Field("tracked", &Bool, Omitted(&[1])),
        ]),
    ),
    ("firework_explosion", EXPLOSION),
    (
        "fireworks",
        Record(&[
            Field("flight_duration", &SmallNumber, Omitted(&[0])),
            Field("explosions", &List(&EXPLOSION), Omitted(&[0])),
        ]),
    ),
    ("profile", Profile),
    ("note_block_sound", Id),
    (
        "banner_patterns",
        List(&Record(&[
            Field(
                "pattern",
                &Holder(
                    BANNER_PATTERN,
                    &[
                        Field("asset_id", &Id, Always),
                        Field("translation_key", &Text, Always),
                    ],
                ),
                Always,
            ),
            Field("color", &COLORS, Always),
        ])),
    ),
    ("base_color", COLORS),
    (
        "pot_decorations",
        Record(&[
            Field("back", &Stack, Optional),
            Field("left", &Stack, Optional),
            Field("right", &Stack, Optional),
            Field("front", &Stack, Optional),
        ]),
    ),
    ("container", Slots),
    ("block_state", Pairs),
    (
        "bees",
        List(&Record(&[
            Field("entity_data", &Typed(ENTITY_TYPE_REGISTRY), Always),
            Field("ticks_in_hive", &Number, Always),
            Field("min_ticks_in_hive", &Number, Always),
        ])),
    ),
    ("sulfur_cube_content", Stack),
    ("lock", Nbt),
    ("container_loot", Nbt),
    ("break_sound", SOUND),
    ("villager/variant", Name(VILLAGER_TYPE_REGISTRY)),
    ("wolf/variant", Name("minecraft:wolf_variant")),
    ("wolf/sound_variant", Name("minecraft:wolf_sound_variant")),
    ("wolf/collar", COLORS),
    ("fox/variant", Choice(&["red", "snow"])),
    ("salmon/size", Choice(&["small", "medium", "large"])),
    (
        "parrot/variant",
        Choice(&["red_blue", "blue", "green", "yellow_blue", "gray"]),
    ),
    (
        "tropical_fish/pattern",
        Codes(&[
            (0, "kob"),
            (0x100, "sunstreak"),
            (0x200, "snooper"),
            (0x300, "dasher"),
            (0x400, "brinely"),
            (0x500, "spotty"),
            (1, "flopper"),
            (0x101, "stripey"),
            (0x201, "glitter"),
            (0x301, "blockfish"),
            (0x401, "betty"),
            (0x501, "clayfish"),
        ]),
    ),
    ("tropical_fish/base_color", COLORS),
    ("tropical_fish/pattern_color", COLORS),
    ("mooshroom/variant", Choice(&["red", "brown"])),
    (
        "rabbit/variant",
        Codes(&[
            (0, "brown"),
            (1, "white"),
            (2, "black"),
            (3, "white_splotched"),
            (4, "gold"),
            (5, "salt"),
            (99, "evil"),
        ]),
    ),
    ("pig/variant", Name("minecraft:pig_variant")),
    ("pig/sound_variant", Name("minecraft:pig_sound_variant")),
    ("cow/variant", Name("minecraft:cow_variant")),
    ("cow/sound_variant", Name("minecraft:cow_sound_variant")),
    ("chicken/variant", Name("minecraft:chicken_variant")),
    (
        "chicken/sound_variant",
        Name("minecraft:chicken_sound_variant"),
    ),
    (
        "zombie_nautilus/variant",
        Name("minecraft:zombie_nautilus_variant"),
    ),
    ("frog/variant", Name("minecraft:frog_variant")),
    (
        "horse/variant",
        Choice(&[
            "white",
            "creamy",
            "chestnut",
            "brown",
            "black",
            "gray",
            "dark_brown",
        ]),
    ),
    (
        "painting/variant",
        Holder("minecraft:painting_variant", &[]),
    ),
    (
        "llama/variant",
        Choice(&["creamy", "white", "brown", "gray"]),
    ),
    (
        "axolotl/variant",
        Choice(&["lucy", "wild", "gold", "cyan", "blue"]),
    ),
    ("cat/variant", Name("minecraft:cat_variant")),
    ("cat/sound_variant", Name("minecraft:cat_sound_variant")),
    ("cat/collar", COLORS),
    ("sheep/color", COLORS),
    ("shulker/color", COLORS),
    (
        "provides_pottery_pattern",
        Name("minecraft:decorated_pot_pattern"),
    ),
    ("sign_text_front", SIGN_TEXT),
    ("sign_text_back", SIGN_TEXT),
    ("waxed", Unit),
    ("cushion/color", COLORS),
];

pub(crate) fn form_of(ty: i32) -> Option<&'static Form> {
    let name = component_name(ty)?.strip_prefix("minecraft:")?;
    FORMS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, form)| form)
}

fn entry_name(registry: &str, id: i32) -> Option<&'static str> {
    match registry {
        ITEM => item_name_of_id(id),
        BLOCK => blocks_data()
            .blocks
            .get(usize::try_from(id).ok()?)
            .map(|block| block.name.as_str()),
        _ => static_registry_name(registry, id)
            .or_else(|| network_data().registry(registry)?.entry_name(id)),
    }
}

pub(crate) fn entry_id(registry: &str, name: &str) -> Option<i32> {
    match registry {
        ITEM => item_id_of_name(name),
        BLOCK => block_id_of_name(name),
        _ => static_registry_id(registry, name)
            .or_else(|| network_data().registry(registry)?.entry_id(name)),
    }
}

fn list(items: Vec<Tag>) -> Tag {
    Tag::List(TagList::wrapping(items))
}

fn count(cursor: &mut &[u8]) -> Option<usize> {
    usize::try_from(take_var_int(cursor).ok()?).ok()
}

fn read(form: &Form, cursor: &mut &[u8], depth: usize) -> Option<Tag> {
    let depth = depth.checked_sub(1)?;
    Some(match form {
        Unit => Tag::Compound(Compound::new()),
        Bool => Tag::Byte(i8::from(take_bool(cursor).ok()?)),
        Number => Tag::Int(take_var_int(cursor).ok()?),
        SmallNumber => Tag::Byte(i8::try_from(take_var_int(cursor).ok()?).ok()?),
        Int => {
            let (bytes, rest) = cursor.split_first_chunk::<4>()?;
            *cursor = rest;
            Tag::Int(i32::from_be_bytes(*bytes))
        }
        Float => Tag::Float(take_f32(cursor).ok()?),
        Double => Tag::Double(take_f64(cursor).ok()?),
        Text | Id => Tag::text(&take_string(cursor, MAX_TEXT).ok()?),
        Nbt => decode_network_nbt(cursor).ok()?,
        Name(registry) => Tag::text(entry_name(registry, take_var_int(cursor).ok()?)?),
        Choice(names) => Tag::text(names.get(count(cursor)?)?),
        Codes(codes) => {
            let code = take_var_int(cursor).ok()?;
            Tag::text(codes.iter().find(|(known, _)| *known == code)?.1)
        }
        Holder(registry, direct) => match take_var_int(cursor).ok()? {
            0 if direct.is_empty() => return None,
            0 => read(&Record(direct), cursor, depth)?,
            raw => Tag::text(entry_name(registry, raw - 1)?),
        },
        HolderSet(registry) => read_holder_set(registry, cursor)?,
        List(inner) => {
            let len = count(cursor)?;
            list(
                (0..len)
                    .map(|_| read(inner, cursor, depth))
                    .collect::<Option<_>>()?,
            )
        }
        Four(inner) => list(
            (0..4)
                .map(|_| read(inner, cursor, depth))
                .collect::<Option<_>>()?,
        ),
        Levels(registry) => {
            let mut levels = Compound::new();
            for _ in 0..count(cursor)? {
                let name = entry_name(registry, take_var_int(cursor).ok()?)?;
                levels.set(name, Tag::Int(take_var_int(cursor).ok()?));
            }
            Tag::Compound(levels)
        }
        Pairs => {
            let mut pairs = Compound::new();
            for _ in 0..count(cursor)? {
                let key = take_string(cursor, MAX_TEXT).ok()?;
                pairs.set(&key, read(&Text, cursor, depth)?);
            }
            Tag::Compound(pairs)
        }
        Typed(registry) => {
            let name = read(&Name(registry), cursor, depth)?;
            let Tag::Compound(mut data) = read(&Nbt, cursor, depth)? else {
                return None;
            };
            if data.get("id").is_some() {
                return None;
            }
            data.set("id", name);
            Tag::Compound(data)
        }
        Variant(cases) => {
            let (name, fields) = cases.get(count(cursor)?)?;
            let mut out = Compound::new();
            out.set("type", Tag::text(name));
            read_fields(fields, cursor, &mut out, depth)?;
            Tag::Compound(out)
        }
        Record(fields) => {
            let mut out = Compound::new();
            read_fields(fields, cursor, &mut out, depth)?;
            Tag::Compound(out)
        }
        BlockPos => {
            let packed = take_i64(cursor).ok()?;
            Tag::IntArray(vec![
                (packed >> 38) as i32,
                (packed << 52 >> 52) as i32,
                (packed << 26 >> 38) as i32,
            ])
        }
        Uuid => Tag::IntArray(
            (0..4)
                .map(|_| take_i32(cursor).ok())
                .collect::<Option<_>>()?,
        ),
        Profile => {
            let fields = if take_bool(cursor).ok()? {
                &RESOLVED_PROFILE
            } else {
                &PARTIAL_PROFILE
            };
            let mut out = Compound::new();
            read_fields(fields, cursor, &mut out, depth)?;
            Tag::Compound(out)
        }
        Stack => Tag::Compound(read_stack(cursor, depth)?),
        Slots => {
            let mut slots = Vec::new();
            for index in 0..count(cursor)? {
                if take_bool(cursor).ok()? {
                    let mut slot = Compound::new();
                    slot.set("slot", Tag::Int(i32::try_from(index).ok()?));
                    slot.set("item", Tag::Compound(read_stack(cursor, depth)?));
                    slots.push(slot);
                }
            }
            Tag::List(TagList::compounds(slots))
        }
    })
}

fn read_holder_set(registry: &str, cursor: &mut &[u8]) -> Option<Tag> {
    let raw = count(cursor)?;
    if raw == 0 {
        let tag = take_string(cursor, MAX_TEXT).ok()?;
        return Some(Tag::text(&format!("#{tag}")));
    }
    let mut names = (1..raw)
        .map(|_| Some(Tag::text(entry_name(registry, take_var_int(cursor).ok()?)?)))
        .collect::<Option<Vec<Tag>>>()?;
    if names.len() == 1 {
        names.pop()
    } else {
        Some(list(names))
    }
}

fn read_fields(
    fields: &[Field],
    cursor: &mut &[u8],
    out: &mut Compound,
    depth: usize,
) -> Option<()> {
    for Field(name, form, presence) in fields {
        let start = *cursor;
        let tag = match presence {
            Optional if !take_bool(cursor).ok()? => continue,
            _ => read(form, cursor, depth)?,
        };
        let raw = &start[..start.len() - cursor.len()];
        if !matches!(presence, Omitted(default) if *default == raw) {
            out.set(name, tag);
        }
    }
    Some(())
}

fn read_stack(cursor: &mut &[u8], depth: usize) -> Option<Compound> {
    let mut entry = Compound::new();
    entry.set(
        "id",
        Tag::text(item_name_of_id(take_var_int(cursor).ok()?)?),
    );
    let held = take_var_int(cursor).ok()?;
    if held != 1 {
        entry.set("count", Tag::Int(held));
    }
    let added = count(cursor)?;
    let removed = count(cursor)?;
    let mut patch = Compound::new();
    for _ in 0..added {
        let ty = take_var_int(cursor).ok()?;
        patch.set(component_name(ty)?, read(form_of(ty)?, cursor, depth)?);
    }
    for _ in 0..removed {
        let name = component_name(take_var_int(cursor).ok()?)?;
        patch.set(&format!("{REMOVED}{name}"), Tag::Compound(Compound::new()));
    }
    if !patch.is_empty() {
        entry.set("components", Tag::Compound(patch));
    }
    Some(entry)
}

fn write(form: &Form, tag: &Tag, out: &mut Vec<u8>, depth: usize) -> Option<()> {
    let depth = depth.checked_sub(1)?;
    match form {
        Unit => return tag.as_compound()?.is_empty().then_some(()),
        Bool => out.push(u8::from(tag.as_i32()? != 0)),
        Number | SmallNumber => write_var_int(tag.as_i32()?, out),
        Int => out.extend_from_slice(&tag.as_i32()?.to_be_bytes()),
        Float => out.extend_from_slice(&(tag.as_f64()? as f32).to_be_bytes()),
        Double => out.extend_from_slice(&tag.as_f64()?.to_be_bytes()),
        Text | Id => write_string(&tag.as_text()?, out),
        Nbt => encode_network_nbt(tag, 1, out).ok()?,
        Name(registry) => write_var_int(entry_id(registry, &tag.as_text()?)?, out),
        Choice(names) => {
            let name = tag.as_text()?;
            let index = names.iter().position(|known| *known == name)?;
            write_var_int(i32::try_from(index).ok()?, out);
        }
        Codes(codes) => {
            let name = tag.as_text()?;
            write_var_int(codes.iter().find(|(_, known)| *known == name)?.0, out);
        }
        Holder(registry, direct) => match tag.as_text() {
            Some(name) => write_var_int(entry_id(registry, &name)? + 1, out),
            None if direct.is_empty() => return None,
            None => {
                out.push(0);
                write(&Record(direct), tag, out, depth)?;
            }
        },
        HolderSet(registry) => write_holder_set(registry, tag, out)?,
        List(inner) => {
            let items = tag.as_list()?;
            write_var_int(i32::try_from(items.len()).ok()?, out);
            for item in items {
                write(inner, item.unwrapped(), out, depth)?;
            }
        }
        Four(inner) => {
            let items = tag.as_list().filter(|items| items.len() == 4)?;
            for item in items {
                write(inner, item.unwrapped(), out, depth)?;
            }
        }
        Levels(registry) => {
            let levels = tag.as_compound()?;
            write_var_int(i32::try_from(levels.len()).ok()?, out);
            for (name, level) in levels.iter() {
                write_var_int(entry_id(registry, &name.to_text()?)?, out);
                write_var_int(level.as_i32()?, out);
            }
        }
        Pairs => {
            let pairs = tag.as_compound()?;
            write_var_int(i32::try_from(pairs.len()).ok()?, out);
            for (name, value) in pairs.iter() {
                write_string(&name.to_text()?, out);
                write(&Text, value, out, depth)?;
            }
        }
        Typed(registry) => {
            let mut data = tag.as_compound()?.clone();
            write(&Name(registry), &data.remove("id")?, out, depth)?;
            write(&Nbt, &Tag::Compound(data), out, depth)?;
        }
        Variant(cases) => {
            let mut left = tag.as_compound()?.clone();
            let name = left.remove("type")?.as_text()?;
            let index = cases.iter().position(|(known, _)| *known == name)?;
            write_var_int(i32::try_from(index).ok()?, out);
            write_fields(cases[index].1, left, out, depth)?;
        }
        Record(fields) => write_fields(fields, tag.as_compound()?.clone(), out, depth)?,
        BlockPos => {
            let Tag::IntArray(pos) = tag else {
                return None;
            };
            let [x, y, z] = pos.as_slice().try_into().ok()?;
            let [x, y, z]: [i64; 3] = [x, y, z].map(i64::from);
            let packed = (x & 0x3FF_FFFF) << 38 | (z & 0x3FF_FFFF) << 12 | y & 0xFFF;
            out.extend_from_slice(&packed.to_be_bytes());
        }
        Uuid => {
            let Tag::IntArray(parts) = tag else {
                return None;
            };
            for part in <[i32; 4]>::try_from(parts.as_slice()).ok()? {
                out.extend_from_slice(&part.to_be_bytes());
            }
        }
        Profile => {
            let profile = tag.as_compound()?;
            let resolved = profile.get("id").and(profile.get("name")).is_some();
            out.push(u8::from(resolved));
            let fields = if resolved {
                &RESOLVED_PROFILE
            } else {
                &PARTIAL_PROFILE
            };
            write_fields(fields, profile.clone(), out, depth)?;
        }
        Stack => write_stack(tag.as_compound()?, out, depth)?,
        Slots => write_slots(tag.as_list()?, out, depth)?,
    }
    Some(())
}

fn write_holder_set(registry: &str, tag: &Tag, out: &mut Vec<u8>) -> Option<()> {
    if let Some(name) = tag.as_text() {
        if let Some(tag) = name.strip_prefix('#') {
            out.push(0);
            write_string(tag, out);
        } else {
            out.push(2);
            write_var_int(entry_id(registry, &name)?, out);
        }
        return Some(());
    }
    let names = tag.as_list()?;
    write_var_int(i32::try_from(names.len()).ok()?.checked_add(1)?, out);
    for name in names {
        write_var_int(entry_id(registry, &name.as_text()?)?, out);
    }
    Some(())
}

fn write_fields(
    fields: &[Field],
    mut left: Compound,
    out: &mut Vec<u8>,
    depth: usize,
) -> Option<()> {
    for Field(name, form, presence) in fields {
        match (left.remove(name), presence) {
            (Some(tag), Optional) => {
                out.push(1);
                write(form, &tag, out, depth)?;
            }
            (Some(tag), _) => write(form, &tag, out, depth)?,
            (None, Optional) => out.push(0),
            (None, Omitted(default) | Written(default)) => out.extend_from_slice(default),
            (None, Always) => return None,
        }
    }
    left.is_empty().then_some(())
}

fn write_stack(entry: &Compound, out: &mut Vec<u8>, depth: usize) -> Option<()> {
    write_var_int(item_id_of_name(&entry.get("id")?.as_text()?)?, out);
    write_var_int(entry.get("count").map_or(Some(1), Tag::as_i32)?, out);
    let empty = Compound::new();
    let patch = match entry.get("components") {
        None => &empty,
        Some(stored) => stored.as_compound()?,
    };
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for (name, tag) in patch.iter() {
        let name = name.to_text()?;
        match name.strip_prefix(REMOVED) {
            Some(name) => removed.push(component_type_id(name)?),
            None => added.push((component_type_id(&name)?, tag)),
        }
    }
    write_var_int(i32::try_from(added.len()).ok()?, out);
    write_var_int(i32::try_from(removed.len()).ok()?, out);
    for (ty, tag) in added {
        write_var_int(ty, out);
        write(form_of(ty)?, tag, out, depth)?;
    }
    for ty in removed {
        write_var_int(ty, out);
    }
    let known = ["id", "count", "components"];
    let used = known.iter().filter(|name| entry.get(name).is_some());
    (used.count() == entry.len()).then_some(())
}

fn write_slots(slots: &[Tag], out: &mut Vec<u8>, depth: usize) -> Option<()> {
    let mut cells: Vec<Option<&Compound>> = Vec::new();
    for slot in slots {
        let slot = slot.as_compound()?;
        let index = usize::try_from(slot.get("slot")?.as_i32()?).ok()?;
        if index > 255 {
            return None;
        }
        if index >= cells.len() {
            cells.resize(index + 1, None);
        }
        cells[index] = Some(slot.get("item")?.as_compound()?);
    }
    write_var_int(i32::try_from(cells.len()).ok()?, out);
    for cell in cells {
        match cell {
            None => out.push(0),
            Some(entry) => {
                out.push(1);
                write_stack(entry, out, depth)?;
            }
        }
    }
    Some(())
}

pub fn component_to_nbt(ty: i32, value: &[u8]) -> Option<Tag> {
    let mut cursor = value;
    let tag = read(form_of(ty)?, &mut cursor, MAX_FORM_DEPTH)?;
    let storable = encode_network_nbt(&tag, FILE_DEPTH, &mut Vec::new()).is_ok();
    (cursor.is_empty() && storable).then_some(tag)
}

pub fn component_from_nbt(ty: i32, tag: &Tag) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    write(form_of(ty)?, tag, &mut out, MAX_FORM_DEPTH)?;
    Some(out)
}

pub fn components_to_nbt(components: &ItemComponents) -> (Compound, ItemComponents) {
    let mut stored = Compound::new();
    let mut inexact = ItemComponents::EMPTY;
    for (ty, value) in components.added() {
        let tag = component_to_nbt(ty, value);
        let back = tag.as_ref().and_then(|tag| component_from_nbt(ty, tag));
        if back.as_deref() != Some(value)
            && let Ok(kept) = inexact.with(ty, value.to_vec())
        {
            inexact = kept;
        }
        if let Some((name, tag)) = component_name(ty).zip(tag) {
            stored.set(name, tag);
        }
    }
    for name in components
        .removed()
        .iter()
        .filter_map(|ty| component_name(*ty))
    {
        stored.set(&format!("{REMOVED}{name}"), Tag::Compound(Compound::new()));
    }
    (stored, inexact)
}

pub fn components_from_nbt(stored: &Compound) -> (ItemComponents, Compound) {
    let mut components = ItemComponents::EMPTY;
    let mut unread = Vec::new();
    for (key, tag) in stored.iter() {
        let read = key.to_text().and_then(|name| {
            let edited = match name.strip_prefix(REMOVED) {
                Some(name) => components.excluding(component_type_id(name)?),
                None => {
                    let ty = component_type_id(&name)?;
                    components.with(ty, component_from_nbt(ty, tag)?)
                }
            };
            edited.ok()
        });
        match read {
            Some(read) => components = read,
            None => unread.push((key.clone(), tag.clone())),
        }
    }
    (components, unread.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component_shape::component_name;
    use crate::nbtfile::NbtText;
    use std::collections::BTreeSet;

    const REFERENCE: &str = include_str!("../tests/data/component-nbt-26.3.txt");
    const CORPUS: &str = include_str!("../tests/data/components-26.3.txt");

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn sorted(tag: Tag) -> Tag {
        match tag {
            Tag::Compound(compound) => {
                let mut entries: Vec<(NbtText, Tag)> = compound
                    .iter()
                    .map(|(name, tag)| (name.clone(), sorted(tag.clone())))
                    .collect();
                entries.sort_by_key(|(name, _)| name.to_text());
                Tag::Compound(entries.into_iter().collect())
            }
            Tag::List(_) => {
                let items = tag.as_list().unwrap().iter().cloned().map(sorted).collect();
                Tag::List(TagList::new(items).unwrap())
            }
            other => other,
        }
    }

    fn corpus() -> impl Iterator<Item = (i32, Vec<u8>)> {
        CORPUS.lines().filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let len: usize = fields[2].parse().unwrap();
            (fields[1] == "y").then(|| {
                let mut value = unhex(fields[3]);
                value.truncate(len);
                (fields[0].parse().unwrap(), value)
            })
        })
    }

    #[test]
    fn stored_forms_match_the_reference_server() {
        let mut covered = BTreeSet::new();
        for line in REFERENCE.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let ty: i32 = fields[0].parse().unwrap();
            let network = unhex(fields[1]);
            let bytes = unhex(fields[2]);
            let mut cursor = bytes.as_slice();
            let stored = decode_network_nbt(&mut cursor).unwrap();
            let ours = component_to_nbt(ty, &network).unwrap_or_else(|| panic!("{line}"));
            let expected = sorted(stored.clone());
            assert_eq!(sorted(ours), expected, "{line}");
            let back = component_from_nbt(ty, &stored).unwrap_or_else(|| panic!("{line}"));
            let again = component_to_nbt(ty, &back).unwrap();
            assert_eq!(sorted(again), expected, "{line}");
            assert!(ItemComponents::EMPTY.with(ty, back).is_ok(), "{line}");
            covered.insert(component_name(ty).unwrap());
        }
        let known: BTreeSet<&str> = FORMS
            .iter()
            .map(|(name, _)| component_name(component_type_id(&full(name)).unwrap()).unwrap())
            .collect();
        assert_eq!(covered, known);
    }

    fn full(name: &str) -> String {
        format!("minecraft:{name}")
    }

    #[test]
    fn every_known_value_comes_back_to_the_byte() {
        for (ty, value) in corpus() {
            let before = ItemComponents::EMPTY.with(ty, value).unwrap();
            let (stored, inexact) = components_to_nbt(&before);
            let (mut back, unread) = components_from_nbt(&stored);
            for (ty, value) in inexact.added() {
                back = back.with(ty, value.to_vec()).unwrap();
            }
            assert_eq!(back, before);
            assert!(unread.is_empty());
        }
    }

    #[test]
    fn what_has_no_form_is_handed_back() {
        let mut stored = Compound::new();
        stored.set("minecraft:damage", Tag::Int(7));
        stored.set("!minecraft:lore", Tag::Compound(Compound::new()));
        let mut odd = Compound::new();
        odd.set("minecraft:damage", Tag::text("sept"));
        odd.set("minecraft:max_damage", Tag::Int(0));
        odd.set("minecraft:profile", Tag::text("Verdi"));
        odd.set("minecraft:inconnu", Tag::Byte(1));
        odd.set("!autre:inconnu", Tag::Compound(Compound::new()));
        let mut food = Compound::new();
        food.set("nutrition", Tag::Int(4));
        food.set("saturation", Tag::Float(1.0));
        food.set("champ futur", Tag::Int(1));
        odd.set("minecraft:food", Tag::Compound(food));
        let (components, unread) = components_from_nbt(&stored);
        assert!(unread.is_empty());
        assert_eq!(components.damage(), 7);
        assert_eq!(components.removed().len(), 1);
        let (components, unread) = components_from_nbt(&odd);
        assert!(components.is_empty());
        assert_eq!(unread, odd);
    }

    #[test]
    fn deep_nesting_is_left_to_the_exact_copy() {
        let bundle = component_type_id("minecraft:bundle_contents").unwrap();
        let nested = |levels: usize| {
            let mut value = vec![0];
            for _ in 0..levels {
                let mut outer = vec![1, 1, 1, 1, 0];
                write_var_int(bundle, &mut outer);
                outer.append(&mut value);
                value = outer;
            }
            ItemComponents::EMPTY.with(bundle, value).unwrap()
        };
        let (stored, inexact) = components_to_nbt(&nested(10));
        assert_eq!(components_from_nbt(&stored).0, nested(10));
        assert!(inexact.is_empty());
        let (stored, inexact) = components_to_nbt(&nested(100));
        assert!(stored.is_empty());
        assert_eq!(inexact, nested(100));
    }
}
