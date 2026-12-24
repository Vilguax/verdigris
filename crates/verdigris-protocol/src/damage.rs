use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

pub const DAMAGE_TYPE_REGISTRY: &str = "minecraft:damage_type";

pub const ARROW: i32 = 0;
pub const CACTUS: i32 = 2;
pub const CAMPFIRE: i32 = 3;
pub const CRAMMING: i32 = 4;
pub const DROWN: i32 = 6;
pub const EXPLOSION: i32 = 9;
pub const FALL: i32 = 10;
pub const FALLING_ANVIL: i32 = 11;
pub const FALLING_STALACTITE: i32 = 13;
pub const FREEZE: i32 = 17;
pub const GENERIC: i32 = 18;
pub const GENERIC_KILL: i32 = 19;
pub const HOT_FLOOR: i32 = 20;
pub const IN_FIRE: i32 = 21;
pub const IN_WALL: i32 = 22;
pub const LAVA: i32 = 24;
pub const MACE_SMASH: i32 = 26;
pub const MAGIC: i32 = 27;
pub const MOB_ATTACK: i32 = 28;
pub const ON_FIRE: i32 = 31;
pub const OUT_OF_WORLD: i32 = 32;
pub const PLAYER_ATTACK: i32 = 34;
pub const PLAYER_EXPLOSION: i32 = 35;
pub const STALAGMITE: i32 = 39;
pub const STARVE: i32 = 40;
pub const SWEET_BERRY_BUSH: i32 = 43;
pub const THORNS: i32 = 44;

pub const TAG_BYPASSES_ARMOR: &str = "minecraft:bypasses_armor";
pub const TAG_BYPASSES_COOLDOWN: &str = "minecraft:bypasses_cooldown";
pub const TAG_BYPASSES_EFFECTS: &str = "minecraft:bypasses_effects";
pub const TAG_BYPASSES_ENCHANTMENTS: &str = "minecraft:bypasses_enchantments";
pub const TAG_BYPASSES_INVULNERABILITY: &str = "minecraft:bypasses_invulnerability";
pub const TAG_BYPASSES_RESISTANCE: &str = "minecraft:bypasses_resistance";
pub const TAG_DAMAGES_HELMET: &str = "minecraft:damages_helmet";
pub const TAG_IS_DROWNING: &str = "minecraft:is_drowning";
pub const TAG_IS_EXPLOSION: &str = "minecraft:is_explosion";
pub const TAG_IS_FALL: &str = "minecraft:is_fall";
pub const TAG_IS_FIRE: &str = "minecraft:is_fire";
pub const TAG_IS_FREEZING: &str = "minecraft:is_freezing";
pub const TAG_IS_PROJECTILE: &str = "minecraft:is_projectile";
pub const TAG_NO_IMPACT: &str = "minecraft:no_impact";
pub const TAG_NO_KNOCKBACK: &str = "minecraft:no_knockback";
pub const TAG_PANIC_CAUSES: &str = "minecraft:panic_causes";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scaling {
    Never,
    Always,
    WhenCausedByLivingNonPlayer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DamageEffects {
    #[default]
    Hurt,
    Thorns,
    Drowning,
    Burning,
    Poking,
    Freezing,
}

impl DamageEffects {
    pub fn hurt_sound(self) -> &'static str {
        match self {
            DamageEffects::Hurt | DamageEffects::Thorns => "minecraft:entity.player.hurt",
            DamageEffects::Drowning => "minecraft:entity.player.hurt_drown",
            DamageEffects::Burning => "minecraft:entity.player.hurt_on_fire",
            DamageEffects::Poking => "minecraft:entity.player.hurt_sweet_berry_bush",
            DamageEffects::Freezing => "minecraft:entity.player.hurt_freeze",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathMessageType {
    #[default]
    Default,
    FallVariants,
    IntentionalGameDesign,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DamageType {
    #[serde(skip)]
    pub id: i32,
    #[serde(skip)]
    pub name: String,
    pub message_id: String,
    pub exhaustion: f32,
    pub scaling: Scaling,
    #[serde(default)]
    pub effects: DamageEffects,
    #[serde(default)]
    pub death_message_type: DeathMessageType,
}

impl DamageType {
    pub fn death_message_key(&self) -> String {
        format!("death.attack.{}", self.message_id)
    }
}

#[derive(Deserialize)]
struct RawData {
    damage_type: BTreeMap<String, DamageType>,
    damage_type_tags: HashMap<String, Vec<String>>,
}

struct DamageData {
    types: Vec<DamageType>,
    tags: HashMap<String, Vec<i32>>,
}

static DATA: OnceLock<DamageData> = OnceLock::new();

fn collect_tag(raw: &RawData, tag: &str, path: &mut Vec<String>, ids: &mut Vec<i32>) {
    if path.iter().any(|seen| seen == tag) {
        panic!("etiquette de degats {tag} cyclique");
    }
    let values = raw
        .damage_type_tags
        .get(tag)
        .unwrap_or_else(|| panic!("etiquette de degats {tag} absente"));
    path.push(tag.to_owned());
    for value in values {
        if let Some(nested) = value.strip_prefix('#') {
            collect_tag(raw, nested, path, ids);
        } else {
            let id = raw
                .damage_type
                .keys()
                .position(|name| name == value)
                .unwrap_or_else(|| panic!("etiquette {tag}: type {value} inconnu"));
            ids.push(id as i32);
        }
    }
    path.pop();
}

fn data() -> &'static DamageData {
    DATA.get_or_init(|| {
        let raw: RawData = serde_json::from_str(include_str!("../data/26.3/gameplay.json"))
            .expect("embedded 26.3/gameplay.json is valid");
        let tags = raw
            .damage_type_tags
            .keys()
            .map(|tag| {
                let mut ids = Vec::new();
                collect_tag(&raw, tag, &mut Vec::new(), &mut ids);
                ids.sort_unstable();
                ids.dedup();
                (tag.clone(), ids)
            })
            .collect();
        let types = raw
            .damage_type
            .into_iter()
            .enumerate()
            .map(|(id, (name, entry))| DamageType {
                id: id as i32,
                name,
                ..entry
            })
            .collect();
        DamageData { types, tags }
    })
}

pub fn damage_types() -> &'static [DamageType] {
    &data().types
}

pub fn damage_type(id: i32) -> Option<&'static DamageType> {
    data().types.get(usize::try_from(id).ok()?)
}

pub fn damage_type_id(name: &str) -> Option<i32> {
    data()
        .types
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.id)
}

pub fn damage_tag(tag: &str) -> &'static [i32] {
    data().tags.get(tag).map_or(&[], Vec::as_slice)
}

pub fn has_damage_tag(id: i32, tag: &str) -> bool {
    damage_tag(tag).binary_search(&id).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::network_data;
    use crate::static_registries::{SOUND_EVENT_REGISTRY, static_registry_id};

    fn names(tag: &str) -> Vec<&'static str> {
        damage_tag(tag)
            .iter()
            .map(|&id| damage_type(id).unwrap().name.as_str())
            .collect()
    }

    #[test]
    fn ordre_du_registre_synchronise() {
        let registry = network_data().registry(DAMAGE_TYPE_REGISTRY).unwrap();
        assert_eq!(damage_types().len(), 51);
        for entry in damage_types() {
            assert_eq!(registry.entry_name(entry.id), Some(entry.name.as_str()));
            assert_eq!(registry.entry_id(&entry.name), Some(entry.id));
        }
        assert_eq!(registry.entry_name(51), None);
    }

    #[test]
    fn ids_nommes() {
        for (name, id) in [
            ("minecraft:arrow", ARROW),
            ("minecraft:cactus", CACTUS),
            ("minecraft:campfire", CAMPFIRE),
            ("minecraft:cramming", CRAMMING),
            ("minecraft:drown", DROWN),
            ("minecraft:explosion", EXPLOSION),
            ("minecraft:fall", FALL),
            ("minecraft:falling_anvil", FALLING_ANVIL),
            ("minecraft:falling_stalactite", FALLING_STALACTITE),
            ("minecraft:generic", GENERIC),
            ("minecraft:generic_kill", GENERIC_KILL),
            ("minecraft:hot_floor", HOT_FLOOR),
            ("minecraft:in_fire", IN_FIRE),
            ("minecraft:in_wall", IN_WALL),
            ("minecraft:lava", LAVA),
            ("minecraft:mace_smash", MACE_SMASH),
            ("minecraft:magic", MAGIC),
            ("minecraft:on_fire", ON_FIRE),
            ("minecraft:out_of_world", OUT_OF_WORLD),
            ("minecraft:player_attack", PLAYER_ATTACK),
            ("minecraft:player_explosion", PLAYER_EXPLOSION),
            ("minecraft:starve", STARVE),
            ("minecraft:sweet_berry_bush", SWEET_BERRY_BUSH),
            ("minecraft:thorns", THORNS),
        ] {
            assert_eq!(damage_type_id(name), Some(id), "{name}");
            assert_eq!(damage_type(id).unwrap().name, name);
        }
        assert_eq!(damage_type(-1), None);
        assert_eq!(damage_type(51), None);
        assert_eq!(damage_type_id("minecraft:absent"), None);
    }

    #[test]
    fn etiquettes_utiles() {
        for id in [LAVA, IN_FIRE, ON_FIRE, HOT_FLOOR, CAMPFIRE] {
            assert!(has_damage_tag(id, TAG_IS_FIRE));
        }
        assert!(!has_damage_tag(FALL, TAG_IS_FIRE));
        let bypass = vec!["minecraft:generic_kill", "minecraft:out_of_world"];
        assert_eq!(names(TAG_BYPASSES_INVULNERABILITY), bypass);
        assert_eq!(names(TAG_BYPASSES_RESISTANCE), bypass);
        assert_eq!(names(TAG_BYPASSES_EFFECTS), vec!["minecraft:starve"]);
        assert_eq!(names(TAG_NO_IMPACT), vec!["minecraft:drown"]);
        assert!(names(TAG_BYPASSES_COOLDOWN).is_empty());
        assert!(names("minecraft:absent").is_empty());
        for id in [FALL, DROWN, LAVA, ON_FIRE, IN_FIRE, OUT_OF_WORLD, STARVE] {
            assert!(has_damage_tag(id, TAG_NO_KNOCKBACK));
        }
        assert!(has_damage_tag(FALL, "minecraft:bypasses_shield"));
    }

    #[test]
    fn champs_des_types() {
        let fall = damage_type(FALL).unwrap();
        assert_eq!(fall.message_id, "fall");
        assert_eq!(fall.exhaustion, 0.0);
        assert_eq!(fall.scaling, Scaling::WhenCausedByLivingNonPlayer);
        assert_eq!(fall.effects, DamageEffects::Hurt);
        assert_eq!(fall.death_message_type, DeathMessageType::FallVariants);
        let lava = damage_type(LAVA).unwrap();
        assert_eq!(lava.exhaustion, 0.1);
        assert_eq!(lava.effects, DamageEffects::Burning);
        assert_eq!(damage_type(DROWN).unwrap().effects, DamageEffects::Drowning);
        let id = damage_type_id("minecraft:bad_respawn_point").unwrap();
        let bed = damage_type(id).unwrap();
        assert_eq!(bed.scaling, Scaling::Always);
        assert_eq!(
            bed.death_message_type,
            DeathMessageType::IntentionalGameDesign
        );
    }

    #[test]
    fn cles_de_message_de_mort() {
        for (id, key) in [
            (FALL, "death.attack.fall"),
            (DROWN, "death.attack.drown"),
            (LAVA, "death.attack.lava"),
            (IN_FIRE, "death.attack.inFire"),
            (CAMPFIRE, "death.attack.inFire"),
            (ON_FIRE, "death.attack.onFire"),
            (HOT_FLOOR, "death.attack.hotFloor"),
            (IN_WALL, "death.attack.inWall"),
            (OUT_OF_WORLD, "death.attack.outOfWorld"),
            (STARVE, "death.attack.starve"),
            (GENERIC_KILL, "death.attack.genericKill"),
            (GENERIC, "death.attack.generic"),
        ] {
            assert_eq!(damage_type(id).unwrap().death_message_key(), key);
        }
    }

    #[test]
    fn sons_de_blessure_connus() {
        for effects in [
            DamageEffects::Hurt,
            DamageEffects::Thorns,
            DamageEffects::Drowning,
            DamageEffects::Burning,
            DamageEffects::Poking,
            DamageEffects::Freezing,
        ] {
            assert!(static_registry_id(SOUND_EVENT_REGISTRY, effects.hurt_sound()).is_some());
        }
    }
}
