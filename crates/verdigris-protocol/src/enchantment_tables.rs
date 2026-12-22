use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::blocks::item_id_of_name;
use crate::item_tables::{ITEM_REGISTRY, tag_ids};
use crate::network::network_data;

pub const ENCHANTMENT_REGISTRY: &str = "minecraft:enchantment";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
struct Cost(i32, i32);

impl Cost {
    fn at(self, level: i32) -> i32 {
        self.0 + self.1 * (level - 1)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnchantment {
    weight: i32,
    max_level: i32,
    min_cost: Cost,
    max_cost: Cost,
    supported_items: Names,
    primary_items: Option<Names>,
    exclusive_set: Option<Names>,
}

#[derive(Deserialize)]
struct RawData {
    game_version: String,
    server_jar_sha1: String,
    enchantments: BTreeMap<String, RawEnchantment>,
    enchantable: BTreeMap<String, i32>,
    defaults: BTreeMap<String, Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enchantment {
    pub weight: i32,
    pub max_level: i32,
    min_cost: Cost,
    max_cost: Cost,
    supported: Vec<i32>,
    primary: Vec<i32>,
    exclusive: Vec<i32>,
}

struct Tables {
    game_version: String,
    server_jar_sha1: String,
    enchantments: Vec<Enchantment>,
    enchantable: BTreeMap<i32, i32>,
    defaults: BTreeMap<i32, Map<String, Value>>,
}

pub fn enchantment_id(name: &str) -> Option<i32> {
    network_data()
        .registry(ENCHANTMENT_REGISTRY)?
        .entry_id(name)
}

fn resolve(registry: &str, names: &Names, id_of: fn(&str) -> Option<i32>) -> Vec<i32> {
    let names = match names {
        Names::One(name) => std::slice::from_ref(name),
        Names::Many(names) => names.as_slice(),
    };
    names
        .iter()
        .flat_map(|name| {
            match name.strip_prefix('#') {
                Some(tag) => tag_ids(registry, tag).map(<[i32]>::to_vec),
                None => id_of(name).map(|id| vec![id]),
            }
            .unwrap_or_else(|| panic!("loot_items.json: {name} absent de {registry}"))
        })
        .collect()
}

fn item(name: &str) -> i32 {
    item_id_of_name(name).unwrap_or_else(|| panic!("loot_items.json: objet inconnu {name}"))
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let raw: RawData = serde_json::from_str(include_str!("../data/26.3/loot_items.json"))
        .expect("embedded 26.3/loot_items.json is valid");
    let mut enchantments: Vec<(i32, Enchantment)> = raw
        .enchantments
        .iter()
        .map(|(name, raw)| {
            let id = enchantment_id(name)
                .unwrap_or_else(|| panic!("loot_items.json: enchantement inconnu {name}"));
            let supported = resolve(ITEM_REGISTRY, &raw.supported_items, item_id_of_name);
            let enchantment = Enchantment {
                weight: raw.weight,
                max_level: raw.max_level,
                min_cost: raw.min_cost,
                max_cost: raw.max_cost,
                primary: raw.primary_items.as_ref().map_or_else(
                    || supported.clone(),
                    |names| resolve(ITEM_REGISTRY, names, item_id_of_name),
                ),
                supported,
                exclusive: raw.exclusive_set.as_ref().map_or_else(Vec::new, |names| {
                    resolve(ENCHANTMENT_REGISTRY, names, enchantment_id)
                }),
            };
            (id, enchantment)
        })
        .collect();
    enchantments.sort_by_key(|(id, _)| *id);
    assert!(
        enchantments
            .iter()
            .map(|(id, _)| *id)
            .eq(0..enchantments.len() as i32),
        "loot_items.json: registre des enchantements incomplet"
    );
    Tables {
        game_version: raw.game_version,
        server_jar_sha1: raw.server_jar_sha1,
        enchantments: enchantments.into_iter().map(|(_, entry)| entry).collect(),
        enchantable: raw
            .enchantable
            .iter()
            .map(|(name, value)| (item(name), *value))
            .collect(),
        defaults: raw
            .defaults
            .into_iter()
            .map(|(name, value)| (item(&name), value))
            .collect(),
    }
});

pub fn enchantment_tables_game_version() -> &'static str {
    &TABLES.game_version
}

pub fn enchantment_tables_sha1() -> &'static str {
    &TABLES.server_jar_sha1
}

pub fn enchantment(id: i32) -> Option<&'static Enchantment> {
    TABLES.enchantments.get(usize::try_from(id).ok()?)
}

pub fn enchantability(item: i32) -> Option<i32> {
    TABLES.enchantable.get(&item).copied()
}

pub fn default_component(item: i32, component: &str) -> Option<&'static Value> {
    TABLES.defaults.get(&item)?.get(component)
}

pub fn are_compatible(a: i32, b: i32) -> bool {
    let excludes = |a: i32, b: i32| enchantment(a).is_some_and(|it| it.exclusive.contains(&b));
    a != b && !excludes(a, b) && !excludes(b, a)
}

impl Enchantment {
    pub fn supports(&self, item: i32) -> bool {
        self.supported.contains(&item)
    }

    pub fn is_primary(&self, item: i32) -> bool {
        self.primary.contains(&item)
    }

    pub fn level_for(&self, power: i32) -> Option<i32> {
        (1..=self.max_level)
            .rev()
            .find(|&level| (self.min_cost.at(level)..=self.max_cost.at(level)).contains(&power))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GAME_VERSION;
    use crate::loot_tables::loot_data;

    fn named(name: &str) -> i32 {
        enchantment_id(&format!("minecraft:{name}")).unwrap()
    }

    #[test]
    fn the_tables_come_from_the_same_jar_as_the_loot() {
        assert_eq!(enchantment_tables_game_version(), GAME_VERSION);
        assert_eq!(enchantment_tables_sha1(), loot_data().server_jar_sha1);
        assert_eq!(TABLES.enchantments.len(), 43);
        assert_eq!(TABLES.enchantable.len(), 77);
    }

    #[test]
    fn items_and_enchantments_that_fit_each_other() {
        let sword = item("minecraft:diamond_sword");
        let axe = item("minecraft:diamond_axe");
        let sharpness = enchantment(named("sharpness")).unwrap();
        assert!(sharpness.is_primary(sword) && sharpness.supports(sword));
        assert!(!sharpness.is_primary(axe) && sharpness.supports(axe));
        assert!(!sharpness.supports(item("minecraft:bow")));
        assert_eq!(enchantability(sword), Some(10));
        assert_eq!(enchantability(item("minecraft:stone")), None);
        assert_eq!(enchantment(43), None);
        assert_eq!(enchantment(-1), None);
    }

    #[test]
    fn exclusive_enchantments_refuse_each_other() {
        assert!(!are_compatible(named("sharpness"), named("smite")));
        assert!(!are_compatible(named("riptide"), named("loyalty")));
        assert!(!are_compatible(named("loyalty"), named("riptide")));
        assert!(!are_compatible(named("mending"), named("mending")));
        assert!(are_compatible(named("sharpness"), named("unbreaking")));
    }

    #[test]
    fn the_highest_level_that_costs_the_power() {
        let sharpness = enchantment(named("sharpness")).unwrap();
        assert_eq!(sharpness.level_for(0), None);
        assert_eq!(sharpness.level_for(1), Some(1));
        assert_eq!(sharpness.level_for(12), Some(2));
        assert_eq!(sharpness.level_for(45), Some(5));
        assert_eq!(sharpness.level_for(66), None);
    }
}
