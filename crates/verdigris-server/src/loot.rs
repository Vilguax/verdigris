use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

use serde_json::{Map, Value};
use verdigris_protocol::{
    AIR_STATE, BLOCK_REGISTRY, ITEM_REGISTRY, ItemStack, LootData, block_id_of_name,
    block_loot_key, block_of_state, blocks_data, item_id_of_name, loot_data, max_stack_size,
    property_of, tag_ids,
};
use verdigris_worldgen::xoroshiro::Xoroshiro;

use crate::mining::has_correct_tool;

const SILK_TOUCH_PREDICATE: &str = "minecraft:enchantments";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LootError {
    UnknownType {
        table: String,
        family: &'static str,
        kind: String,
    },
    Malformed {
        table: String,
        detail: String,
    },
}

impl fmt::Display for LootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LootError::UnknownType {
                table,
                family,
                kind,
            } => write!(f, "table de butin {table}: {family} {kind} non géré"),
            LootError::Malformed { table, detail } => {
                write!(f, "table de butin {table}: {detail}")
            }
        }
    }
}

impl std::error::Error for LootError {}

#[derive(Debug, Clone, PartialEq)]
enum Number {
    Constant(f32),
    Uniform(i32, i32),
    Binomial(i32, f32),
}

impl Number {
    fn roll(&self, rng: &mut Xoroshiro) -> i32 {
        match *self {
            Number::Constant(value) => value.round() as i32,
            Number::Uniform(min, max) => min + rng.next_int_bounded(max - min + 1),
            Number::Binomial(tries, chance) => successes(tries, chance, rng),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct BlockTest {
    blocks: Vec<i32>,
    properties: Vec<(String, String)>,
}

impl BlockTest {
    fn matches(&self, state: i32) -> bool {
        self.blocks.contains(&block_of_state(state))
            && self
                .properties
                .iter()
                .all(|(name, value)| property_of(state, name) == Some(value.as_str()))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Condition {
    Always,
    Never,
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
    Chance(f32),
    State(BlockTest),
    Above(i32, BlockTest),
    Tool(Vec<i32>),
}

#[derive(Debug, Clone, PartialEq)]
enum Effect {
    Keep,
    SetCount(Number),
    AddCount(Number),
    ExtraTries(i32, f32),
    Limit(i32, i32),
}

#[derive(Debug, Clone, PartialEq)]
struct Modifier {
    condition: Condition,
    effect: Effect,
}

#[derive(Debug, Clone, PartialEq)]
enum EntryKind {
    Item(i32),
    Alternatives(Vec<Entry>),
    Dynamic,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    condition: Condition,
    kind: EntryKind,
    modifiers: Vec<Modifier>,
}

#[derive(Debug, Clone, PartialEq)]
struct Pool {
    condition: Condition,
    rolls: Number,
    entry: Entry,
    modifiers: Vec<Modifier>,
}

#[derive(Debug, Clone, PartialEq)]
struct LootTable {
    pools: Vec<Pool>,
    modifiers: Vec<Modifier>,
}

struct LootContext<'a> {
    state: i32,
    tool: Option<i32>,
    above: &'a dyn Fn(i32) -> i32,
}

fn successes(tries: i32, chance: f32, rng: &mut Xoroshiro) -> i32 {
    (0..tries).filter(|_| rng.next_float() < chance).count() as i32
}

impl Condition {
    fn test(&self, context: &LootContext<'_>, rng: &mut Xoroshiro) -> bool {
        match self {
            Condition::Always => true,
            Condition::Never => false,
            Condition::All(terms) => terms.iter().all(|term| term.test(context, rng)),
            Condition::Any(terms) => terms.iter().any(|term| term.test(context, rng)),
            Condition::Not(term) => !term.test(context, rng),
            Condition::Chance(chance) => rng.next_float() < *chance,
            Condition::State(test) => test.matches(context.state),
            Condition::Above(offset, test) => test.matches((context.above)(*offset)),
            Condition::Tool(items) => context.tool.is_some_and(|tool| items.contains(&tool)),
        }
    }
}

fn apply(
    modifiers: &[Modifier],
    count: i32,
    context: &LootContext<'_>,
    rng: &mut Xoroshiro,
) -> i32 {
    modifiers.iter().fold(count, |count, modifier| {
        if !modifier.condition.test(context, rng) {
            return count;
        }
        let count = match &modifier.effect {
            Effect::Keep => count,
            Effect::SetCount(number) => number.roll(rng),
            Effect::AddCount(number) => count + number.roll(rng),
            Effect::ExtraTries(tries, chance) => count + successes(*tries, *chance, rng),
            Effect::Limit(min, max) => count.clamp(*min, *max),
        };
        count.max(0)
    })
}

impl Entry {
    fn select(&self, context: &LootContext<'_>, rng: &mut Xoroshiro) -> Option<&Entry> {
        if !self.condition.test(context, rng) {
            return None;
        }
        match &self.kind {
            EntryKind::Alternatives(children) => {
                children.iter().find_map(|child| child.select(context, rng))
            }
            EntryKind::Item(_) | EntryKind::Dynamic => Some(self),
        }
    }
}

impl LootTable {
    fn roll(&self, context: &LootContext<'_>, rng: &mut Xoroshiro, drops: &mut Vec<(i32, i32)>) {
        for pool in &self.pools {
            if !pool.condition.test(context, rng) {
                continue;
            }
            for _ in 0..pool.rolls.roll(rng) {
                let Some(entry) = pool.entry.select(context, rng) else {
                    continue;
                };
                let EntryKind::Item(item) = entry.kind else {
                    continue;
                };
                let count = apply(&entry.modifiers, 1, context, rng);
                let count = apply(&pool.modifiers, count, context, rng);
                let count = apply(&self.modifiers, count, context, rng);
                if count <= 0 {
                    continue;
                }
                match drops.iter_mut().find(|(other, _)| *other == item) {
                    Some((_, total)) => *total += count,
                    None => drops.push((item, count)),
                }
            }
        }
    }
}

struct Compiler<'a> {
    table: &'a str,
    predicates: &'a BTreeMap<String, Value>,
}

type Compiled<T> = Result<T, LootError>;

impl Compiler<'_> {
    fn malformed<T>(&self, detail: impl Into<String>) -> Compiled<T> {
        Err(LootError::Malformed {
            table: self.table.to_owned(),
            detail: detail.into(),
        })
    }

    fn unknown<T>(&self, family: &'static str, kind: &str) -> Compiled<T> {
        Err(LootError::UnknownType {
            table: self.table.to_owned(),
            family,
            kind: kind.to_owned(),
        })
    }

    fn object<'v>(&self, value: &'v Value, fields: &[&str]) -> Compiled<&'v Map<String, Value>> {
        let Some(object) = value.as_object() else {
            return self.malformed(format!("objet attendu, reçu {value}"));
        };
        match object.keys().find(|key| !fields.contains(&key.as_str())) {
            Some(key) => self.malformed(format!("champ {key} non géré dans {value}")),
            None => Ok(object),
        }
    }

    fn field<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v Value> {
        match value.get(name) {
            Some(field) => Ok(field),
            None => self.malformed(format!("champ {name} absent de {value}")),
        }
    }

    fn text<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v str> {
        match self.field(value, name)?.as_str() {
            Some(text) => Ok(text),
            None => self.malformed(format!("champ {name} : texte attendu dans {value}")),
        }
    }

    fn list<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v [Value]> {
        match self.field(value, name)?.as_array() {
            Some(list) => Ok(list),
            None => self.malformed(format!("champ {name} : liste attendue dans {value}")),
        }
    }

    fn float(&self, value: &Value) -> Compiled<f32> {
        match value.as_f64() {
            Some(number) => Ok(number as f32),
            None => self.malformed(format!("nombre attendu, reçu {value}")),
        }
    }

    fn int(&self, value: &Value) -> Compiled<i32> {
        match value.as_i64().and_then(|number| i32::try_from(number).ok()) {
            Some(number) => Ok(number),
            None => self.malformed(format!("entier attendu, reçu {value}")),
        }
    }

    fn number(&self, value: &Value) -> Compiled<Number> {
        if value.is_number() {
            return Ok(Number::Constant(self.float(value)?));
        }
        match self.text(value, "type")? {
            "minecraft:uniform" => {
                self.object(value, &["type", "min", "max"])?;
                let min = self.int(self.field(value, "min")?)?;
                let max = self.int(self.field(value, "max")?)?;
                if min > max {
                    return self.malformed(format!("bornes inversées dans {value}"));
                }
                Ok(Number::Uniform(min, max))
            }
            "minecraft:binomial" => {
                self.object(value, &["type", "n", "p"])?;
                Ok(Number::Binomial(
                    self.int(self.field(value, "n")?)?,
                    self.float(self.field(value, "p")?)?,
                ))
            }
            kind => self.unknown("nombre", kind),
        }
    }

    fn ids(
        &self,
        value: &Value,
        registry: &str,
        id_of: impl Fn(&str) -> Option<i32>,
    ) -> Compiled<Vec<i32>> {
        let names = match value {
            Value::Array(names) => names.as_slice(),
            name => std::slice::from_ref(name),
        };
        let mut ids = Vec::new();
        for name in names {
            let text = name.as_str().unwrap_or_default();
            let found = match text.strip_prefix('#') {
                Some(tag) => tag_ids(registry, tag).map(<[i32]>::to_vec),
                None => id_of(text).map(|id| vec![id]),
            };
            match found {
                Some(found) => ids.extend(found),
                None => return self.malformed(format!("{name} inconnu dans {registry}")),
            }
        }
        Ok(ids)
    }

    fn block_test(&self, value: &Value, fields: &[&str]) -> Compiled<BlockTest> {
        self.object(value, fields)?;
        let blocks = self.ids(
            self.field(value, "blocks")?,
            BLOCK_REGISTRY,
            block_id_of_name,
        )?;
        let mut properties = Vec::new();
        if let Some(state) = value.get("state") {
            let Some(state) = state.as_object() else {
                return self.malformed(format!("état attendu dans {value}"));
            };
            for (name, expected) in state {
                let Some(expected) = expected.as_str() else {
                    return self.malformed(format!("valeur exacte attendue pour {name}"));
                };
                properties.push((name.clone(), expected.to_owned()));
            }
        }
        Ok(BlockTest { blocks, properties })
    }

    fn tool_test(&self, predicate: &Value) -> Compiled<Condition> {
        let fields = self.object(predicate, &["items", "predicates"])?;
        if let Some(components) = fields.get("predicates") {
            self.object(components, &[SILK_TOUCH_PREDICATE])?;
            for wanted in self.list(components, SILK_TOUCH_PREDICATE)? {
                let levels = self.field(wanted, "levels")?;
                if self.int(self.field(levels, "min")?)? < 1 {
                    return self.malformed(format!("niveau nul accepté par {wanted}"));
                }
            }
            return Ok(Condition::Never);
        }
        let items = self.ids(
            self.field(predicate, "items")?,
            ITEM_REGISTRY,
            item_id_of_name,
        )?;
        Ok(Condition::Tool(items))
    }

    fn terms(&self, value: &Value) -> Compiled<Vec<Condition>> {
        self.object(value, &["type", "terms"])?;
        self.list(value, "terms")?
            .iter()
            .map(|term| self.condition(term))
            .collect()
    }

    fn condition(&self, value: &Value) -> Compiled<Condition> {
        if let Some(name) = value.as_str() {
            return match self.predicates.get(name) {
                Some(predicate) => self.condition(predicate),
                None => self.unknown("prédicat", name),
            };
        }
        match self.text(value, "type")? {
            "minecraft:survives_explosion" => {
                self.object(value, &["type"])?;
                Ok(Condition::Always)
            }
            "minecraft:entity_properties" => {
                self.object(value, &["type", "entity", "predicate"])?;
                self.object(self.field(value, "predicate")?, &[])?;
                match self.text(value, "entity")? {
                    "this" => Ok(Condition::Always),
                    entity => self.unknown("entité", entity),
                }
            }
            "minecraft:all_of" => Ok(Condition::All(self.terms(value)?)),
            "minecraft:any_of" => Ok(Condition::Any(self.terms(value)?)),
            "minecraft:inverted" => {
                self.object(value, &["type", "term"])?;
                let term = self.condition(self.field(value, "term")?)?;
                Ok(Condition::Not(Box::new(term)))
            }
            "minecraft:random_chance" => {
                self.object(value, &["type", "chance"])?;
                Ok(Condition::Chance(self.float(self.field(value, "chance")?)?))
            }
            "minecraft:table_bonus" => {
                self.object(value, &["type", "enchantment", "chances"])?;
                match self.list(value, "chances")?.first() {
                    Some(chance) => Ok(Condition::Chance(self.float(chance)?)),
                    None => self.malformed(format!("aucune chance dans {value}")),
                }
            }
            "minecraft:match_block" => Ok(Condition::State(
                self.block_test(value, &["type", "blocks", "state"])?,
            )),
            "minecraft:location_check" => {
                self.object(value, &["type", "offsetY", "predicate"])?;
                let predicate = self.field(value, "predicate")?;
                self.object(predicate, &["block"])?;
                let block =
                    self.block_test(self.field(predicate, "block")?, &["blocks", "state"])?;
                let offset = self.int(self.field(value, "offsetY")?)?;
                Ok(Condition::Above(offset, block))
            }
            "minecraft:match_tool" => {
                self.object(value, &["type", "predicate"])?;
                self.tool_test(self.field(value, "predicate")?)
            }
            kind => self.unknown("condition", kind),
        }
    }

    fn condition_of(&self, value: &Value) -> Compiled<Condition> {
        value
            .get("condition")
            .map_or(Ok(Condition::Always), |condition| self.condition(condition))
    }

    fn bonus(&self, value: &Value) -> Compiled<Effect> {
        self.object(
            value,
            &["type", "condition", "enchantment", "formula", "parameters"],
        )?;
        match self.text(value, "formula")? {
            "minecraft:ore_drops" => Ok(Effect::Keep),
            "minecraft:uniform_bonus_count" => Ok(Effect::AddCount(Number::Uniform(0, 0))),
            "minecraft:binomial_with_bonus_count" => {
                let parameters = self.field(value, "parameters")?;
                self.object(parameters, &["extra", "probability"])?;
                Ok(Effect::ExtraTries(
                    self.int(self.field(parameters, "extra")?)?,
                    self.float(self.field(parameters, "probability")?)?,
                ))
            }
            formula => self.unknown("formule", formula),
        }
    }

    fn effect(&self, value: &Value) -> Compiled<Effect> {
        match self.text(value, "type")? {
            "minecraft:set_count" => {
                self.object(value, &["type", "condition", "count", "add"])?;
                let count = self.number(self.field(value, "count")?)?;
                match value.get("add") {
                    None | Some(Value::Bool(false)) => Ok(Effect::SetCount(count)),
                    Some(Value::Bool(true)) => Ok(Effect::AddCount(count)),
                    Some(add) => self.malformed(format!("add : booléen attendu, reçu {add}")),
                }
            }
            "minecraft:limit_count" => {
                self.object(value, &["type", "condition", "limit"])?;
                let limit = self.field(value, "limit")?;
                self.object(limit, &["min", "max"])?;
                let min = limit.get("min").map_or(Ok(i32::MIN), |min| self.int(min))?;
                let max = limit.get("max").map_or(Ok(i32::MAX), |max| self.int(max))?;
                if min > max {
                    return self.malformed(format!("bornes inversées dans {value}"));
                }
                Ok(Effect::Limit(min, max))
            }
            "minecraft:apply_bonus" => self.bonus(value),
            "minecraft:explosion_decay" | "minecraft:copy_components" | "minecraft:copy_state" => {
                Ok(Effect::Keep)
            }
            kind => self.unknown("fonction", kind),
        }
    }

    fn modifiers_of(&self, value: &Value) -> Compiled<Vec<Modifier>> {
        let modifiers = match value.get("modifier") {
            None => &[],
            Some(Value::Array(modifiers)) => modifiers.as_slice(),
            Some(modifier) => std::slice::from_ref(modifier),
        };
        modifiers
            .iter()
            .map(|modifier| {
                Ok(Modifier {
                    condition: self.condition_of(modifier)?,
                    effect: self.effect(modifier)?,
                })
            })
            .collect()
    }

    fn entry(&self, value: &Value) -> Compiled<Entry> {
        let kind = match self.text(value, "type")? {
            "minecraft:item" => {
                self.object(value, &["type", "condition", "modifier", "name"])?;
                let name = self.text(value, "name")?;
                match item_id_of_name(name) {
                    Some(item) => EntryKind::Item(item),
                    None => return self.malformed(format!("objet inconnu {name}")),
                }
            }
            "minecraft:alternatives" => {
                self.object(value, &["type", "condition", "children"])?;
                let children = self.list(value, "children")?;
                EntryKind::Alternatives(
                    children
                        .iter()
                        .map(|child| self.entry(child))
                        .collect::<Compiled<_>>()?,
                )
            }
            "minecraft:dynamic" => {
                self.object(value, &["type", "condition", "name"])?;
                EntryKind::Dynamic
            }
            kind => return self.unknown("entrée", kind),
        };
        Ok(Entry {
            condition: self.condition_of(value)?,
            kind,
            modifiers: self.modifiers_of(value)?,
        })
    }

    fn pool(&self, value: &Value) -> Compiled<Pool> {
        self.object(value, &["condition", "entries", "modifier", "rolls"])?;
        let entry = match self.list(value, "entries")? {
            [entry] => self.entry(entry)?,
            entries => {
                return self.malformed(format!("{} entrées pondérées non gérées", entries.len()));
            }
        };
        Ok(Pool {
            condition: self.condition_of(value)?,
            rolls: self.number(self.field(value, "rolls")?)?,
            entry,
            modifiers: self.modifiers_of(value)?,
        })
    }

    fn table(&self, value: &Value) -> Compiled<LootTable> {
        self.object(value, &["type", "modifier", "pools", "random_sequence"])?;
        match self.text(value, "type")? {
            "minecraft:block" => {}
            kind => return self.unknown("contexte", kind),
        }
        let pools = match value.get("pools") {
            Some(_) => self.list(value, "pools")?,
            None => &[],
        };
        Ok(LootTable {
            pools: pools
                .iter()
                .map(|pool| self.pool(pool))
                .collect::<Compiled<_>>()?,
            modifiers: self.modifiers_of(value)?,
        })
    }
}

pub struct BlockLoot {
    by_block: Vec<Option<LootTable>>,
}

impl BlockLoot {
    fn compile(data: &LootData) -> Compiled<BlockLoot> {
        let blocks = &blocks_data().blocks;
        let mut by_block = vec![None; blocks.len()];
        for block in blocks {
            let Some(key) = block_loot_key(&block.name) else {
                continue;
            };
            let compiler = Compiler {
                table: &key,
                predicates: &data.predicates,
            };
            let Some(source) = data.tables.get(&key) else {
                return compiler.malformed("table absente");
            };
            by_block[block.id as usize] = Some(compiler.table(source)?);
        }
        Ok(BlockLoot { by_block })
    }

    fn roll(&self, context: &LootContext<'_>, rng: &mut Xoroshiro, drops: &mut Vec<(i32, i32)>) {
        let table = usize::try_from(block_of_state(context.state))
            .ok()
            .and_then(|id| self.by_block.get(id))
            .and_then(Option::as_ref);
        if let Some(table) = table {
            table.roll(context, rng, drops);
        }
    }
}

pub fn block_loot() -> Result<&'static BlockLoot, LootError> {
    static LOOT: OnceLock<Result<BlockLoot, LootError>> = OnceLock::new();
    LOOT.get_or_init(|| BlockLoot::compile(loot_data()))
        .as_ref()
        .map_err(LootError::clone)
}

fn into_stacks(drops: Vec<(i32, i32)>) -> Vec<ItemStack> {
    let mut stacks = Vec::new();
    for (item, mut left) in drops {
        let limit = i32::from(max_stack_size(item)).max(1);
        while left > 0 {
            let count = left.min(limit);
            stacks.push(ItemStack::new(item, count));
            left -= count;
        }
    }
    stacks
}

pub fn block_drops(
    loot: &BlockLoot,
    state: i32,
    twin: Option<i32>,
    tool: Option<i32>,
    above: &dyn Fn(i32) -> i32,
    rng: &mut Xoroshiro,
) -> Vec<ItemStack> {
    if !has_correct_tool(state, tool) {
        return Vec::new();
    }
    let mut drops = Vec::new();
    loot.roll(&LootContext { state, tool, above }, rng, &mut drops);
    if let Some(state) = twin {
        let alone = LootContext {
            state,
            tool: None,
            above: &|_| i32::from(AIR_STATE),
        };
        loot.roll(&alone, rng, &mut drops);
    }
    into_stacks(drops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use verdigris_protocol::{BLOCK_LOOT_FOLDER, default_state_of_name, state_with};

    const DRAWS: i32 = 10_000;
    const ORACLE_ROLLS: i32 = 500;
    const ORACLE_SEED: i64 = 26;
    const AIR: i32 = AIR_STATE as i32;

    fn loot() -> &'static BlockLoot {
        block_loot().unwrap()
    }

    fn item(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn state(name: &str, properties: &[(&str, &str)]) -> i32 {
        let block = block_id_of_name(&format!("minecraft:{name}")).unwrap();
        state_with(block, properties).unwrap()
    }

    fn named(stacks: &[ItemStack]) -> Vec<(&'static str, i32)> {
        stacks
            .iter()
            .map(|stack| match stack {
                ItemStack::Item { item, count, .. } => {
                    let name = blocks_data()
                        .item_ids
                        .iter()
                        .find(|&(_, id)| id == item)
                        .map(|(name, _)| name.trim_start_matches("minecraft:"))
                        .unwrap();
                    (name, *count)
                }
                ItemStack::Empty => panic!("pile vide lachee"),
            })
            .collect()
    }

    fn broken(state: i32, twin: Option<i32>, tool: Option<&str>) -> Vec<(&'static str, i32)> {
        let mut rng = Xoroshiro::from_seed(1);
        let above = |_| twin.unwrap_or(AIR);
        named(&block_drops(
            loot(),
            state,
            twin,
            tool.map(item),
            &above,
            &mut rng,
        ))
    }

    fn compile_error(table: Value) -> LootError {
        let mut data = loot_data().clone();
        data.tables.insert("blocks/stone".to_owned(), table);
        match BlockLoot::compile(&data) {
            Ok(_) => panic!("table acceptee"),
            Err(err) => err,
        }
    }

    #[test]
    fn every_block_table_compiles() {
        let compiled = loot().by_block.iter().flatten().count();
        assert_eq!(compiled, 1286 - 22);
        let inventory = &loot_data().inventory[BLOCK_LOOT_FOLDER];
        assert_eq!(inventory["tables"]["minecraft:block"], 1201);
    }

    #[test]
    fn every_block_matches_the_vanilla_oracle() {
        let oracle = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-minage/butin.tsv"
        ));
        let tools = [None, Some(item("shears")), Some(item("iron_pickaxe"))];
        let roll = |state: i32, tool: Option<i32>, rolls: i32| {
            let mut rng = Xoroshiro::from_seed(ORACLE_SEED);
            let mut seen: BTreeMap<i32, (i32, i32)> = BTreeMap::new();
            for _ in 0..rolls {
                let mut drops = Vec::new();
                let context = LootContext {
                    state,
                    tool,
                    above: &|_| AIR,
                };
                loot().roll(&context, &mut rng, &mut drops);
                for (item, count) in drops {
                    let totals = seen.entry(item).or_default();
                    totals.0 += 1;
                    totals.1 += count;
                }
            }
            seen
        };
        let mut covered = 0;
        let mut skipped = Vec::new();
        for line in oracle.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let [block, used, first, last, drops] = fields[..] else {
                panic!("ligne illisible {line}");
            };
            if drops == "monde requis" {
                skipped.push(block);
                continue;
            }
            let first: i32 = first.parse().unwrap();
            let last: i32 = last.parse().unwrap();
            let expected: BTreeMap<i32, (i32, i32)> = drops
                .split(',')
                .filter(|drop| !drop.is_empty())
                .map(|drop| {
                    let parts: Vec<&str> = drop.split(' ').collect();
                    let totals = (parts[1].parse().unwrap(), parts[2].parse().unwrap());
                    (item(parts[0]), totals)
                })
                .collect();
            for digit in used.chars() {
                let tool = tools[digit.to_digit(10).unwrap() as usize];
                assert_eq!(
                    roll(first, tool, ORACLE_ROLLS),
                    expected,
                    "{block} etat {first} outil {tool:?}"
                );
                let sample = roll(first, tool, 8);
                for state in first..=last {
                    assert_eq!(roll(state, tool, 8), sample, "{block} etat {state}");
                    covered += 1;
                }
            }
        }
        assert_eq!(skipped, ["tall_grass", "large_fern"]);
        let untabled = blocks_data()
            .blocks
            .iter()
            .filter(|block| loot().by_block[block.id as usize].is_none())
            .map(|block| block.state_count)
            .sum::<i32>();
        assert_eq!(covered, 3 * (blocks_data().state_count - untabled - 4));
    }

    #[test]
    fn drops_of_common_blocks() {
        let stone = state("stone", &[]);
        assert_eq!(
            broken(stone, None, Some("wooden_pickaxe")),
            [("cobblestone", 1)]
        );
        assert_eq!(broken(stone, None, None), []);
        assert_eq!(broken(stone, None, Some("iron_shovel")), []);

        let iron = state("iron_ore", &[]);
        assert_eq!(broken(iron, None, Some("stone_pickaxe")), [("raw_iron", 1)]);
        assert_eq!(broken(iron, None, Some("wooden_pickaxe")), []);

        let diamond = state("deepslate_diamond_ore", &[]);
        assert_eq!(
            broken(diamond, None, Some("iron_pickaxe")),
            [("diamond", 1)]
        );
        assert_eq!(broken(state("grass_block", &[]), None, None), [("dirt", 1)]);
        assert_eq!(broken(state("clay", &[]), None, None), [("clay_ball", 4)]);
        assert_eq!(broken(state("chest", &[]), None, None), [("chest", 1)]);
        assert_eq!(broken(state("wall_torch", &[]), None, None), [("torch", 1)]);
    }

    #[test]
    fn the_tool_changes_the_drops() {
        let cobweb = state("cobweb", &[]);
        assert_eq!(broken(cobweb, None, None), []);
        assert_eq!(broken(cobweb, None, Some("iron_sword")), [("string", 1)]);
        assert_eq!(broken(cobweb, None, Some("shears")), [("cobweb", 1)]);

        let snow = state("snow", &[("layers", "3")]);
        assert_eq!(broken(snow, None, None), []);
        assert_eq!(broken(snow, None, Some("wooden_shovel")), [("snowball", 3)]);
        assert_eq!(
            broken(state("oak_leaves", &[]), None, Some("shears")),
            [("oak_leaves", 1)]
        );
    }

    #[test]
    fn blocks_without_a_table_drop_nothing() {
        for name in ["air", "water", "fire", "bedrock"] {
            assert_eq!(broken(state(name, &[]), None, None), [], "{name}");
        }
    }

    #[test]
    fn a_pair_drops_once_whichever_half_is_broken() {
        for (block, property, halves, drop) in [
            ("oak_door", "half", ["lower", "upper"], "oak_door"),
            ("white_bed", "part", ["foot", "head"], "white_bed"),
            ("sunflower", "half", ["lower", "upper"], "sunflower"),
        ] {
            let first = state(block, &[(property, halves[0])]);
            let second = state(block, &[(property, halves[1])]);
            assert_eq!(broken(first, Some(second), None), [(drop, 1)], "{block}");
            assert_eq!(broken(second, Some(first), None), [(drop, 1)], "{block}");
        }
        let upper = state("oak_door", &[("half", "upper")]);
        assert_eq!(broken(upper, None, None), []);
    }

    #[test]
    fn tall_grass_reads_its_other_half() {
        let lower = state("tall_grass", &[("half", "lower")]);
        let upper = state("tall_grass", &[("half", "upper")]);
        assert_eq!(broken(lower, None, None), []);
        for (first, second) in [(lower, upper), (upper, lower)] {
            assert_eq!(
                broken(first, Some(second), Some("shears")),
                [("short_grass", 2)]
            );
            let mut rng = Xoroshiro::from_seed(7);
            let mut seeds = 0;
            for _ in 0..DRAWS {
                let stacks = block_drops(loot(), first, Some(second), None, &|_| second, &mut rng);
                for (name, count) in named(&stacks) {
                    assert_eq!((name, count), ("wheat_seeds", 1));
                    seeds += 1;
                }
            }
            assert!((1100..=1400).contains(&seeds), "{seeds} graines");
        }
    }

    #[test]
    fn location_check_uses_the_requested_offset() {
        let lower = state("tall_grass", &[("half", "lower")]);
        let upper = state("tall_grass", &[("half", "upper")]);
        let mut rng = Xoroshiro::from_seed(1);
        let shears = Some(item("shears"));
        let world = |dy| if dy == 1 { upper } else { AIR };
        assert_eq!(
            named(&block_drops(loot(), lower, None, shears, &world, &mut rng)),
            [("short_grass", 2)]
        );
        assert!(block_drops(loot(), upper, None, shears, &world, &mut rng).is_empty());
    }

    #[test]
    fn stacks_never_exceed_the_item_limit() {
        let pearl = item("ender_pearl");
        let stacks = into_stacks(vec![(pearl, 35), (item("stone"), 64)]);
        assert_eq!(
            named(&stacks),
            [
                ("ender_pearl", 16),
                ("ender_pearl", 16),
                ("ender_pearl", 3),
                ("stone", 64)
            ]
        );
    }

    #[test]
    fn unknown_types_are_named() {
        let entry = |entry: Value| json!({"type": "minecraft:block", "pools": [{"rolls": 1, "entries": [entry]}]});
        let stone = default_state_of_name("minecraft:stone").unwrap();
        assert_eq!(block_of_state(stone), 1);
        for (table, family, kind) in [
            (
                entry(json!({"type": "minecraft:group"})),
                "entrée",
                "minecraft:group",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "condition": {"type": "minecraft:weather_check"}})),
                "condition",
                "minecraft:weather_check",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "modifier": {"type": "minecraft:furnace_smelt"}})),
                "fonction",
                "minecraft:furnace_smelt",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "modifier": {"type": "minecraft:set_count", "count": {"type": "minecraft:score"}}})),
                "nombre",
                "minecraft:score",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "condition": "minecraft:absent"})),
                "prédicat",
                "minecraft:absent",
            ),
        ] {
            assert_eq!(
                compile_error(table),
                LootError::UnknownType {
                    table: "blocks/stone".to_owned(),
                    family,
                    kind: kind.to_owned()
                }
            );
        }
    }

    #[test]
    fn unexpected_fields_are_refused() {
        let table = json!({"type": "minecraft:block", "pools": [
            {"rolls": 1, "bonus_rolls": 1, "entries": []}
        ]});
        let message = compile_error(table).to_string();
        assert!(message.contains("blocks/stone"), "{message}");
        assert!(message.contains("bonus_rolls"), "{message}");
    }
}
