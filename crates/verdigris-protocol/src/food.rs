use crate::blocks::item_id_of_name;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const DEFAULT_CONSUME_SECONDS: f32 = 1.6;
pub const DEFAULT_EAT_SOUND: &str = "minecraft:entity.generic.eat";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UseAnimation {
    #[default]
    Eat,
    Drink,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EffectInstance {
    pub id: String,
    #[serde(default)]
    pub amplifier: i32,
    pub duration: i32,
    #[serde(default)]
    pub show_icon: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type")]
pub enum ConsumeEffect {
    #[serde(rename = "minecraft:apply_effects")]
    ApplyEffects {
        effects: Vec<EffectInstance>,
        #[serde(default = "full_probability")]
        probability: f32,
    },
    #[serde(rename = "minecraft:remove_effects")]
    RemoveEffects { effects: String },
    #[serde(rename = "minecraft:teleport_randomly")]
    TeleportRandomly {},
}

fn full_probability() -> f32 {
    1.0
}

fn default_consume_seconds() -> f32 {
    DEFAULT_CONSUME_SECONDS
}

fn default_sound() -> String {
    DEFAULT_EAT_SOUND.to_owned()
}

fn default_particles() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Consumable {
    #[serde(default = "default_consume_seconds")]
    pub consume_seconds: f32,
    #[serde(default)]
    pub animation: UseAnimation,
    #[serde(default = "default_sound")]
    pub sound: String,
    #[serde(default = "default_particles")]
    pub has_consume_particles: bool,
    #[serde(default)]
    pub on_consume_effects: Vec<ConsumeEffect>,
}

impl Consumable {
    pub fn duration_ticks(&self) -> i32 {
        (self.consume_seconds * 20.0) as i32
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Food {
    pub item: i32,
    pub nutrition: i32,
    pub saturation: f32,
    pub can_always_eat: bool,
    pub consumable: Option<Consumable>,
    pub remainder: Option<i32>,
}

#[derive(Deserialize)]
struct RawFood {
    nutrition: i32,
    saturation: f32,
    #[serde(default)]
    can_always_eat: bool,
}

#[derive(Deserialize)]
struct RawRemainder {
    id: String,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(rename = "minecraft:food")]
    food: RawFood,
    #[serde(rename = "minecraft:consumable")]
    consumable: Option<Consumable>,
    #[serde(rename = "minecraft:use_remainder")]
    remainder: Option<RawRemainder>,
}

#[derive(Deserialize)]
struct RawData {
    food: HashMap<String, RawEntry>,
}

static FOODS: OnceLock<HashMap<i32, Food>> = OnceLock::new();

fn item_id(name: &str) -> i32 {
    item_id_of_name(name).unwrap_or_else(|| panic!("aliment {name}: objet inconnu"))
}

fn foods() -> &'static HashMap<i32, Food> {
    FOODS.get_or_init(|| {
        let raw: RawData = serde_json::from_str(include_str!("../data/26.3/gameplay.json"))
            .expect("embedded 26.3/gameplay.json is valid");
        raw.food
            .into_iter()
            .map(|(name, entry)| {
                let item = item_id(&name);
                let food = Food {
                    item,
                    nutrition: entry.food.nutrition,
                    saturation: entry.food.saturation,
                    can_always_eat: entry.food.can_always_eat,
                    consumable: entry.consumable,
                    remainder: entry.remainder.map(|remainder| item_id(&remainder.id)),
                };
                (item, food)
            })
            .collect()
    })
}

pub fn food_of_item(item: i32) -> Option<&'static Food> {
    foods().get(&item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::static_registries::{SOUND_EVENT_REGISTRY, static_registry_id};

    fn food(name: &str) -> &'static Food {
        food_of_item(item_id(name)).unwrap()
    }

    fn consumable(name: &str) -> &'static Consumable {
        food(name).consumable.as_ref().unwrap()
    }

    fn effect(id: &str, amplifier: i32, duration: i32) -> EffectInstance {
        EffectInstance {
            id: id.to_owned(),
            amplifier,
            duration,
            show_icon: true,
        }
    }

    #[test]
    fn quarante_aliments_mangeables() {
        assert_eq!(foods().len(), 44);
        let edible = foods().values().filter(|food| food.consumable.is_some());
        assert_eq!(edible.count(), 40);
        for name in [
            "minecraft:cod_bucket",
            "minecraft:salmon_bucket",
            "minecraft:pufferfish_bucket",
            "minecraft:tropical_fish_bucket",
        ] {
            assert_eq!(food(name).consumable, None);
        }
        assert_eq!(food_of_item(item_id("minecraft:stone")), None);
        assert_eq!(food_of_item(-1), None);
    }

    #[test]
    fn valeurs_par_defaut_du_pain() {
        let bread = food("minecraft:bread");
        assert_eq!(bread.item, 1067);
        assert_eq!((bread.nutrition, bread.saturation), (5, 6.0));
        assert!(!bread.can_always_eat);
        assert_eq!(bread.remainder, None);
        let consumable = consumable("minecraft:bread");
        assert_eq!(consumable.consume_seconds, 1.6);
        assert_eq!(consumable.duration_ticks(), 32);
        assert_eq!(consumable.animation, UseAnimation::Eat);
        assert_eq!(consumable.sound, DEFAULT_EAT_SOUND);
        assert!(consumable.has_consume_particles);
        assert!(consumable.on_consume_effects.is_empty());
    }

    #[test]
    fn saturations_en_f32() {
        assert_eq!(food("minecraft:mushroom_stew").saturation, 7.2000003);
        assert_eq!(food("minecraft:golden_carrot").saturation, 14.400001);
        assert_eq!(food("minecraft:beef").saturation, 1.8000001);
        assert_eq!(food("minecraft:cooked_beef").saturation, 12.8);
    }

    #[test]
    fn effets_portes_tels_quels() {
        assert!(food("minecraft:golden_apple").can_always_eat);
        assert_eq!(food("minecraft:golden_apple").saturation, 9.6);
        assert_eq!(
            consumable("minecraft:golden_apple").on_consume_effects,
            vec![ConsumeEffect::ApplyEffects {
                effects: vec![
                    effect("minecraft:regeneration", 1, 100),
                    effect("minecraft:absorption", 0, 2400),
                ],
                probability: 1.0,
            }]
        );
        assert_eq!(
            consumable("minecraft:chicken").on_consume_effects,
            vec![ConsumeEffect::ApplyEffects {
                effects: vec![effect("minecraft:hunger", 0, 600)],
                probability: 0.3,
            }]
        );
        assert_eq!(
            consumable("minecraft:chorus_fruit").on_consume_effects,
            vec![ConsumeEffect::TeleportRandomly {}]
        );
    }

    #[test]
    fn miel_ragout_et_algue() {
        let honey = consumable("minecraft:honey_bottle");
        assert_eq!(honey.duration_ticks(), 40);
        assert_eq!(honey.animation, UseAnimation::Drink);
        assert_eq!(honey.sound, "minecraft:item.honey_bottle.drink");
        assert!(!honey.has_consume_particles);
        assert_eq!(
            honey.on_consume_effects,
            vec![ConsumeEffect::RemoveEffects {
                effects: "minecraft:poison".to_owned()
            }]
        );
        assert_eq!(
            food("minecraft:honey_bottle").remainder,
            item_id_of_name("minecraft:glass_bottle")
        );
        for stew in [
            "minecraft:mushroom_stew",
            "minecraft:rabbit_stew",
            "minecraft:beetroot_soup",
            "minecraft:suspicious_stew",
        ] {
            assert_eq!(
                food(stew).remainder,
                item_id_of_name("minecraft:bowl"),
                "{stew}"
            );
        }
        assert_eq!(consumable("minecraft:dried_kelp").duration_ticks(), 16);
    }

    #[test]
    fn sons_connus_du_registre() {
        for food in foods().values() {
            if let Some(consumable) = &food.consumable {
                assert!(static_registry_id(SOUND_EVENT_REGISTRY, &consumable.sound).is_some());
            }
        }
    }
}
