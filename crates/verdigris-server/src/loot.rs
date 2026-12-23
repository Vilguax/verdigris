use std::fmt;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use verdigris_protocol::carriers::{pot_sherds, state_onto_item};
use verdigris_protocol::{
    BLOCK_REGISTRY, FurnaceKind, ITEM_REGISTRY, ItemComponents, ItemStack, LootData,
    block_id_of_name, block_loot_key, block_of_state, blocks_data, component_type_id,
    item_id_of_name, loot_data, network_data, property_of, tag_ids,
};
use verdigris_worldgen::lcg::Lcg;
use verdigris_worldgen::xoroshiro::Xoroshiro;

use crate::enchants::Enchant;
use crate::loot_creature::{CreatureTest, Luck, Slain, Surplus};
use crate::loot_items::{ItemEffect, Loot};
use crate::mining::has_correct_tool;
use crate::mining_gear::Tool;

const ENCHANTMENTS_PREDICATE: &str = "minecraft:enchantments";
const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const BLOCK_CONTEXT: &str = "minecraft:block";
const BLOCK_ENTITY_SOURCE: &str = "block_entity";
const SHERDS: &str = "minecraft:sherds";
const MAX_NESTED_TABLES: usize = 8;

pub(crate) trait Draw {
    fn below(&mut self, bound: i32) -> i32;
    fn unit(&mut self) -> f32;
    fn coin(&mut self) -> bool;

    fn between(&mut self, min: i32, max: i32) -> i32 {
        if min >= max {
            min
        } else {
            min + self.below(max - min + 1)
        }
    }
}

macro_rules! draw_from {
    ($($source:ty),*) => {$(
        impl Draw for $source {
            fn below(&mut self, bound: i32) -> i32 {
                self.next_int_bounded(bound)
            }

            fn unit(&mut self) -> f32 {
                self.next_float()
            }

            fn coin(&mut self) -> bool {
                self.next_boolean()
            }
        }
    )*};
}

draw_from!(Xoroshiro, Lcg);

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
pub(crate) enum Number {
    Constant(f32),
    Uniform(i32, i32),
    Binomial(i32, f32),
}

impl Number {
    pub(crate) fn roll(&self, rng: &mut dyn Draw) -> i32 {
        match *self {
            Number::Constant(value) => value.round() as i32,
            Number::Uniform(min, max) => rng.between(min, max),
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
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
    Chance(f32),
    State(BlockTest),
    Above(i32, BlockTest),
    Tool(Vec<i32>),
    Enchanted(Enchant, i32),
    ChanceByLevel(Enchant, Vec<f32>),
    Biome(Vec<i32>),
    Creature(CreatureTest),
    LootingChance(Luck),
    SurvivesBlast,
}

#[derive(Debug, Clone, PartialEq)]
enum Effect {
    Keep,
    SetCount(Number),
    AddCount(Number),
    Multiplied(Enchant),
    AddUpTo(Enchant, i32),
    ExtraTries(Enchant, i32, f32),
    Limit(i32, i32),
    Item(ItemEffect),
    KeepDrawnMap,
    CopyComponents(Vec<i32>),
    CopyState(Vec<String>),
    Smelted,
    Looted(Surplus),
    WearInBlast,
}

#[derive(Debug, Clone, PartialEq)]
struct Modifier {
    condition: Condition,
    effect: Effect,
}

#[derive(Debug, Clone, PartialEq)]
enum EntryKind {
    Item(i32),
    Table(Box<LootTable>),
    Alternatives(Vec<Entry>),
    Sherds,
    Empty,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    weight: i32,
    condition: Condition,
    kind: EntryKind,
    modifiers: Vec<Modifier>,
}

#[derive(Debug, Clone, PartialEq)]
struct Pool {
    condition: Condition,
    rolls: Number,
    entries: Vec<Entry>,
    modifiers: Vec<Modifier>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LootTable {
    pools: Vec<Pool>,
    modifiers: Vec<Modifier>,
}

pub(crate) struct LootContext<'a> {
    pub(crate) state: i32,
    pub(crate) tool: &'a Tool,
    pub(crate) above: &'a dyn Fn(i32) -> i32,
    pub(crate) biome: Option<i32>,
    pub(crate) carried: Option<&'a ItemComponents>,
    pub(crate) blast: Option<f32>,
    pub(crate) slain: Option<&'a Slain<'a>>,
}

impl LootContext<'_> {
    fn level(&self, enchant: Enchant) -> i32 {
        self.tool.enchants.level(enchant)
    }

    fn survives(&self, rng: &mut dyn Draw) -> bool {
        self.blast.is_none_or(|power| rng.unit() <= 1.0 / power)
    }
}

fn ore_multiplier(level: i32, rng: &mut dyn Draw) -> i32 {
    if level <= 0 {
        return 1;
    }
    rng.below(level + 2).max(1)
}

fn successes(tries: i32, chance: f32, rng: &mut dyn Draw) -> i32 {
    (0..tries).filter(|_| rng.unit() < chance).count() as i32
}

impl Condition {
    fn test(&self, context: &LootContext<'_>, rng: &mut dyn Draw) -> bool {
        match self {
            Condition::Always => true,
            Condition::All(terms) => terms.iter().all(|term| term.test(context, rng)),
            Condition::Any(terms) => terms.iter().any(|term| term.test(context, rng)),
            Condition::Not(term) => !term.test(context, rng),
            Condition::Chance(chance) => rng.unit() < *chance,
            Condition::State(test) => test.matches(context.state),
            Condition::Above(offset, test) => test.matches((context.above)(*offset)),
            Condition::Tool(items) => {
                let held = context.tool.item;
                held.is_some_and(|held| items.contains(&held))
            }
            Condition::Enchanted(enchant, least) => context.level(*enchant) >= *least,
            Condition::ChanceByLevel(enchant, chances) => {
                let chance = chances
                    .get(context.level(*enchant) as usize)
                    .or(chances.last());
                chance.is_some_and(|chance| rng.unit() < *chance)
            }
            Condition::SurvivesBlast => context.survives(rng),
            Condition::Creature(test) => context.slain.is_some_and(|slain| test.matches(slain)),
            Condition::LootingChance(luck) => {
                context.slain.is_some_and(|slain| luck.holds(slain, rng))
            }
            Condition::Biome(biomes) => context.biome.is_some_and(|here| biomes.contains(&here)),
        }
    }
}

fn apply(modifiers: &[Modifier], loot: &mut Loot, context: &LootContext<'_>, rng: &mut dyn Draw) {
    for modifier in modifiers {
        if !modifier.condition.test(context, rng) {
            continue;
        }
        let count = match &modifier.effect {
            Effect::Keep => loot.count,
            Effect::SetCount(number) => number.roll(rng),
            Effect::AddCount(number) => loot.count + number.roll(rng),
            Effect::Multiplied(enchant) => {
                loot.count * ore_multiplier(context.level(*enchant), rng)
            }
            Effect::AddUpTo(enchant, per_level) => {
                loot.count + rng.below(context.level(*enchant) * per_level + 1)
            }
            Effect::ExtraTries(enchant, tries, chance) => {
                loot.count + successes(context.level(*enchant) + tries, *chance, rng)
            }
            Effect::Limit(min, max) => loot.count.clamp(*min, *max),
            Effect::Item(effect) => {
                effect.apply(loot, rng);
                loot.count
            }
            Effect::KeepDrawnMap if loot.is_drawn_map() => loot.count,
            Effect::KeepDrawnMap => 0,
            Effect::CopyComponents(copied) => {
                if let Some(carried) = context.carried {
                    loot.copy(carried, copied);
                }
                loot.count
            }
            Effect::CopyState(properties) => {
                loot.components = state_onto_item(context.state, properties, &loot.components);
                loot.count
            }
            Effect::Smelted => match FurnaceKind::Furnace.result_of(loot.item) {
                Some(cooked) => {
                    loot.item = cooked.item;
                    loot.count * cooked.count
                }
                None => loot.count,
            },
            Effect::Looted(surplus) => {
                loot.count + context.slain.map_or(0, |slain| surplus.roll(slain, rng))
            }
            Effect::WearInBlast => (0..loot.count).filter(|_| context.survives(rng)).count() as i32,
        };
        loot.count = count.max(0);
    }
}

impl Entry {
    fn select(&self, context: &LootContext<'_>, rng: &mut dyn Draw) -> Option<&Entry> {
        if !self.condition.test(context, rng) {
            return None;
        }
        match &self.kind {
            EntryKind::Alternatives(children) => {
                children.iter().find_map(|child| child.select(context, rng))
            }
            _ => Some(self),
        }
    }
}

impl Pool {
    fn pick(&self, context: &LootContext<'_>, rng: &mut dyn Draw) -> Option<&Entry> {
        let mut open = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            open.extend(entry.select(context, rng));
        }
        if let [only] = open[..] {
            return Some(only);
        }
        pick_weighted(&open, |entry| entry.weight, rng).copied()
    }
}

pub(crate) fn pick_weighted<'a, T>(
    choices: &'a [T],
    weight: impl Fn(&T) -> i32,
    rng: &mut dyn Draw,
) -> Option<&'a T> {
    let total: i32 = choices.iter().map(&weight).sum();
    if total <= 0 {
        return None;
    }
    let mut left = rng.below(total);
    choices.iter().find(|choice| {
        left -= weight(choice);
        left < 0
    })
}

impl LootTable {
    pub(crate) fn roll(
        &self,
        context: &LootContext<'_>,
        rng: &mut dyn Draw,
        out: &mut dyn FnMut(Loot, &mut dyn Draw),
    ) {
        for pool in &self.pools {
            if !pool.condition.test(context, rng) {
                continue;
            }
            for _ in 0..pool.rolls.roll(rng) {
                let Some(entry) = pool.pick(context, rng) else {
                    continue;
                };
                let mut finish = |mut loot: Loot, rng: &mut dyn Draw| {
                    for modifiers in [&entry.modifiers, &pool.modifiers, &self.modifiers] {
                        apply(modifiers, &mut loot, context, rng);
                    }
                    if loot.count > 0 || context.blast.is_some() {
                        out(loot, rng);
                    }
                };
                match &entry.kind {
                    EntryKind::Item(item) => finish(Loot::one(*item), rng),
                    EntryKind::Table(table) => table.roll(context, rng, &mut finish),
                    EntryKind::Sherds => {
                        let sherds = context.carried.map(pot_sherds).into_iter().flatten();
                        for loot in sherds.filter_map(Loot::of) {
                            finish(loot, rng);
                        }
                    }
                    EntryKind::Alternatives(_) | EntryKind::Empty => {}
                }
            }
        }
    }
}

pub(crate) struct Compiler<'a> {
    pub(crate) table: &'a str,
    pub(crate) context: &'static str,
    pub(crate) data: &'a LootData,
    pub(crate) nested: usize,
}

pub(crate) type Compiled<T> = Result<T, LootError>;

impl Compiler<'_> {
    pub(crate) fn malformed<T>(&self, detail: impl Into<String>) -> Compiled<T> {
        Err(LootError::Malformed {
            table: self.table.to_owned(),
            detail: detail.into(),
        })
    }

    pub(crate) fn unknown<T>(&self, family: &'static str, kind: &str) -> Compiled<T> {
        Err(LootError::UnknownType {
            table: self.table.to_owned(),
            family,
            kind: kind.to_owned(),
        })
    }

    pub(crate) fn object<'v>(
        &self,
        value: &'v Value,
        fields: &[&str],
    ) -> Compiled<&'v Map<String, Value>> {
        let Some(object) = value.as_object() else {
            return self.malformed(format!("objet attendu, reçu {value}"));
        };
        match object.keys().find(|key| !fields.contains(&key.as_str())) {
            Some(key) => self.malformed(format!("champ {key} non géré dans {value}")),
            None => Ok(object),
        }
    }

    pub(crate) fn field<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v Value> {
        match value.get(name) {
            Some(field) => Ok(field),
            None => self.malformed(format!("champ {name} absent de {value}")),
        }
    }

    pub(crate) fn text<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v str> {
        match self.field(value, name)?.as_str() {
            Some(text) => Ok(text),
            None => self.malformed(format!("champ {name} : texte attendu dans {value}")),
        }
    }

    pub(crate) fn list<'v>(&self, value: &'v Value, name: &str) -> Compiled<&'v [Value]> {
        match self.field(value, name)?.as_array() {
            Some(list) => Ok(list),
            None => self.malformed(format!("champ {name} : liste attendue dans {value}")),
        }
    }

    pub(crate) fn float(&self, value: &Value) -> Compiled<f32> {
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

    pub(crate) fn number(&self, value: &Value) -> Compiled<Number> {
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

    pub(crate) fn ids(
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

    fn enchantment(&self, value: &Value, name: &str) -> Compiled<Enchant> {
        match self.text(value, name)? {
            "minecraft:fortune" => Ok(Enchant::Fortune),
            "minecraft:silk_touch" => Ok(Enchant::SilkTouch),
            kind => self.unknown("enchantement", kind),
        }
    }

    fn tool_test(&self, predicate: &Value) -> Compiled<Condition> {
        let fields = self.object(predicate, &["items", "predicates"])?;
        if let Some(components) = fields.get("predicates") {
            self.object(components, &[ENCHANTMENTS_PREDICATE])?;
            let wanted = self.list(components, ENCHANTMENTS_PREDICATE)?.iter();
            let terms = wanted.map(|wanted| {
                self.object(wanted, &["enchantments", "levels"])?;
                let levels = self.field(wanted, "levels")?;
                self.object(levels, &["min"])?;
                let least = self.int(self.field(levels, "min")?)?;
                if least < 1 {
                    return self.malformed(format!("niveau nul accepté par {wanted}"));
                }
                let enchant = self.enchantment(wanted, "enchantments")?;
                Ok(Condition::Enchanted(enchant, least))
            });
            return Ok(Condition::All(terms.collect::<Compiled<_>>()?));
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
            return match self.data.predicates.get(name) {
                Some(predicate) => self.condition(predicate),
                None => self.unknown("prédicat", name),
            };
        }
        match self.text(value, "type")? {
            "minecraft:survives_explosion" => {
                self.object(value, &["type"])?;
                Ok(Condition::SurvivesBlast)
            }
            "minecraft:entity_properties" => {
                self.object(value, &["type", "entity", "predicate"])?;
                let predicate = self.field(value, "predicate")?;
                match self.text(value, "entity")? {
                    "this" if predicate == &json!({}) => Ok(Condition::Always),
                    entity => {
                        CreatureTest::compile(self, entity, predicate).map(Condition::Creature)
                    }
                }
            }
            "minecraft:killed_by_player" => {
                self.object(value, &["type"])?;
                Ok(Condition::Creature(CreatureTest::Credited))
            }
            "minecraft:random_chance_with_enchanted_bonus" => {
                Luck::compile(self, value).map(Condition::LootingChance)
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
                let chances = self.list(value, "chances")?;
                if chances.is_empty() {
                    return self.malformed(format!("aucune chance dans {value}"));
                }
                Ok(Condition::ChanceByLevel(
                    self.enchantment(value, "enchantment")?,
                    chances
                        .iter()
                        .map(|chance| self.float(chance))
                        .collect::<Compiled<_>>()?,
                ))
            }
            "minecraft:match_block" => Ok(Condition::State(
                self.block_test(value, &["type", "blocks", "state"])?,
            )),
            "minecraft:location_check" => {
                self.object(value, &["type", "offsetY", "predicate"])?;
                let predicate = self.field(value, "predicate")?;
                if let Some(biomes) = predicate.get("biomes") {
                    self.object(value, &["type", "predicate"])?;
                    self.object(predicate, &["biomes"])?;
                    let id_of =
                        |name: &str| network_data().registry(BIOME_REGISTRY)?.entry_id(name);
                    return Ok(Condition::Biome(self.ids(biomes, BIOME_REGISTRY, id_of)?));
                }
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
        let enchant = self.enchantment(value, "enchantment")?;
        match self.text(value, "formula")? {
            "minecraft:ore_drops" => Ok(Effect::Multiplied(enchant)),
            "minecraft:uniform_bonus_count" => {
                let parameters = self.field(value, "parameters")?;
                self.object(parameters, &["bonusMultiplier"])?;
                let per_level = self.int(self.field(parameters, "bonusMultiplier")?)?;
                if per_level < 0 {
                    return self.malformed(format!("multiplicateur négatif dans {value}"));
                }
                Ok(Effect::AddUpTo(enchant, per_level))
            }
            "minecraft:binomial_with_bonus_count" => {
                let parameters = self.field(value, "parameters")?;
                self.object(parameters, &["extra", "probability"])?;
                Ok(Effect::ExtraTries(
                    enchant,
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
            "minecraft:furnace_smelt" => {
                self.object(value, &["type", "condition"])?;
                Ok(Effect::Smelted)
            }
            "minecraft:enchanted_count_increase" => {
                Surplus::compile(self, value).map(Effect::Looted)
            }
            "minecraft:explosion_decay" => Ok(Effect::WearInBlast),
            "minecraft:exploration_map" => Ok(Effect::Keep),
            "minecraft:copy_components" => {
                self.object(value, &["type", "condition", "include", "source"])?;
                match self.text(value, "source")? {
                    BLOCK_ENTITY_SOURCE => Ok(Effect::CopyComponents(self.components(value)?)),
                    source => self.unknown("source", source),
                }
            }
            "minecraft:copy_state" => {
                self.object(value, &["type", "condition", "block", "properties"])?;
                let names = self.list(value, "properties")?.iter();
                Ok(Effect::CopyState(
                    names
                        .map(|name| match name.as_str() {
                            Some(name) => Ok(name.to_owned()),
                            None => self.malformed(format!("propriété attendue, reçu {name}")),
                        })
                        .collect::<Compiled<_>>()?,
                ))
            }
            "minecraft:filtered" => {
                self.object(value, &["type", "condition", "item_filter", "on_fail"])?;
                let drawn_map = json!({"predicates": {"minecraft:map_id": {}}});
                let discard = json!({"type": "minecraft:discard"});
                if self.field(value, "item_filter")? != &drawn_map
                    || self.field(value, "on_fail")? != &discard
                {
                    return self.malformed(format!("filtre non géré {value}"));
                }
                Ok(Effect::KeepDrawnMap)
            }
            kind => match ItemEffect::compile(self, kind, value)? {
                Some(effect) => Ok(Effect::Item(effect)),
                None => self.unknown("fonction", kind),
            },
        }
    }

    fn components(&self, value: &Value) -> Compiled<Vec<i32>> {
        self.list(value, "include")?
            .iter()
            .map(|name| match name.as_str().and_then(component_type_id) {
                Some(component) => Ok(component),
                None => self.malformed(format!("composant inconnu {name}")),
            })
            .collect()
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

    fn entries(&self, values: &[Value]) -> Compiled<Vec<Entry>> {
        let mut entries = Vec::new();
        for value in values {
            if self.text(value, "type")? != "minecraft:tag" {
                entries.push(self.entry(value)?);
                continue;
            }
            self.object(value, &["type", "expand", "items"])?;
            if value.get("expand") != Some(&Value::Bool(true)) {
                return self.malformed(format!("tag à développer attendu dans {value}"));
            }
            let items = self.ids(self.field(value, "items")?, ITEM_REGISTRY, item_id_of_name)?;
            entries.extend(items.into_iter().map(|item| Entry {
                weight: 1,
                condition: Condition::Always,
                kind: EntryKind::Item(item),
                modifiers: Vec::new(),
            }));
        }
        Ok(entries)
    }

    fn entry(&self, value: &Value) -> Compiled<Entry> {
        let kind = match self.text(value, "type")? {
            "minecraft:item" => {
                self.object(value, &["type", "condition", "modifier", "name", "weight"])?;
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
                match self.text(value, "name")? {
                    SHERDS => EntryKind::Sherds,
                    name => return self.unknown("contenu", name),
                }
            }
            "minecraft:empty" => {
                self.object(value, &["type", "condition", "weight"])?;
                EntryKind::Empty
            }
            "minecraft:loot_table" => {
                self.object(value, &["type", "condition", "modifier", "value", "weight"])?;
                EntryKind::Table(Box::new(self.nested_table(self.text(value, "value")?)?))
            }
            kind => return self.unknown("entrée", kind),
        };
        let weight = value
            .get("weight")
            .map_or(Ok(1), |weight| self.int(weight))?;
        Ok(Entry {
            weight: weight.max(0),
            condition: self.condition_of(value)?,
            kind,
            modifiers: self.modifiers_of(value)?,
        })
    }

    fn pool(&self, value: &Value) -> Compiled<Pool> {
        self.object(value, &["condition", "entries", "modifier", "rolls"])?;
        let entries = self.list(value, "entries")?;
        Ok(Pool {
            condition: self.condition_of(value)?,
            rolls: self.number(self.field(value, "rolls")?)?,
            entries: self.entries(entries)?,
            modifiers: self.modifiers_of(value)?,
        })
    }

    fn nested_table(&self, name: &str) -> Compiled<LootTable> {
        let key = name.strip_prefix("minecraft:").unwrap_or(name);
        if self.nested == MAX_NESTED_TABLES {
            return self.malformed(format!("trop de tables imbriquées jusqu'à {key}"));
        }
        let Some(source) = self.data.tables.get(key) else {
            return self.malformed(format!("table {key} absente"));
        };
        let nested = Compiler {
            table: key,
            nested: self.nested + 1,
            ..*self
        };
        nested.table(source)
    }

    pub(crate) fn table(&self, value: &Value) -> Compiled<LootTable> {
        self.object(value, &["type", "modifier", "pools", "random_sequence"])?;
        let kind = self.text(value, "type")?;
        if kind != self.context {
            return self.unknown("contexte", kind);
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
                context: BLOCK_CONTEXT,
                data,
                nested: 0,
            };
            let Some(source) = data.tables.get(&key) else {
                return compiler.malformed("table absente");
            };
            by_block[block.id as usize] = Some(compiler.table(source)?);
        }
        Ok(BlockLoot { by_block })
    }

    fn stacks(&self, context: &LootContext<'_>, rng: &mut Xoroshiro) -> Vec<ItemStack> {
        let mut drops = Vec::new();
        self.roll(context, rng, &mut drops);
        into_stacks(drops)
    }

    fn roll(&self, context: &LootContext<'_>, rng: &mut Xoroshiro, drops: &mut Vec<Loot>) {
        let table = usize::try_from(block_of_state(context.state))
            .ok()
            .and_then(|id| self.by_block.get(id))
            .and_then(Option::as_ref);
        if let Some(table) = table {
            table.roll(context, rng, &mut |loot, _| match drops
                .iter_mut()
                .find(|kept| kept.stacks_with(&loot))
            {
                Some(kept) => kept.count += loot.count,
                None => drops.push(loot),
            });
        }
    }
}

pub fn block_loot() -> Result<&'static BlockLoot, LootError> {
    static LOOT: OnceLock<Result<BlockLoot, LootError>> = OnceLock::new();
    LOOT.get_or_init(|| BlockLoot::compile(loot_data()))
        .as_ref()
        .map_err(LootError::clone)
}

fn into_stacks(drops: Vec<Loot>) -> Vec<ItemStack> {
    let stacks = drops.into_iter().flat_map(|loot| {
        let nothing = (loot.count == 0).then_some(ItemStack::Empty);
        nothing.into_iter().chain(loot.into_stacks())
    });
    stacks.collect()
}

pub fn block_drops(
    loot: &BlockLoot,
    state: i32,
    tool: &Tool,
    above: &dyn Fn(i32) -> i32,
    carried: Option<&ItemComponents>,
    rng: &mut Xoroshiro,
) -> Vec<ItemStack> {
    if !has_correct_tool(state, tool.item) {
        return Vec::new();
    }
    let context = LootContext {
        state,
        tool,
        above,
        biome: None,
        carried,
        blast: None,
        slain: None,
    };
    loot.stacks(&context, rng)
}

pub fn blast_drops(
    loot: &BlockLoot,
    state: i32,
    blast: Option<f32>,
    above: &dyn Fn(i32) -> i32,
    carried: Option<&ItemComponents>,
    rng: &mut Xoroshiro,
) -> Vec<ItemStack> {
    let context = LootContext {
        state,
        tool: &Tool::default(),
        above,
        biome: None,
        carried,
        blast,
        slain: None,
    };
    loot.stacks(&context, rng)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enchants::tests::enchanted;
    use std::collections::BTreeMap;
    use verdigris_protocol::{AIR_STATE, BLOCK_LOOT_FOLDER, default_state_of_name, state_with};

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

    fn both_halves(
        state: i32,
        twin: Option<i32>,
        tool: Option<i32>,
        rng: &mut Xoroshiro,
    ) -> Vec<ItemStack> {
        let mut stacks = block_drops(
            loot(),
            state,
            &tool.into(),
            &|_| twin.unwrap_or(AIR),
            None,
            rng,
        );
        if let Some(twin) = twin {
            let bare = Tool::default();
            stacks.extend(block_drops(loot(), twin, &bare, &|_| AIR, None, rng));
        }
        stacks
    }

    fn broken(state: i32, twin: Option<i32>, tool: Option<&str>) -> Vec<(&'static str, i32)> {
        let mut rng = Xoroshiro::from_seed(1);
        named(&both_halves(state, twin, tool.map(item), &mut rng))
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

    fn agrees_with_the_oracle(oracle: &str, tools: &[Tool]) {
        let roll = |state: i32, tool: &Tool, rolls: i32| {
            let mut rng = Xoroshiro::from_seed(ORACLE_SEED);
            let mut seen: BTreeMap<i32, (i32, i32)> = BTreeMap::new();
            for _ in 0..rolls {
                let mut drops = Vec::new();
                let context = LootContext {
                    state,
                    tool,
                    above: &|_| AIR,
                    biome: None,
                    carried: None,
                    blast: None,
                    slain: None,
                };
                loot().roll(&context, &mut rng, &mut drops);
                for loot in drops {
                    let totals = seen.entry(loot.item).or_default();
                    totals.0 += 1;
                    totals.1 += loot.count;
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
                let tool = &tools[digit.to_digit(10).unwrap() as usize];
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
        let tools = tools.len() as i32;
        assert_eq!(covered, tools * (blocks_data().state_count - untabled - 4));
    }

    #[test]
    fn every_block_matches_the_vanilla_oracle() {
        let oracle = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-minage/butin.tsv"
        ));
        let tools = [None, Some(item("shears")), Some(item("iron_pickaxe"))];
        agrees_with_the_oracle(oracle, &tools.map(Tool::from));
    }

    #[test]
    fn enchanted_tools_match_the_vanilla_oracle() {
        let oracle = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-minage/butin-enchante.tsv"
        ));
        let pickaxe =
            |levels: &[(&str, i32)]| Tool::of(Some(&enchanted(item("iron_pickaxe"), levels)));
        let tools = [
            pickaxe(&[("silk_touch", 1)]),
            pickaxe(&[("fortune", 1)]),
            pickaxe(&[("fortune", 2)]),
            pickaxe(&[("fortune", 3)]),
            pickaxe(&[("fortune", 7)]),
            pickaxe(&[("silk_touch", 1), ("fortune", 3)]),
        ];
        agrees_with_the_oracle(oracle, &tools);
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
                let stacks = both_halves(first, Some(second), None, &mut rng);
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
        let shears = Some(item("shears")).into();
        let world = |dy| if dy == 1 { upper } else { AIR };
        assert_eq!(
            named(&block_drops(loot(), lower, &shears, &world, None, &mut rng)),
            [("short_grass", 2)]
        );
        assert!(block_drops(loot(), upper, &shears, &world, None, &mut rng).is_empty());
    }

    #[test]
    fn stacks_never_exceed_the_item_limit() {
        let pearl = item("ender_pearl");
        let some = |item, count| Loot::of(ItemStack::new(item, count)).unwrap();
        let stacks = into_stacks(vec![some(pearl, 35), some(item("stone"), 64)]);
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
                    "modifier": {"type": "minecraft:fill_player_head"}})),
                "fonction",
                "minecraft:fill_player_head",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "modifier": {"type": "minecraft:set_count", "count": {"type": "minecraft:score"}}})),
                "nombre",
                "minecraft:score",
            ),
            (
                entry(json!({"type": "minecraft:item", "name": "minecraft:stone",
                    "condition": {"type": "minecraft:table_bonus",
                        "enchantment": "minecraft:mending", "chances": [0.1]}})),
                "enchantement",
                "minecraft:mending",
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
