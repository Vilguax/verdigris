use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const BLOCK_LOOT_FOLDER: &str = "blocks";
pub const CHEST_LOOT_FOLDER: &str = "chests";

type Kinds = BTreeMap<String, u32>;

#[derive(Debug, Clone, Deserialize)]
pub struct LootData {
    pub game_version: String,
    pub server_jar_sha1: String,
    pub tables: BTreeMap<String, Value>,
    pub predicates: BTreeMap<String, Value>,
    pub wall_blocks: BTreeMap<String, String>,
    pub inventory: BTreeMap<String, BTreeMap<String, Kinds>>,
}

static DATA: OnceLock<LootData> = OnceLock::new();

pub fn loot_data() -> &'static LootData {
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/26.3/loot_tables.json"))
            .expect("embedded 26.3/loot_tables.json is valid LootData")
    })
}

pub fn block_loot_key(block: &str) -> Option<String> {
    let data = loot_data();
    if let Some(key) = data.wall_blocks.get(block) {
        return Some(key.clone());
    }
    let name = block.strip_prefix("minecraft:")?;
    let key = format!("{BLOCK_LOOT_FOLDER}/{name}");
    data.tables.contains_key(&key).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{block_id_of_name, blocks_data};

    #[test]
    fn metadata_cible_26_3() {
        let data = loot_data();
        assert_eq!(data.game_version, "26.3");
        assert_eq!(
            data.server_jar_sha1,
            "33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c"
        );
    }

    #[test]
    fn expected_tables_are_present() {
        let data = loot_data();
        for name in [
            "blocks/stone",
            "blocks/oak_log",
            "blocks/grass_block",
            "blocks/tall_grass",
            "blocks/gravel",
            "blocks/oak_leaves",
            "blocks/iron_ore",
            "blocks/chest",
            "chests/simple_dungeon",
        ] {
            assert!(data.tables.contains_key(name), "table absente {name}");
        }
        let count = |folder: &str| {
            data.tables
                .keys()
                .filter(|name| name.split('/').next() == Some(folder))
                .count()
        };
        assert_eq!(count(BLOCK_LOOT_FOLDER), 1201);
        assert_eq!(count(CHEST_LOOT_FOLDER), 58);
    }

    #[test]
    fn inventory_counts_the_tables() {
        let inventory = &loot_data().inventory;
        assert_eq!(
            inventory[BLOCK_LOOT_FOLDER]["tables"]["minecraft:block"],
            1201
        );
        assert_eq!(
            inventory[CHEST_LOOT_FOLDER]["tables"]["minecraft:chest"],
            58
        );
        assert_eq!(
            inventory[BLOCK_LOOT_FOLDER]["entries"]["minecraft:item"],
            1346
        );
    }

    #[test]
    fn wall_blocks_share_the_standing_table() {
        assert_eq!(loot_data().wall_blocks.len(), 63);
        for block in loot_data().wall_blocks.keys() {
            assert!(block_id_of_name(block).is_some(), "bloc inconnu {block}");
        }
        assert_eq!(
            block_loot_key("minecraft:wall_torch").as_deref(),
            Some("blocks/torch")
        );
        assert_eq!(
            block_loot_key("minecraft:oak_wall_hanging_sign").as_deref(),
            Some("blocks/oak_hanging_sign")
        );
        assert_eq!(
            block_loot_key("minecraft:cobblestone_wall").as_deref(),
            Some("blocks/cobblestone_wall")
        );
    }

    #[test]
    fn blocks_without_a_table() {
        let mut missing: Vec<&str> = blocks_data()
            .blocks
            .iter()
            .map(|block| block.name.as_str())
            .filter(|name| block_loot_key(name).is_none())
            .collect();
        missing.sort_unstable();
        assert_eq!(missing.len(), 22);
        for name in ["minecraft:air", "minecraft:bedrock", "minecraft:water"] {
            assert!(missing.contains(&name), "{name} ne lache rien");
        }
        assert_eq!(block_loot_key("autre:pierre"), None);
    }
}
