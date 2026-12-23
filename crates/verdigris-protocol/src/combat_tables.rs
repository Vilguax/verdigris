use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;

use crate::blocks::{blocks_data, item_id_of_name};
use crate::component_nbt::component_to_nbt;
use crate::component_shape::component_type_id;
use crate::components::ItemComponents;
use crate::damage::{damage_type_id, has_damage_tag};
use crate::item_tables::{ITEM_REGISTRY, tag_ids};
use crate::nbtfile::{Compound, Tag, TagList};
use crate::static_registries::{ATTRIBUTE_REGISTRY, static_registry_id};

const SWORDS: &str = "minecraft:swords";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    AddValue,
    AddMultipliedBase,
    AddMultipliedTotal,
}

impl Operation {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "add_value" => Some(Operation::AddValue),
            "add_multiplied_base" => Some(Operation::AddMultipliedBase),
            "add_multiplied_total" => Some(Operation::AddMultipliedTotal),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Operation::AddValue => "add_value",
            Operation::AddMultipliedBase => "add_multiplied_base",
            Operation::AddMultipliedTotal => "add_multiplied_total",
        }
    }

    pub fn id(self) -> i32 {
        match self {
            Operation::AddValue => 0,
            Operation::AddMultipliedBase => 1,
            Operation::AddMultipliedTotal => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WornSlot {
    MainHand,
    OffHand,
    Feet,
    Legs,
    Chest,
    Head,
}

impl WornSlot {
    pub const ARMOR: [WornSlot; 4] = [
        WornSlot::Feet,
        WornSlot::Legs,
        WornSlot::Chest,
        WornSlot::Head,
    ];

    pub fn is_hand(self) -> bool {
        matches!(self, WornSlot::MainHand | WornSlot::OffHand)
    }

    pub fn wire_id(self) -> i8 {
        match self {
            WornSlot::MainHand => 0,
            WornSlot::OffHand => 1,
            WornSlot::Feet => 2,
            WornSlot::Legs => 3,
            WornSlot::Chest => 4,
            WornSlot::Head => 5,
        }
    }

    pub fn break_event(self) -> i8 {
        match self {
            WornSlot::MainHand => 47,
            WornSlot::OffHand => 48,
            WornSlot::Head => 49,
            WornSlot::Chest => 50,
            WornSlot::Legs => 51,
            WornSlot::Feet => 52,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            WornSlot::MainHand => "mainhand",
            WornSlot::OffHand => "offhand",
            WornSlot::Feet => "feet",
            WornSlot::Legs => "legs",
            WornSlot::Chest => "chest",
            WornSlot::Head => "head",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemModifier {
    pub attribute: i32,
    pub id: String,
    pub amount: f64,
    pub operation: Operation,
    slot: String,
}

impl ItemModifier {
    pub fn applies_in(&self, worn: WornSlot) -> bool {
        match self.slot.as_str() {
            "any" => true,
            "hand" => worn.is_hand(),
            "armor" => !worn.is_hand(),
            slot => slot == worn.name(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weapon {
    pub wear: i32,
    pub disables_shield: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttackRange {
    pub min: f32,
    pub max: f32,
    pub creative_min: f32,
    pub creative_max: f32,
    pub margin: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Piercing {
    pub knocks_back: bool,
    pub sound: Option<String>,
    pub hit_sound: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChargeCondition {
    pub max_ticks: i32,
    pub min_speed: f32,
    pub min_relative_speed: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Kinetic {
    pub contact_cooldown: i32,
    pub delay: i32,
    pub knockback: Option<ChargeCondition>,
    pub damage: Option<ChargeCondition>,
    pub multiplier: f32,
    pub sound: Option<String>,
    pub hit_sound: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reduction {
    pub angle: f32,
    pub base: f32,
    pub factor: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Blocking {
    pub delay: f32,
    pub cooldown_scale: f32,
    pub reductions: Vec<Reduction>,
    pub wear_threshold: f32,
    pub wear_base: f32,
    pub wear_factor: f32,
    bypassed_by: Option<String>,
    pub block_sound: Option<String>,
    pub disabled_sound: Option<String>,
}

impl Blocking {
    pub fn delay_ticks(&self) -> i32 {
        (self.delay * 20.0).round() as i32
    }

    pub fn is_bypassed_by(&self, damage_type: i32) -> bool {
        self.bypassed_by
            .as_deref()
            .is_some_and(|tag| has_damage_tag(damage_type, tag))
    }

    pub fn wear(&self, blocked: f32) -> i32 {
        if blocked < self.wear_threshold {
            0
        } else {
            (self.wear_base + self.wear_factor * blocked).floor() as i32
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Equippable {
    pub sound: String,
    pub wears_on_hurt: bool,
    pub swappable: bool,
    slot: String,
}

impl Equippable {
    pub fn fits(&self, worn: WornSlot) -> bool {
        self.slot == worn.name()
    }

    pub fn armor_slot(&self) -> Option<WornSlot> {
        WornSlot::ARMOR.into_iter().find(|&worn| self.fits(worn))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwingStyle {
    pub kind: i32,
    pub duration: i32,
}

impl Default for SwingStyle {
    fn default() -> Self {
        SwingStyle {
            kind: 1,
            duration: 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rarity {
    #[default]
    Common,
    Uncommon,
    Rare,
    Epic,
}

impl Rarity {
    fn from_name(name: &str) -> Self {
        match name {
            "uncommon" => Rarity::Uncommon,
            "rare" => Rarity::Rare,
            "epic" => Rarity::Epic,
            _ => Rarity::Common,
        }
    }

    pub fn enchanted(self) -> Self {
        match self {
            Rarity::Common | Rarity::Uncommon => Rarity::Rare,
            Rarity::Rare | Rarity::Epic => Rarity::Epic,
        }
    }

    pub fn color(self) -> &'static str {
        match self {
            Rarity::Common => "white",
            Rarity::Uncommon => "yellow",
            Rarity::Rare => "aqua",
            Rarity::Epic => "light_purple",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
enum Resistance {
    #[default]
    None,
    Tag(String),
    Types(Vec<i32>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatTraits {
    pub modifiers: Vec<ItemModifier>,
    pub weapon: Option<Weapon>,
    pub range: Option<AttackRange>,
    pub piercing: Option<Piercing>,
    pub kinetic: Option<Kinetic>,
    pub min_charge: f32,
    pub damage_type: Option<i32>,
    pub swing: SwingStyle,
    pub blocking: Option<Blocking>,
    pub equippable: Option<Equippable>,
    pub rarity: Rarity,
    resistance: Resistance,
}

impl CombatTraits {
    pub fn resists(&self, damage_type: i32) -> bool {
        match &self.resistance {
            Resistance::None => false,
            Resistance::Tag(tag) => has_damage_tag(damage_type, tag),
            Resistance::Types(types) => types.contains(&damage_type),
        }
    }

    fn apply(&mut self, name: &str, value: Option<&Tag>) {
        let fields = Fields(value.and_then(Tag::as_compound));
        match name {
            "attribute_modifiers" => {
                self.modifiers = value
                    .and_then(Tag::as_list)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(modifier)
                    .collect();
            }
            "weapon" => {
                self.weapon = value.map(|_| Weapon {
                    wear: fields.int("item_damage_per_attack", 1),
                    disables_shield: fields.float("disable_blocking_for_seconds", 0.0),
                });
            }
            "attack_range" => {
                self.range = value.map(|_| AttackRange {
                    min: fields.float("min_reach", 0.0),
                    max: fields.float("max_reach", 3.0),
                    creative_min: fields.float("min_creative_reach", 0.0),
                    creative_max: fields.float("max_creative_reach", 5.0),
                    margin: fields.float("hitbox_margin", 0.3),
                });
            }
            "piercing_weapon" => {
                self.piercing = value.map(|_| Piercing {
                    knocks_back: fields.flag("deals_knockback", true),
                    sound: fields.text("sound"),
                    hit_sound: fields.text("hit_sound"),
                });
            }
            "kinetic_weapon" => {
                self.kinetic = value.map(|_| Kinetic {
                    contact_cooldown: fields.int("contact_cooldown_ticks", 10),
                    delay: fields.int("delay_ticks", 0),
                    knockback: fields.condition("knockback_conditions"),
                    damage: fields.condition("damage_conditions"),
                    multiplier: fields.float("damage_multiplier", 1.0),
                    sound: fields.text("sound"),
                    hit_sound: fields.text("hit_sound"),
                });
            }
            "minimum_attack_charge" => {
                self.min_charge = value.and_then(Tag::as_f64).unwrap_or(0.0) as f32;
            }
            "damage_type" => {
                self.damage_type = value
                    .and_then(Tag::as_text)
                    .and_then(|name| damage_type_id(&name));
            }
            "attack_animation" => {
                let usual = SwingStyle::default();
                self.swing = SwingStyle {
                    kind: match fields.text("type").as_deref() {
                        Some("none") => 0,
                        Some("stab") => 2,
                        _ => usual.kind,
                    },
                    duration: fields.int("duration", usual.duration),
                };
            }
            "blocks_attacks" => self.blocking = value.map(|_| blocking(&fields)),
            "equippable" => {
                self.equippable = fields.text("slot").map(|slot| Equippable {
                    sound: fields
                        .text("equip_sound")
                        .unwrap_or_else(|| "minecraft:item.armor.equip_generic".to_owned()),
                    wears_on_hurt: fields.flag("damage_on_hurt", true),
                    swappable: fields.flag("swappable", true),
                    slot,
                });
            }
            "rarity" => {
                self.rarity = value
                    .and_then(Tag::as_text)
                    .map_or(Rarity::Common, |name| Rarity::from_name(&name));
            }
            "damage_resistant" => self.resistance = resistance(fields.get("types")),
            _ => {}
        }
    }
}

struct Fields<'a>(Option<&'a Compound>);

impl Fields<'_> {
    fn get(&self, name: &str) -> Option<&Tag> {
        self.0?.get(name)
    }

    fn float(&self, name: &str, default: f32) -> f32 {
        self.get(name)
            .and_then(Tag::as_f64)
            .map_or(default, |value| value as f32)
    }

    fn int(&self, name: &str, default: i32) -> i32 {
        self.get(name).and_then(Tag::as_i32).unwrap_or(default)
    }

    fn flag(&self, name: &str, default: bool) -> bool {
        self.get(name)
            .and_then(Tag::as_i32)
            .map_or(default, |value| value != 0)
    }

    fn text(&self, name: &str) -> Option<String> {
        self.get(name).and_then(Tag::as_text)
    }

    fn condition(&self, name: &str) -> Option<ChargeCondition> {
        let fields = Fields(Some(self.get(name)?.as_compound()?));
        Some(ChargeCondition {
            max_ticks: fields.int("max_duration_ticks", 0),
            min_speed: fields.float("min_speed", 0.0),
            min_relative_speed: fields.float("min_relative_speed", 0.0),
        })
    }
}

fn modifier(tag: &Tag) -> Option<ItemModifier> {
    let fields = Fields(Some(tag.as_compound()?));
    Some(ItemModifier {
        attribute: static_registry_id(ATTRIBUTE_REGISTRY, &fields.text("type")?)?,
        id: fields.text("id")?,
        amount: fields.get("amount")?.as_f64()?,
        operation: Operation::from_name(&fields.text("operation")?)?,
        slot: fields.text("slot").unwrap_or_else(|| "any".to_owned()),
    })
}

fn blocking(fields: &Fields<'_>) -> Blocking {
    let wear = Fields(fields.get("item_damage").and_then(Tag::as_compound));
    let reductions = match fields.get("damage_reductions").and_then(Tag::as_list) {
        None => vec![Reduction {
            angle: 90.0,
            base: 0.0,
            factor: 1.0,
        }],
        Some(list) => list
            .iter()
            .map(|entry| {
                let fields = Fields(entry.as_compound());
                Reduction {
                    angle: fields.float("horizontal_blocking_angle", 90.0),
                    base: fields.float("base", 0.0),
                    factor: fields.float("factor", 0.0),
                }
            })
            .collect(),
    };
    Blocking {
        delay: fields.float("block_delay_seconds", 0.0),
        cooldown_scale: fields.float("disable_cooldown_scale", 1.0),
        reductions,
        wear_threshold: wear.float("threshold", 1.0),
        wear_base: wear.float("base", 0.0),
        wear_factor: wear.float("factor", 1.0),
        bypassed_by: fields
            .text("bypassed_by")
            .map(|tag| tag.trim_start_matches('#').to_owned()),
        block_sound: fields.text("block_sound"),
        disabled_sound: fields.text("disabled_sound"),
    }
}

fn resistance(types: Option<&Tag>) -> Resistance {
    let named = |tag: &Tag| tag.as_text().and_then(|name| damage_type_id(&name));
    match types {
        None => Resistance::None,
        Some(Tag::List(_)) => Resistance::Types(
            types
                .and_then(Tag::as_list)
                .unwrap_or_default()
                .iter()
                .filter_map(named)
                .collect(),
        ),
        Some(tag) => match tag.as_text() {
            Some(name) if name.starts_with('#') => {
                Resistance::Tag(name.trim_start_matches('#').to_owned())
            }
            _ => Resistance::Types(named(tag).into_iter().collect()),
        },
    }
}

fn tag_of(value: &Value) -> Tag {
    match value {
        Value::Null => Tag::Byte(0),
        Value::Bool(flag) => Tag::Byte(i8::from(*flag)),
        Value::Number(number) => match number.as_i64().and_then(|n| i32::try_from(n).ok()) {
            Some(whole) => Tag::Int(whole),
            None => Tag::Double(number.as_f64().unwrap_or(0.0)),
        },
        Value::String(text) => Tag::text(text),
        Value::Array(items) => {
            let items = items.iter().map(tag_of).collect();
            Tag::List(TagList::new(items).expect("combat.json: liste heterogene"))
        }
        Value::Object(fields) => {
            let mut compound = Compound::new();
            for (name, value) in fields {
                compound.set(name, tag_of(value));
            }
            Tag::Compound(compound)
        }
    }
}

#[derive(Deserialize)]
struct RawData {
    items: BTreeMap<String, BTreeMap<String, Value>>,
}

static DEFAULTS: LazyLock<Vec<CombatTraits>> = LazyLock::new(|| {
    let raw: RawData = serde_json::from_str(include_str!("../data/26.3/combat.json"))
        .expect("embedded 26.3/combat.json is valid");
    let mut items = vec![CombatTraits::default(); blocks_data().item_ids.len()];
    for (name, components) in &raw.items {
        let id = item_id_of_name(name)
            .and_then(|id| usize::try_from(id).ok())
            .filter(|&id| id < items.len())
            .unwrap_or_else(|| panic!("combat.json: objet inconnu {name}"));
        for (component, value) in components {
            items[id].apply(component, Some(&tag_of(value)));
        }
    }
    items
});

const PATCHABLE: [&str; 12] = [
    "attribute_modifiers",
    "weapon",
    "attack_range",
    "piercing_weapon",
    "kinetic_weapon",
    "minimum_attack_charge",
    "damage_type",
    "attack_animation",
    "blocks_attacks",
    "equippable",
    "damage_resistant",
    "rarity",
];

static PATCHABLE_IDS: LazyLock<Vec<(i32, &'static str)>> = LazyLock::new(|| {
    PATCHABLE
        .into_iter()
        .map(|name| {
            let id = component_type_id(&format!("minecraft:{name}"))
                .unwrap_or_else(|| panic!("type de composant {name} absent"));
            (id, name)
        })
        .collect()
});

pub fn combat_traits(item: i32, components: &ItemComponents) -> CombatTraits {
    let mut traits = usize::try_from(item)
        .ok()
        .and_then(|id| DEFAULTS.get(id))
        .cloned()
        .unwrap_or_default();
    if components.is_empty() {
        return traits;
    }
    for &(ty, name) in PATCHABLE_IDS.iter() {
        if components.is_removed(ty) {
            traits.apply(name, None);
        } else if let Some(value) = components.get(ty)
            && let Some(tag) = component_to_nbt(ty, value)
        {
            traits.apply(name, Some(&tag));
        }
    }
    traits
}

fn has_item_tag(item: i32, tag: &str) -> bool {
    tag_ids(ITEM_REGISTRY, tag).is_some_and(|ids| ids.contains(&item))
}

pub fn is_sword(item: i32) -> bool {
    has_item_tag(item, SWORDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::{LAVA, TAG_IS_FIRE, damage_types};

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn traits(name: &str) -> CombatTraits {
        combat_traits(id(name), &ItemComponents::EMPTY)
    }

    fn patched(name: &str, component: &str, value: Vec<u8>) -> CombatTraits {
        let ty = component_type_id(&format!("minecraft:{component}")).unwrap();
        let components = ItemComponents::EMPTY.with(ty, value).unwrap();
        combat_traits(id(name), &components)
    }

    #[test]
    fn traits_par_defaut() {
        let sword = traits("diamond_sword");
        assert_eq!(sword.modifiers.len(), 2);
        assert!(sword.modifiers.iter().all(|modifier| {
            modifier.applies_in(WornSlot::MainHand) && !modifier.applies_in(WornSlot::OffHand)
        }));
        assert_eq!(sword.modifiers[1].amount, -2.4000000953674316);
        let plain = Weapon {
            wear: 1,
            disables_shield: 0.0,
        };
        assert_eq!(sword.weapon, Some(plain));
        assert_eq!(
            traits("iron_axe").weapon,
            Some(Weapon {
                wear: 2,
                disables_shield: 5.0
            })
        );
        assert_eq!(traits("stick"), CombatTraits::default());
        assert_eq!(sword.rarity.enchanted().color(), "aqua");
        assert_eq!(traits("mace").rarity.color(), "light_purple");
        assert_eq!(combat_traits(-1, &ItemComponents::EMPTY), traits("stick"));
        assert!(is_sword(id("wooden_sword")) && !is_sword(id("wooden_axe")));
    }

    #[test]
    fn bouclier_et_armure() {
        let shield = traits("shield").blocking.unwrap();
        assert_eq!(shield.delay_ticks(), 5);
        assert_eq!((shield.wear(2.9), shield.wear(7.0)), (0, 8));
        assert!(shield.is_bypassed_by(LAVA));
        assert_eq!(
            shield.reductions,
            [Reduction {
                angle: 90.0,
                base: 0.0,
                factor: 1.0
            }]
        );
        let boots = traits("netherite_boots");
        assert!(boots.resists(LAVA));
        for kind in damage_types() {
            assert_eq!(boots.resists(kind.id), has_damage_tag(kind.id, TAG_IS_FIRE));
            assert!(!traits("iron_boots").resists(kind.id));
        }
        let worn = boots.equippable.unwrap();
        assert_eq!(worn.armor_slot(), Some(WornSlot::Feet));
        assert!(worn.wears_on_hurt);
        assert!(!traits("elytra").equippable.unwrap().wears_on_hurt);
        assert_eq!(traits("shield").equippable.unwrap().armor_slot(), None);
    }

    #[test]
    fn lance_de_fer() {
        let spear = traits("iron_spear");
        assert_eq!(
            spear.swing,
            SwingStyle {
                kind: 2,
                duration: 19
            }
        );
        assert_eq!(spear.min_charge, 1.0);
        assert_eq!(spear.damage_type, damage_type_id("minecraft:spear"));
        let range = spear.range.unwrap();
        assert_eq!((range.min, range.max, range.margin), (2.0, 4.5, 0.125));
        let kinetic = spear.kinetic.unwrap();
        assert_eq!((kinetic.delay, kinetic.contact_cooldown), (12, 10));
        assert_eq!(kinetic.multiplier, 0.95);
        assert_eq!(kinetic.damage.unwrap().min_relative_speed, 4.6);
        assert_eq!(
            spear.piercing.unwrap().sound.as_deref(),
            Some("minecraft:item.spear.attack")
        );
    }

    #[test]
    fn composants_de_la_pile() {
        let ty = component_type_id("minecraft:weapon").unwrap();
        let bare = ItemComponents::EMPTY.excluding(ty).unwrap();
        assert_eq!(combat_traits(id("iron_axe"), &bare).weapon, None);
        let mut value = vec![3];
        value.extend(1.5f32.to_be_bytes());
        assert_eq!(
            patched("stick", "weapon", value).weapon,
            Some(Weapon {
                wear: 3,
                disables_shield: 1.5
            })
        );
        assert_eq!(
            patched("iron_axe", "weapon", vec![1, 0, 0, 0, 0])
                .modifiers
                .len(),
            2
        );
        assert!(
            patched("iron_axe", "attribute_modifiers", vec![0])
                .modifiers
                .is_empty()
        );
        let charge = 0.5f32.to_be_bytes().to_vec();
        assert_eq!(
            patched("stick", "minimum_attack_charge", charge).min_charge,
            0.5
        );
    }
}
