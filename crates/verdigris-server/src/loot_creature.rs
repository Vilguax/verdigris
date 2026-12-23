use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::Value;
use verdigris_protocol::{
    AIR_STATE, ENTITY_TYPE_REGISTRY, ItemStack, loot_data, static_registry_id,
};

use crate::enchants::{Enchant, Enchants};
use crate::loot::{Compiled, Compiler, Draw, LootContext, LootError, LootTable};
use crate::mining_gear::Tool;
use crate::sequences::Sequences;

const FOLDER: &str = "entities/";
const CREATURE_CONTEXT: &str = "minecraft:entity";
const ENCHANTMENT_REGISTRY: &str = "minecraft:enchantment";
const ENCHANTMENTS: &str = "minecraft:enchantments";
const FLAGS: &str = "minecraft:flags";
const EQUIPMENT: &str = "minecraft:equipment";
const VEHICLE: &str = "minecraft:vehicle";
const ENTITY_TYPE: &str = "minecraft:entity_type";
const COMPONENTS: &str = "minecraft:components";
const SHEEP: &str = "minecraft:type_specific/sheep";
const COLOR: &str = "minecraft:sheep/color";

pub(crate) const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Slain<'a> {
    pub(crate) burning: bool,
    pub(crate) wool: u8,
    pub(crate) shorn: bool,
    pub(crate) young: bool,
    pub(crate) credited: bool,
    pub(crate) mount: Option<&'a str>,
    pub(crate) weapon: Option<&'a Enchants>,
    pub(crate) slayer: Option<i32>,
}

impl Slain<'_> {
    fn level(&self, enchant: Enchant) -> i32 {
        self.weapon.map_or(0, |weapon| weapon.level(enchant))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CreatureTest {
    All(Vec<CreatureTest>),
    Burning(bool),
    Credited,
    Riding(String),
    Young(bool),
    Fleece { wool: u8, shorn: bool },
    StruckWith(Vec<Enchant>),
    SlainBy(Vec<i32>),
}

impl CreatureTest {
    pub(crate) fn matches(&self, slain: &Slain<'_>) -> bool {
        match self {
            CreatureTest::All(tests) => tests.iter().all(|test| test.matches(slain)),
            CreatureTest::Burning(wanted) => slain.burning == *wanted,
            CreatureTest::Credited => slain.credited,
            CreatureTest::Riding(mount) => slain.mount == Some(mount),
            CreatureTest::Young(wanted) => slain.young == *wanted,
            CreatureTest::Fleece { wool, shorn } => (slain.wool, slain.shorn) == (*wool, *shorn),
            CreatureTest::StruckWith(enchants) => {
                enchants.iter().any(|&enchant| slain.level(enchant) > 0)
            }
            CreatureTest::SlainBy(kinds) => slain.slayer.is_some_and(|kind| kinds.contains(&kind)),
        }
    }

    pub(crate) fn compile(
        compiler: &Compiler<'_>,
        entity: &str,
        predicate: &Value,
    ) -> Compiled<Self> {
        match entity {
            "this" if predicate.get(FLAGS).or(predicate.get(VEHICLE)).is_some() => {
                compiler.object(predicate, &[FLAGS, VEHICLE])?;
                let mut tests = Vec::new();
                if let Some(flags) = predicate.get(FLAGS) {
                    for name in compiler.object(flags, &["is_on_fire", "is_baby"])?.keys() {
                        let wanted = truth(compiler, flags, name)?;
                        tests.push(if name == "is_baby" {
                            CreatureTest::Young(wanted)
                        } else {
                            CreatureTest::Burning(wanted)
                        });
                    }
                }
                if let Some(mount) = predicate.get(VEHICLE) {
                    compiler.object(mount, &[ENTITY_TYPE])?;
                    let mount = compiler.text(mount, ENTITY_TYPE)?;
                    tests.push(CreatureTest::Riding(mount.to_owned()));
                }
                Ok(CreatureTest::All(tests))
            }
            "this" => {
                compiler.object(predicate, &[COMPONENTS, SHEEP])?;
                let components = compiler.field(predicate, COMPONENTS)?;
                compiler.object(components, &[COLOR])?;
                let color = compiler.text(components, COLOR)?;
                let Some(wool) = DYES.iter().position(|dye| *dye == color) else {
                    return compiler.malformed(format!("couleur inconnue {color}"));
                };
                let sheep = compiler.field(predicate, SHEEP)?;
                compiler.object(sheep, &["sheared"])?;
                Ok(CreatureTest::Fleece {
                    wool: wool as u8,
                    shorn: truth(compiler, sheep, "sheared")?,
                })
            }
            "attacker" => {
                compiler.object(predicate, &[ENTITY_TYPE])?;
                let wanted = compiler.field(predicate, ENTITY_TYPE)?;
                let id_of = |name: &str| static_registry_id(ENTITY_TYPE_REGISTRY, name);
                let kinds = compiler.ids(wanted, ENTITY_TYPE_REGISTRY, id_of)?;
                Ok(CreatureTest::SlainBy(kinds))
            }
            "direct_attacker" => {
                let mut held = predicate;
                for step in [EQUIPMENT, "mainhand", "predicates"] {
                    compiler.object(held, &[step])?;
                    held = compiler.field(held, step)?;
                }
                compiler.object(held, &[ENCHANTMENTS])?;
                let [wanted] = compiler.list(held, ENCHANTMENTS)? else {
                    return compiler.malformed(format!("un seul enchantement attendu dans {held}"));
                };
                compiler.object(wanted, &["enchantments"])?;
                let wanted = compiler.field(wanted, "enchantments")?;
                let ids = compiler.ids(wanted, ENCHANTMENT_REGISTRY, |_| None)?;
                let known: Vec<Enchant> = ids.iter().filter_map(|&id| Enchant::of(id)).collect();
                if known.len() != ids.len() {
                    return compiler.malformed(format!("enchantement non géré dans {wanted}"));
                }
                Ok(CreatureTest::StruckWith(known))
            }
            _ => compiler.unknown("entité", entity),
        }
    }
}

fn truth(compiler: &Compiler<'_>, value: &Value, name: &str) -> Compiled<bool> {
    match compiler.field(value, name)?.as_bool() {
        Some(truth) => Ok(truth),
        None => compiler.malformed(format!("booléen attendu pour {name}")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Surplus {
    least: f32,
    most: f32,
}

impl Surplus {
    pub(crate) fn compile(compiler: &Compiler<'_>, value: &Value) -> Compiled<Self> {
        compiler.object(value, &["type", "condition", "count", "enchantment"])?;
        looting(compiler, value)?;
        let count = compiler.field(value, "count")?;
        compiler.object(count, &["type", "min", "max"])?;
        match compiler.text(count, "type")? {
            "minecraft:uniform" => Ok(Surplus {
                least: compiler.float(compiler.field(count, "min")?)?,
                most: compiler.float(compiler.field(count, "max")?)?,
            }),
            kind => compiler.unknown("nombre", kind),
        }
    }

    pub(crate) fn roll(&self, slain: &Slain<'_>, rng: &mut dyn Draw) -> i32 {
        let level = slain.level(Enchant::Looting);
        if level <= 0 {
            return 0;
        }
        let share = level as f32 * (rng.unit() * (self.most - self.least) + self.least);
        (f64::from(share) + 0.5).floor() as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Luck {
    without: f32,
    first: f32,
    step: f32,
}

impl Luck {
    pub(crate) fn compile(compiler: &Compiler<'_>, value: &Value) -> Compiled<Self> {
        let fields = [
            "type",
            "enchantment",
            "unenchanted_chance",
            "enchanted_chance",
        ];
        compiler.object(value, &fields)?;
        looting(compiler, value)?;
        let growth = compiler.field(value, "enchanted_chance")?;
        compiler.object(growth, &["type", "base", "per_level_above_first"])?;
        match compiler.text(growth, "type")? {
            "minecraft:linear" => Ok(Luck {
                without: compiler.float(compiler.field(value, "unenchanted_chance")?)?,
                first: compiler.float(compiler.field(growth, "base")?)?,
                step: compiler.float(compiler.field(growth, "per_level_above_first")?)?,
            }),
            kind => compiler.unknown("valeur par niveau", kind),
        }
    }

    pub(crate) fn holds(&self, slain: &Slain<'_>, rng: &mut dyn Draw) -> bool {
        let level = slain.level(Enchant::Looting);
        let chance = if level > 0 {
            self.first + self.step * (level - 1) as f32
        } else {
            self.without
        };
        rng.unit() < chance
    }
}

fn looting(compiler: &Compiler<'_>, value: &Value) -> Compiled<()> {
    match compiler.text(value, "enchantment")? {
        "minecraft:looting" => Ok(()),
        name => compiler.unknown("enchantement", name),
    }
}

struct Remains {
    sequence: String,
    table: LootTable,
}

pub(crate) struct CreatureLoot {
    tables: BTreeMap<String, Remains>,
}

impl CreatureLoot {
    fn compile() -> Compiled<Self> {
        let data = loot_data();
        let mut tables = BTreeMap::new();
        for (key, source) in &data.tables {
            let creature = key.strip_prefix(FOLDER).filter(|name| !name.contains('/'));
            let Some(creature) = creature else {
                continue;
            };
            let compiler = Compiler {
                table: key,
                context: CREATURE_CONTEXT,
                data,
                nested: 0,
            };
            let remains = Remains {
                sequence: compiler.text(source, "random_sequence")?.to_owned(),
                table: compiler.table(source)?,
            };
            tables.insert(format!("minecraft:{creature}"), remains);
        }
        Ok(CreatureLoot { tables })
    }

    pub(crate) fn draw(
        &self,
        creature: &str,
        slain: &Slain<'_>,
        sequences: &Sequences,
        out: &mut dyn FnMut(ItemStack),
    ) {
        let Some(Remains { sequence, table }) = self.tables.get(creature) else {
            return;
        };
        let context = LootContext {
            state: i32::from(AIR_STATE),
            tool: &Tool::default(),
            above: &|_| i32::from(AIR_STATE),
            biome: None,
            carried: None,
            blast: None,
            slain: Some(slain),
        };
        sequences.with(sequence, |dice| {
            table.roll(&context, dice, &mut |loot, _| {
                loot.into_stacks().for_each(&mut *out);
            });
        });
    }
}

pub(crate) fn creature_loot() -> Result<&'static CreatureLoot, LootError> {
    static LOOT: OnceLock<Result<CreatureLoot, LootError>> = OnceLock::new();
    LOOT.get_or_init(CreatureLoot::compile)
        .as_ref()
        .map_err(LootError::clone)
}
