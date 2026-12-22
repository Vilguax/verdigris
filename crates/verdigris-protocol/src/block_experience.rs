use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::blocks::{block_id_of_name, block_of_state};

type Draws = Vec<(i32, i32)>;

#[derive(Debug, Deserialize)]
struct RawData {
    unenchanted: Vec<String>,
    blocks: HashMap<String, Draws>,
}

#[derive(Debug)]
struct BlockExperience {
    unenchanted: Vec<i32>,
    blocks: HashMap<i32, Draws>,
}

fn block_named(name: &str) -> i32 {
    block_id_of_name(name).unwrap_or_else(|| panic!("block_experience.json: bloc {name} inconnu"))
}

fn data() -> &'static BlockExperience {
    static DATA: OnceLock<BlockExperience> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: RawData = serde_json::from_str(include_str!("../data/26.3/block_experience.json"))
            .expect("embedded 26.3/block_experience.json is valid");
        let resolve = |(name, draws): (String, Draws)| {
            assert!(
                draws
                    .iter()
                    .all(|&(least, most)| 0 <= least && least <= most),
                "block_experience.json: bornes de {name} {draws:?}"
            );
            (block_named(&name), draws)
        };
        BlockExperience {
            unenchanted: raw
                .unenchanted
                .iter()
                .map(|name| block_named(name))
                .collect(),
            blocks: raw.blocks.into_iter().map(resolve).collect(),
        }
    })
}

pub fn block_experience(state: i32) -> &'static [(i32, i32)] {
    data()
        .blocks
        .get(&block_of_state(state))
        .map_or(&[], Vec::as_slice)
}

pub fn experience_ignores_enchantments(state: i32) -> bool {
    data().unenchanted.contains(&block_of_state(state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::default_state_of_name;

    fn bounds(name: &str) -> (i32, i32) {
        let state = default_state_of_name(&format!("minecraft:{name}")).unwrap();
        let sum = |(low, high): (i32, i32), &(least, most): &(i32, i32)| (low + least, high + most);
        block_experience(state).iter().fold((0, 0), sum)
    }

    #[test]
    fn only_the_measured_blocks_give_experience() {
        assert_eq!(data().blocks.len(), 18);
        assert_eq!(data().unenchanted.len(), 1);
        for (name, expected) in [
            ("coal_ore", (0, 2)),
            ("deepslate_diamond_ore", (3, 7)),
            ("nether_gold_ore", (0, 1)),
            ("sculk", (1, 1)),
            ("sculk_shrieker", (5, 5)),
            ("spawner", (15, 43)),
            ("trial_spawner", (0, 0)),
            ("iron_ore", (0, 0)),
            ("stone", (0, 0)),
        ] {
            assert_eq!(bounds(name), expected, "{name}");
        }
    }
}
