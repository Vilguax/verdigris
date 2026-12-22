use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::blocks::{block_id_of_name, blocks_data, item_id_of_name, state_to_block};
use crate::network::network_data;

pub const BLOCK_REGISTRY: &str = "minecraft:block";
pub const ITEM_REGISTRY: &str = "minecraft:item";

#[derive(Debug, Deserialize)]
struct RawData {
    game_version: String,
    server_jar_sha1: String,
    items: HashMap<String, RawItem>,
}

#[derive(Debug, Deserialize)]
struct RawItem {
    tool: Option<RawTool>,
}

#[derive(Debug, Deserialize)]
struct RawTool {
    rules: Vec<RawRule>,
    default_mining_speed: f32,
    damage_per_block: i32,
    can_destroy_blocks_in_creative: bool,
}

#[derive(Debug, Deserialize)]
struct RawRule {
    blocks: Names,
    speed: Option<f32>,
    correct_for_drops: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Names {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolRule {
    blocks: Vec<bool>,
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

impl ToolRule {
    pub fn contains(&self, state: i32) -> bool {
        contains_id(&self.blocks, state_to_block(state).id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub rules: Vec<ToolRule>,
    pub default_mining_speed: f32,
    pub damage_per_block: i32,
    pub can_destroy_blocks_in_creative: bool,
}

struct ItemTables {
    game_version: String,
    server_jar_sha1: String,
    tools: Vec<Option<Tool>>,
}

static DATA: OnceLock<ItemTables> = OnceLock::new();

fn contains_id(set: &[bool], id: i32) -> bool {
    usize::try_from(id)
        .ok()
        .and_then(|index| set.get(index))
        .copied()
        .unwrap_or(false)
}

pub fn tag_ids(registry: &str, tag: &str) -> Option<&'static [i32]> {
    network_data()
        .tags
        .iter()
        .find(|group| group.registry == registry)?
        .tags
        .iter()
        .find(|entry| entry.name == tag)
        .map(|entry| entry.ids.as_slice())
}

fn resolve_blocks(item: &str, names: &Names) -> Vec<bool> {
    let mut set = vec![false; blocks_data().blocks.len()];
    let names = match names {
        Names::One(name) => std::slice::from_ref(name),
        Names::Many(names) => names.as_slice(),
    };
    for name in names {
        let ids = match name.strip_prefix('#') {
            Some(tag) => tag_ids(BLOCK_REGISTRY, tag)
                .unwrap_or_else(|| panic!("items.json: {item}, tag de bloc inconnu {tag}"))
                .to_vec(),
            None => vec![
                block_id_of_name(name)
                    .unwrap_or_else(|| panic!("items.json: {item}, bloc inconnu {name}")),
            ],
        };
        for id in ids {
            set[id as usize] = true;
        }
    }
    set
}

fn build_tool(item: &str, raw: &RawTool) -> Tool {
    Tool {
        rules: raw
            .rules
            .iter()
            .map(|rule| ToolRule {
                blocks: resolve_blocks(item, &rule.blocks),
                speed: rule.speed,
                correct_for_drops: rule.correct_for_drops,
            })
            .collect(),
        default_mining_speed: raw.default_mining_speed,
        damage_per_block: raw.damage_per_block,
        can_destroy_blocks_in_creative: raw.can_destroy_blocks_in_creative,
    }
}

fn data() -> &'static ItemTables {
    DATA.get_or_init(|| {
        let raw: RawData = serde_json::from_str(include_str!("../data/26.3/items.json"))
            .expect("embedded 26.3/items.json is valid");
        let mut tools = vec![None; blocks_data().item_ids.len()];
        for (name, item) in &raw.items {
            let id = item_id_of_name(name)
                .and_then(|id| usize::try_from(id).ok())
                .filter(|&id| id < tools.len())
                .unwrap_or_else(|| panic!("items.json: objet inconnu {name}"));
            tools[id] = item.tool.as_ref().map(|tool| build_tool(name, tool));
        }
        ItemTables {
            game_version: raw.game_version,
            server_jar_sha1: raw.server_jar_sha1,
            tools,
        }
    })
}

pub fn item_tables_game_version() -> &'static str {
    data().game_version.as_str()
}

pub fn item_tables_sha1() -> &'static str {
    data().server_jar_sha1.as_str()
}

pub fn tool_of(item: i32) -> Option<&'static Tool> {
    let index = usize::try_from(item).ok()?;
    data().tools.get(index)?.as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::default_state_of_name;

    fn item(name: &str) -> i32 {
        item_id_of_name(name).unwrap()
    }

    fn state(name: &str) -> i32 {
        default_state_of_name(name).unwrap()
    }

    #[test]
    fn metadata_cible_26_3() {
        assert_eq!(item_tables_game_version(), "26.3");
        assert_eq!(
            item_tables_sha1(),
            "33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c"
        );
        assert_eq!(data().tools.len(), 1658);
    }

    #[test]
    fn wooden_pickaxe_rules() {
        let id = item("minecraft:wooden_pickaxe");
        let tool = tool_of(id).unwrap();
        assert_eq!(tool.damage_per_block, 1);
        assert_eq!(tool.default_mining_speed, 1.0);
        assert!(tool.can_destroy_blocks_in_creative);
        assert_eq!(tool.rules.len(), 2);

        let refused = &tool.rules[0];
        assert_eq!(
            (refused.speed, refused.correct_for_drops),
            (None, Some(false))
        );
        assert!(refused.contains(state("minecraft:iron_ore")));
        assert!(!refused.contains(state("minecraft:stone")));

        let mined = &tool.rules[1];
        assert_eq!(
            (mined.speed, mined.correct_for_drops),
            (Some(2.0), Some(true))
        );
        assert!(mined.contains(state("minecraft:stone")));
        assert!(!mined.contains(state("minecraft:dirt")));
    }

    #[test]
    fn swords_cost_two_and_never_break_in_creative() {
        let tool = tool_of(item("minecraft:iron_sword")).unwrap();
        assert_eq!(tool.damage_per_block, 2);
        assert!(!tool.can_destroy_blocks_in_creative);
        let cobweb = state("minecraft:cobweb");
        let rule = tool
            .rules
            .iter()
            .find(|rule| rule.contains(cobweb))
            .unwrap();
        assert_eq!(rule.speed, Some(15.0));
        let refused: Vec<&str> = blocks_data()
            .item_ids
            .iter()
            .filter(|&(_, &id)| {
                tool_of(id).is_some_and(|tool| !tool.can_destroy_blocks_in_creative)
            })
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(refused.len(), 9, "sept epees, la masse et le trident");
    }

    #[test]
    fn tools_are_counted() {
        let ids: Vec<i32> = blocks_data().item_ids.values().copied().collect();
        assert_eq!(ids.iter().filter(|&&id| tool_of(id).is_some()).count(), 38);
    }

    #[test]
    fn other_items_are_not_tools() {
        for id in [item("minecraft:stone"), -1, i32::MAX] {
            assert_eq!(tool_of(id), None);
        }
    }

    #[test]
    fn unknown_tags_are_none() {
        assert!(tag_ids(BLOCK_REGISTRY, "minecraft:mineable/axe").is_some());
        assert!(tag_ids(ITEM_REGISTRY, "minecraft:pickaxes").is_some());
        assert_eq!(tag_ids(BLOCK_REGISTRY, "minecraft:absent"), None);
        assert_eq!(tag_ids("minecraft:absent", "minecraft:pickaxes"), None);
    }
}
