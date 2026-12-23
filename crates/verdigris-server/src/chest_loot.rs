use std::collections::BTreeMap;
use std::sync::OnceLock;

use tracing::error;
use verdigris_protocol::{
    AIR_STATE, CHEST_LOOT_FOLDER, ItemStack, LootData, LootSource, PendingLoot, loot_data,
};
use verdigris_worldgen::lcg::Lcg;

use crate::loot::{Compiler, Draw, LootContext, LootError, LootTable};
use crate::mining_gear::Tool;
use crate::teleport::seed_rng;

const CHEST_CONTEXT: &str = "minecraft:chest";

pub struct ChestLoot {
    tables: BTreeMap<String, LootTable>,
}

fn shuffle<T>(items: &mut [T], rng: &mut dyn Draw) {
    for last in (1..items.len()).rev() {
        items.swap(last, rng.below(last as i32 + 1) as usize);
    }
}

fn count_of(stack: &ItemStack) -> i32 {
    match stack {
        ItemStack::Item { count, .. } => *count,
        ItemStack::Empty => 0,
    }
}

fn halves(stack: ItemStack, rng: &mut dyn Draw) -> [ItemStack; 2] {
    let ItemStack::Item {
        item,
        count,
        components,
    } = stack
    else {
        return [ItemStack::Empty, ItemStack::Empty];
    };
    let taken = rng.between(1, count / 2);
    [count - taken, taken].map(|count| ItemStack::with_components(item, count, components.clone()))
}

fn spread(stacks: Vec<ItemStack>, room: usize, rng: &mut dyn Draw) -> Vec<ItemStack> {
    let (mut splittable, mut settled): (Vec<_>, Vec<_>) =
        stacks.into_iter().partition(|stack| count_of(stack) > 1);
    while !splittable.is_empty() && settled.len() + splittable.len() < room {
        let picked = splittable.remove(rng.between(0, splittable.len() as i32 - 1) as usize);
        for half in halves(picked, rng) {
            if count_of(&half) > 1 && rng.coin() {
                splittable.push(half);
            } else {
                settled.push(half);
            }
        }
    }
    settled.append(&mut splittable);
    shuffle(&mut settled, rng);
    settled
}

impl ChestLoot {
    fn compile(data: &LootData) -> Result<ChestLoot, LootError> {
        let folder = format!("{CHEST_LOOT_FOLDER}/");
        let mut tables = BTreeMap::new();
        for (key, source) in &data.tables {
            if !key.starts_with(&folder) {
                continue;
            }
            let compiler = Compiler {
                table: key,
                context: CHEST_CONTEXT,
                data,
                nested: 0,
            };
            tables.insert(format!("minecraft:{key}"), compiler.table(source)?);
        }
        Ok(ChestLoot { tables })
    }

    fn draw(&self, pending: &PendingLoot, biome: i32, slots: &mut [ItemStack]) -> bool {
        let Some(table) = self.tables.get(&pending.table) else {
            return false;
        };
        let seed = match pending.seed {
            0 => seed_rng() as i64,
            seed => seed,
        };
        let mut rng = Lcg::from_seed(seed);
        let context = LootContext {
            state: i32::from(AIR_STATE),
            tool: &Tool::default(),
            above: &|_| i32::from(AIR_STATE),
            biome: Some(biome),
            carried: None,
            blast: None,
            slain: None,
        };
        let mut stacks = Vec::new();
        table.roll(&context, &mut rng, &mut |loot, _| {
            stacks.extend(loot.into_stacks());
        });
        let mut free: Vec<usize> = (0..slots.len())
            .filter(|&index| slots[index] == ItemStack::Empty)
            .collect();
        shuffle(&mut free, &mut rng);
        for stack in spread(stacks, free.len(), &mut rng) {
            let Some(index) = free.pop() else {
                break;
            };
            slots[index] = stack;
        }
        true
    }
}

impl LootSource for ChestLoot {
    fn fill(&self, loot: &PendingLoot, biome: u16, slots: &mut [ItemStack]) {
        if !self.draw(loot, i32::from(biome), slots) {
            error!(table = %loot.table, "table de butin inconnue, contenant laissé vide");
        }
    }
}

pub fn chest_loot() -> Result<&'static ChestLoot, LootError> {
    static LOOT: OnceLock<Result<ChestLoot, LootError>> = OnceLock::new();
    LOOT.get_or_init(|| ChestLoot::compile(loot_data()))
        .as_ref()
        .map_err(LootError::clone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};
    use verdigris_protocol::component_nbt::components_to_nbt;
    use verdigris_protocol::nbtfile::Tag;
    use verdigris_protocol::{item_id_of_name, item_name_of_id, network_data};

    const SLOTS: usize = 27;

    fn json_of(tag: &Tag) -> Value {
        if let Some(fields) = tag.as_compound() {
            let fields = fields.iter();
            return fields
                .map(|(name, tag)| (name.to_text().unwrap(), json_of(tag)))
                .collect::<Map<_, _>>()
                .into();
        }
        if let Some(items) = tag.as_list() {
            return items.iter().map(json_of).collect();
        }
        match tag.as_text() {
            Some(text) => text.into(),
            None => tag.as_i32().unwrap().into(),
        }
    }

    fn shown(slots: &[ItemStack]) -> Value {
        let filled = slots.iter().enumerate().filter_map(|(index, stack)| {
            let ItemStack::Item {
                item,
                count,
                components,
            } = stack
            else {
                return None;
            };
            let name = item_name_of_id(*item).unwrap();
            let mut fields = vec![json!(index), json!(name.trim_start_matches("minecraft:"))];
            fields.push(json!(count));
            if !components.is_empty() {
                fields.push(json_of(&Tag::Compound(components_to_nbt(components).0)));
            }
            Some(Value::Array(fields))
        });
        filled.collect()
    }

    fn biome(name: &str) -> i32 {
        let biomes = network_data().registry("minecraft:worldgen/biome").unwrap();
        biomes.entry_id(name).unwrap()
    }

    fn drawn(table: &str, seed: i64, biome: i32, slots: &mut [ItemStack]) {
        let pending = PendingLoot {
            table: format!("minecraft:{table}"),
            seed,
        };
        assert!(chest_loot().unwrap().draw(&pending, biome, slots));
    }

    #[test]
    fn every_chest_matches_the_vanilla_oracle() {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-coffres/coffres.json"
        ));
        let oracle: Value = serde_json::from_str(text).unwrap();
        let tables = oracle["tables"].as_array().unwrap();
        assert_eq!(tables.len(), chest_loot().unwrap().tables.len());
        let mut wrong = Vec::new();
        for case in oracle["cases"].as_array().unwrap() {
            let table = tables[case[0].as_u64().unwrap() as usize].as_str().unwrap();
            let seed = case[1].as_i64().unwrap();
            let here = biome(case[3].as_str().unwrap_or("minecraft:plains"));
            let mut slots = [const { ItemStack::Empty }; SLOTS];
            drawn(table, seed, here, &mut slots);
            if shown(&slots) != case[2] {
                wrong.push(format!(
                    "{table} {seed}: {} au lieu de {}",
                    shown(&slots),
                    case[2]
                ));
            }
        }
        let first = wrong.first().map_or("", String::as_str);
        assert!(wrong.is_empty(), "{} coffres faux, {first}", wrong.len());
    }

    #[test]
    fn occupied_slots_are_kept_and_the_overflow_is_dropped() {
        let stone = ItemStack::new(item_id_of_name("minecraft:stone").unwrap(), 5);
        let mut slots = vec![stone.clone(); SLOTS];
        slots[3] = ItemStack::Empty;
        slots[20] = ItemStack::Empty;
        drawn(
            "chests/simple_dungeon",
            42,
            biome("minecraft:plains"),
            &mut slots,
        );
        assert!(!slots.contains(&ItemStack::Empty));
        let kept = slots.iter().filter(|slot| **slot == stone).count();
        assert_eq!(kept, SLOTS - 2);
    }

    #[test]
    fn a_missing_seed_is_drawn_and_an_unknown_table_is_refused() {
        let mut slots = [const { ItemStack::Empty }; SLOTS];
        drawn(
            "chests/simple_dungeon",
            0,
            biome("minecraft:plains"),
            &mut slots,
        );
        assert!(slots.iter().any(|slot| *slot != ItemStack::Empty));
        let unknown = PendingLoot {
            table: "minecraft:chests/absent".to_owned(),
            seed: 1,
        };
        assert!(!chest_loot().unwrap().draw(&unknown, 0, &mut slots));
    }
}
