use std::sync::OnceLock;

use serde::Deserialize;

use crate::primitives::{write_f64, write_string};
use crate::static_registries::{ATTRIBUTE_REGISTRY, static_registry_id};
use crate::varint::write_var_int;

pub const UPDATE_ATTRIBUTES: i32 = 0x86;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GearSlot {
    MainHand,
    Head,
}

impl GearSlot {
    pub fn name(self) -> &'static str {
        match self {
            GearSlot::MainHand => "mainhand",
            GearSlot::Head => "head",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    AddValue,
    AddMultipliedBase,
    AddMultipliedTotal,
}

impl Operation {
    fn id(self) -> i32 {
        match self {
            Operation::AddValue => 0,
            Operation::AddMultipliedBase => 1,
            Operation::AddMultipliedTotal => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum LevelValue {
    #[serde(rename = "minecraft:linear")]
    Linear {
        base: f32,
        per_level_above_first: f32,
    },
    #[serde(rename = "minecraft:levels_squared")]
    LevelsSquared { added: f32 },
}

impl LevelValue {
    pub fn at(self, level: i32) -> f32 {
        match self {
            LevelValue::Linear {
                base,
                per_level_above_first,
            } => base + per_level_above_first * (level - 1) as f32,
            LevelValue::LevelsSquared { added } => (level * level) as f32 + added,
        }
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MiningAttribute {
    pub enchantment: String,
    pub slots: Vec<GearSlot>,
    pub id: String,
    pub attribute: String,
    pub operation: Operation,
    pub amount: LevelValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ExperienceChange {
    #[serde(rename = "minecraft:set")]
    Set { value: f32 },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockExperienceEffect {
    pub enchantment: String,
    pub slots: Vec<GearSlot>,
    pub effect: ExperienceChange,
}

#[derive(Debug, Deserialize)]
pub struct MiningEnchantments {
    pub attributes: Vec<MiningAttribute>,
    pub block_experience: Vec<BlockExperienceEffect>,
}

pub fn mining_enchantments() -> &'static MiningEnchantments {
    static DATA: OnceLock<MiningEnchantments> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/26.3/mining_enchantments.json"))
            .expect("embedded 26.3/mining_enchantments.json is valid")
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributeState {
    pub attribute: &'static str,
    pub base: f64,
    pub modifiers: Vec<(String, f64, Operation)>,
}

pub fn mining_attributes_payload(entity_id: i32, attributes: &[AttributeState]) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    write_var_int(attributes.len() as i32, &mut payload);
    for state in attributes {
        let id = static_registry_id(ATTRIBUTE_REGISTRY, state.attribute);
        debug_assert!(id.is_some(), "attribut {} inconnu", state.attribute);
        write_var_int(id.unwrap_or_default(), &mut payload);
        write_f64(state.base, &mut payload);
        write_var_int(state.modifiers.len() as i32, &mut payload);
        for (id, amount, operation) in &state.modifiers {
            write_string(id, &mut payload);
            write_f64(*amount, &mut payload);
            write_var_int(operation.id(), &mut payload);
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effets_extraits_du_rapport_officiel() {
        let data = mining_enchantments();
        let amounts = |name: &str| -> Vec<f32> {
            let given = data
                .attributes
                .iter()
                .find(|given| given.enchantment == name)
                .unwrap();
            assert!(static_registry_id(ATTRIBUTE_REGISTRY, &given.attribute).is_some());
            (1..=5).map(|level| given.amount.at(level)).collect()
        };
        assert_eq!(
            amounts("minecraft:efficiency"),
            [2.0, 5.0, 10.0, 17.0, 26.0]
        );
        assert_eq!(amounts("minecraft:aqua_affinity")[..2], [4.0, 8.0]);
        assert_eq!(data.attributes.len(), 2);
        let [silk] = data.block_experience.as_slice() else {
            panic!("{:?}", data.block_experience);
        };
        assert_eq!(silk.enchantment, "minecraft:silk_touch");
        assert_eq!(silk.slots, [GearSlot::MainHand]);
        assert_eq!(silk.effect, ExperienceChange::Set { value: 0.0 });
    }

    #[test]
    fn attributs_ecrits_octet_par_octet() {
        let state = AttributeState {
            attribute: "minecraft:mining_efficiency",
            base: 0.0,
            modifiers: vec![("a:b".to_owned(), 26.0, Operation::AddMultipliedTotal)],
        };
        let id = static_registry_id(ATTRIBUTE_REGISTRY, state.attribute).unwrap();
        let mut expected = vec![7, 1, id as u8];
        expected.extend(0f64.to_be_bytes());
        expected.extend([1, 3, b'a', b':', b'b']);
        expected.extend(26f64.to_be_bytes());
        expected.push(2);
        assert_eq!(mining_attributes_payload(7, &[state]), expected);
    }
}
