use serde::Deserialize;
use serde::de::IgnoredAny;
use std::sync::OnceLock;

const COLUMNS: [&str; 8] = [
    "flags",
    "faces",
    "fluid",
    "fluid_amount",
    "light_emission",
    "light_dampening",
    "destroy_speed",
    "explosion_resistance",
];
const REQUIRES_CORRECT_TOOL: &str = "requires_correct_tool";
const WATER_FLUIDS: [&str; 2] = ["minecraft:water", "minecraft:flowing_water"];

#[derive(Debug, Deserialize)]
struct RawData {
    flags: Vec<String>,
    columns: Vec<String>,
    fluids: Vec<String>,
    states: Vec<RawState>,
}

type RawState = (
    u32,
    u64,
    u8,
    u8,
    u8,
    u8,
    f32,
    f32,
    IgnoredAny,
    IgnoredAny,
    IgnoredAny,
    IgnoredAny,
);

#[derive(Debug, Clone, Copy)]
pub(crate) struct MiningState {
    destroy_speed: f32,
    requires_correct_tool: bool,
    water_amount: u8,
    pub(crate) flags: u32,
    pub(crate) faces: u64,
    pub(crate) fluid: u8,
    pub(crate) fluid_amount: u8,
    pub(crate) light_emission: u8,
    pub(crate) light_dampening: u8,
    pub(crate) explosion_resistance: f32,
}

static DATA: OnceLock<Vec<MiningState>> = OnceLock::new();

fn data() -> &'static [MiningState] {
    DATA.get_or_init(|| {
        let raw: RawData = serde_json::from_str(include_str!("../data/26.3/physics.json"))
            .expect("embedded 26.3/physics.json is valid");
        assert!(
            raw.columns
                .iter()
                .map(String::as_str)
                .take(COLUMNS.len())
                .eq(COLUMNS),
            "physics.json: colonnes inattendues {:?}",
            raw.columns
        );
        let tool_bit = raw
            .flags
            .iter()
            .position(|flag| flag == REQUIRES_CORRECT_TOOL)
            .unwrap_or_else(|| panic!("physics.json: drapeau {REQUIRES_CORRECT_TOOL} absent"));
        let water: Vec<bool> = raw
            .fluids
            .iter()
            .map(|fluid| WATER_FLUIDS.contains(&fluid.as_str()))
            .collect();
        raw.states
            .iter()
            .map(
                |&(flags, faces, fluid, amount, emission, dampening, hardness, resistance, ..)| {
                    MiningState {
                        destroy_speed: hardness,
                        requires_correct_tool: flags & (1 << tool_bit) != 0,
                        water_amount: if water[usize::from(fluid)] { amount } else { 0 },
                        flags,
                        faces,
                        fluid,
                        fluid_amount: amount,
                        light_emission: emission,
                        light_dampening: dampening,
                        explosion_resistance: resistance,
                    }
                },
            )
            .collect()
    })
}

pub(crate) fn entry(state: i32) -> Option<&'static MiningState> {
    usize::try_from(state)
        .ok()
        .and_then(|index| data().get(index))
}

pub fn destroy_speed(state: i32) -> f32 {
    entry(state).map_or(-1.0, |entry| entry.destroy_speed)
}

pub fn requires_correct_tool(state: i32) -> bool {
    entry(state).is_some_and(|entry| entry.requires_correct_tool)
}

pub fn water_amount(state: i32) -> u8 {
    entry(state).map_or(0, |entry| entry.water_amount)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{EXPECTED_STATE_COUNT, default_state_of_name, state_with};

    fn state(name: &str) -> i32 {
        default_state_of_name(name).unwrap()
    }

    #[test]
    fn one_entry_per_state() {
        assert_eq!(data().len(), EXPECTED_STATE_COUNT as usize);
    }

    #[test]
    fn hardness_of_known_blocks() {
        for (name, hardness, tool) in [
            ("minecraft:stone", 1.5, true),
            ("minecraft:oak_log", 2.0, false),
            ("minecraft:dirt", 0.5, false),
            ("minecraft:obsidian", 50.0, true),
            ("minecraft:oak_leaves", 0.2, false),
            ("minecraft:cobweb", 4.0, true),
            ("minecraft:iron_ore", 3.0, true),
            ("minecraft:short_grass", 0.0, false),
            ("minecraft:bedrock", -1.0, false),
        ] {
            assert_eq!(destroy_speed(state(name)), hardness, "{name}");
            assert_eq!(requires_correct_tool(state(name)), tool, "{name}");
        }
    }

    #[test]
    fn water_is_told_apart_from_lava_and_air() {
        assert_eq!(water_amount(state("minecraft:water")), 8);
        assert_eq!(water_amount(state("minecraft:lava")), 0);
        assert_eq!(water_amount(state("minecraft:air")), 0);
        let slab = crate::blocks::block_id_of_name("minecraft:oak_slab").unwrap();
        let wet = state_with(slab, &[("waterlogged", "true")]).unwrap();
        assert_eq!(water_amount(wet), 8);
    }

    #[test]
    fn unknown_states_never_break() {
        assert_eq!(destroy_speed(-1), -1.0);
        assert_eq!(destroy_speed(EXPECTED_STATE_COUNT), -1.0);
        assert!(!requires_correct_tool(-1));
        assert_eq!(water_amount(i32::MAX), 0);
    }
}
