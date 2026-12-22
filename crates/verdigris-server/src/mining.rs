use verdigris_protocol::{destroy_speed, requires_correct_tool, tool_of};

use crate::mining_gear::Gear;

const HAND_SPEED: f32 = 1.0;
const CORRECT_TOOL_DIVISOR: f32 = 30.0;
const WRONG_TOOL_DIVISOR: f32 = 100.0;
const AIRBORNE_DIVISOR: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stance {
    pub on_ground: bool,
    pub eye_in_water: bool,
}

pub fn mining_speed(state: i32, item: Option<i32>) -> f32 {
    let Some(tool) = item.and_then(tool_of) else {
        return HAND_SPEED;
    };
    tool.rules
        .iter()
        .filter(|rule| rule.contains(state))
        .find_map(|rule| rule.speed)
        .unwrap_or(tool.default_mining_speed)
}

pub fn has_correct_tool(state: i32, item: Option<i32>) -> bool {
    if !requires_correct_tool(state) {
        return true;
    }
    item.and_then(tool_of).is_some_and(|tool| {
        tool.rules
            .iter()
            .filter(|rule| rule.contains(state))
            .find_map(|rule| rule.correct_for_drops)
            .unwrap_or(false)
    })
}

pub fn destroy_progress(state: i32, gear: &Gear, stance: Stance) -> f32 {
    let hardness = destroy_speed(state);
    if hardness < 0.0 {
        return 0.0;
    }
    let mut speed = mining_speed(state, gear.tool.item);
    if speed > HAND_SPEED {
        speed += gear.efficiency();
    }
    if stance.eye_in_water {
        speed *= gear.submerged_speed();
    }
    if !stance.on_ground {
        speed /= AIRBORNE_DIVISOR;
    }
    let divisor = if has_correct_tool(state, gear.tool.item) {
        CORRECT_TOOL_DIVISOR
    } else {
        WRONG_TOOL_DIVISOR
    };
    speed / hardness / divisor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::{blocks_data, default_state_of_name, item_id_of_name};

    const STANDING: Stance = Stance {
        on_ground: true,
        eye_in_water: false,
    };

    fn state(name: &str) -> i32 {
        default_state_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn item(name: &str) -> Option<i32> {
        (name != "main").then(|| item_id_of_name(&format!("minecraft:{name}")).unwrap())
    }

    fn progress(block: &str, tool: &str) -> f32 {
        destroy_progress(state(block), &item(tool).into(), STANDING)
    }

    fn ticks(progress: f32) -> Option<u32> {
        (1..100_000).find(|&count| progress * count as f32 >= 1.0)
    }

    #[test]
    fn break_times_match_vanilla() {
        for (block, tool, expected) in [
            ("stone", "main", 150),
            ("stone", "wooden_pickaxe", 23),
            ("stone", "stone_pickaxe", 12),
            ("stone", "iron_pickaxe", 8),
            ("stone", "diamond_pickaxe", 6),
            ("stone", "netherite_pickaxe", 5),
            ("stone", "golden_pickaxe", 4),
            ("oak_log", "main", 60),
            ("oak_log", "wooden_axe", 30),
            ("oak_log", "stone_axe", 15),
            ("oak_log", "iron_axe", 10),
            ("oak_log", "diamond_axe", 8),
            ("dirt", "main", 15),
            ("dirt", "wooden_shovel", 8),
            ("obsidian", "diamond_pickaxe", 188),
            ("obsidian", "iron_pickaxe", 834),
            ("oak_leaves", "main", 6),
            ("oak_leaves", "iron_sword", 4),
            ("oak_leaves", "wooden_hoe", 3),
            ("cobweb", "main", 400),
            ("cobweb", "iron_sword", 8),
            ("cobweb", "shears", 8),
        ] {
            assert_eq!(
                ticks(progress(block, tool)),
                Some(expected),
                "{block} avec {tool}"
            );
        }
    }

    #[test]
    fn progress_is_an_exact_f32() {
        assert_eq!(progress("stone", "main"), 1.0 / 1.5 / 100.0);
        assert_eq!(progress("stone", "wooden_pickaxe"), 2.0 / 1.5 / 30.0);
        assert_eq!(progress("oak_log", "main"), 1.0 / 2.0 / 30.0);
    }

    #[test]
    fn instant_and_unbreakable_blocks() {
        for tool in ["main", "iron_pickaxe", "shears"] {
            assert_eq!(progress("short_grass", tool), f32::INFINITY, "{tool}");
            assert_eq!(progress("bedrock", tool), 0.0, "{tool}");
        }
        assert!(progress("bamboo", "iron_sword") >= 1.0);
        assert!(progress("oak_leaves", "shears") >= 1.0);
        assert_eq!(ticks(progress("bedrock", "main")), None);
    }

    #[test]
    fn water_and_air_slow_the_player_down() {
        let stone = state("stone");
        let pickaxe = item("wooden_pickaxe").into();
        let with = |on_ground, eye_in_water| {
            ticks(destroy_progress(
                stone,
                &pickaxe,
                Stance {
                    on_ground,
                    eye_in_water,
                },
            ))
        };
        assert_eq!(with(true, true), Some(113));
        assert_eq!(with(false, false), Some(113));
        assert_eq!(with(false, true), Some(563));
    }

    #[test]
    fn correct_tools_for_drops() {
        for (block, tool, expected) in [
            ("stone", "wooden_pickaxe", true),
            ("stone", "iron_axe", false),
            ("iron_ore", "wooden_pickaxe", false),
            ("iron_ore", "stone_pickaxe", true),
            ("diamond_ore", "iron_pickaxe", true),
            ("diamond_ore", "stone_pickaxe", false),
            ("obsidian", "iron_pickaxe", false),
            ("obsidian", "diamond_pickaxe", true),
            ("oak_log", "main", true),
            ("cobweb", "iron_sword", true),
            ("cobweb", "main", false),
            ("oak_leaves", "shears", true),
            ("stone", "stick", false),
        ] {
            assert_eq!(
                has_correct_tool(state(block), item(tool)),
                expected,
                "{block} avec {tool}"
            );
        }
    }

    #[test]
    fn enchanted_gear_agrees_with_the_vanilla_oracle() {
        let oracle = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-minage/vitesse.tsv"
        ));
        let mut checked = 0;
        for line in oracle.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let [name, efficiency, affinity, medium, footing, expected] = fields[..] else {
                panic!("ligne illisible {line}");
            };
            let levels = |name, level: &str| match level.parse().unwrap() {
                0 => Vec::new(),
                level => vec![(name, level)],
            };
            let held = enchanted(
                item_id_of_name(name).unwrap(),
                &levels("efficiency", efficiency),
            );
            let helmet = enchanted(
                item_id_of_name("minecraft:iron_helmet").unwrap(),
                &levels("aqua_affinity", affinity),
            );
            let gear = Gear::of(Some(&held), Some(&helmet));
            let stance = Stance {
                on_ground: footing == "sol",
                eye_in_water: medium == "eau",
            };
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for state in 0..blocks_data().state_count {
                for byte in destroy_progress(state, &gear, stance)
                    .to_bits()
                    .to_le_bytes()
                {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                }
            }
            assert_eq!(format!("{hash:016x}"), expected, "{line}");
            checked += 1;
        }
        assert_eq!(checked, 160);
    }

    #[test]
    fn every_tool_agrees_with_the_vanilla_oracle() {
        let oracle = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-minage/outils.tsv"
        ));
        let mut checked = 0;
        for line in oracle.lines() {
            let (name, expected) = line.split_once('\t').unwrap();
            let held = (name != "minecraft:air").then(|| item_id_of_name(name).unwrap());
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            let mut feed = |byte: u8| {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            };
            for state in 0..blocks_data().state_count {
                for byte in mining_speed(state, held).to_bits().to_le_bytes() {
                    feed(byte);
                }
                feed(u8::from(has_correct_tool(state, held)));
            }
            assert_eq!(format!("{hash:016x}"), expected, "{name}");
            checked += 1;
        }
        assert_eq!(checked, 39);
    }
}
