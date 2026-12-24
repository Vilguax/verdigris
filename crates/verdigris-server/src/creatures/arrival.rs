use std::f32::consts::TAU;
use std::time::SystemTime;

use verdigris_protocol::World;
use verdigris_protocol::combat_tables::Operation;

use super::coat::{Climate, Coat};
use super::creature::Creature;
use super::peril::Peril;
use super::random::{Dice, Random};
use super::saddle::Partner;
use super::skeleton::string;
use super::species::{Nature, SKELETON, SPIDER, Species, ZOMBIE};
use super::spider::weave;
use super::zombie::{is_halloween, rise};
use crate::attributes::{Attribute, Modifier};
use crate::difficulty::Difficulty;
use crate::registry::PlayerRegistry;
use crate::rules::RuleSet;
use crate::simulation::sky::Sky;
use crate::teleport::next_rand;
use crate::weather::Weather;

pub(crate) const NEWBORN_AGE: i32 = -24_000;
const YOUNG_ODDS: f32 = 0.05;
const LEFT_ODDS: f32 = 0.05;
const REACH_SPREAD: f64 = 0.114_850_000_000_000_01;
const STORM_GLOOM: u8 = 10;
const REACH_BONUS: &str = "minecraft:random_spawn_bonus";

#[derive(Debug, Clone, Copy)]
pub(crate) struct Moment {
    pub(crate) difficulty: Difficulty,
    clock: i64,
    festive: bool,
    pub(crate) sky: Sky,
    pub(crate) gloom: u8,
    pub(crate) rules: RuleSet,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Setting {
    pub(crate) climate: Climate,
    pub(crate) peril: Peril,
    pub(crate) festive: bool,
}

impl Moment {
    pub(crate) fn now(registry: &PlayerRegistry) -> Self {
        let (clock, weather) = (registry.overworld_total(), registry.weather());
        let sky = Sky::at(clock - 1, weather);
        Moment {
            difficulty: registry.difficulty().value,
            clock,
            festive: is_halloween(SystemTime::now()),
            sky,
            gloom: if weather == Weather::Thunder {
                STORM_GLOOM
            } else {
                sky.darkness
            },
            rules: registry.rules.all(),
        }
    }

    pub(crate) fn peril(&self, world: &World, feet: [i32; 3]) -> Peril {
        Peril::at(world, self.difficulty, self.clock, feet)
    }

    pub(crate) fn setting(&self, world: &World, feet: [i32; 3], biome: u16) -> Setting {
        Setting {
            climate: Climate::of(biome),
            peril: self.peril(world, feet),
            festive: self.festive,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Band {
    started: bool,
    small: Option<bool>,
}

impl Creature {
    pub(crate) fn stretch(&mut self, amount: f64) {
        self.attributes.bestow(Modifier {
            attribute: Attribute::FollowRange,
            id: REACH_BONUS.to_owned(),
            amount,
            operation: Operation::AddMultipliedBase,
        });
    }

    #[cfg(test)]
    pub(crate) fn stretched(&self) -> Option<f64> {
        let mut given = self.attributes.lasting();
        let bonus = given.find(|given| given.id == REACH_BONUS);
        bonus.map(|bonus| bonus.amount)
    }

    fn start_young(&mut self) {
        match self.species.nature {
            Nature::Animal => self.age = NEWBORN_AGE,
            Nature::Monster => self.set_small(true),
        }
    }
}

pub(crate) fn arrive(creature: &mut Creature, climate: Climate, first: bool, dice: &mut impl Dice) {
    creature.marks.coat = creature.species.attire.pick(climate, dice);
    let is_animal = creature.species.nature == Nature::Animal;
    if is_animal && !first && dice.float() <= YOUNG_ODDS {
        creature.start_young();
    }
    creature.stretch(REACH_SPREAD * (dice.double() - dice.double()));
    creature.marks.left_handed = dice.float() < LEFT_ODDS;
}

pub(crate) fn beside(species: &'static Species, other: &Creature, seeds: &mut u64) -> Creature {
    let own = Random::seeded(next_rand(seeds) as i64);
    let mut newborn = Creature::new(species, other.pos, other.yaw, own);
    (newborn.head, newborn.trunk) = (newborn.dice.float() * TAU, 0.0);
    newborn
}

pub(crate) fn join(
    creature: &mut Creature,
    band: &mut Band,
    setting: &Setting,
    seeds: &mut u64,
    dice: &mut Random,
) -> Option<Partner> {
    let first = !std::mem::replace(&mut band.started, true);
    arrive(creature, setting.climate, first, dice);
    if *creature.species == ZOMBIE {
        return rise(creature, setting, &mut band.small, seeds, dice);
    }
    if *creature.species == SKELETON {
        string(creature, setting, dice);
    }
    if *creature.species == SPIDER {
        return weave(creature, setting, first, seeds, dice);
    }
    None
}

pub(crate) fn offspring(
    parent: &mut Creature,
    other: Coat,
    shared: &mut Random,
    seeds: &mut u64,
) -> Creature {
    let attire = &parent.species.attire;
    let coat = attire.inherit([parent.marks.coat, other], &mut parent.dice, shared);
    let own = Random::seeded(next_rand(seeds) as i64);
    let mut newborn = Creature::new(parent.species, parent.pos, 0.0, own);
    newborn.start_young();
    newborn.marks.coat = coat;
    newborn
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;
    use verdigris_protocol::{EntityDataValue, network_data, set_entity_data_payload};

    use super::super::coat::{Attire, SKINS};
    use super::super::guise::Guise;
    use super::super::random::Random;
    use super::super::species::{COW, PIG, SHEEP, Species, species_of_name};
    use super::*;
    use crate::loot_creature::DYES;

    const BIRTHS: &str = include_str!("../../../../tests-data/creature-births.json");

    fn biome(name: &str) -> u16 {
        let registry = network_data()
            .registries
            .iter()
            .find(|registry| registry.id == "minecraft:worldgen/biome")
            .unwrap();
        let name = format!("minecraft:{name}");
        let index = registry.entries.iter().position(|entry| *entry == name);
        index.unwrap() as u16
    }

    impl Moment {
        pub(crate) fn calm(difficulty: Difficulty, clock: i64) -> Self {
            let sky = Sky::at(clock, Weather::Clear);
            Moment {
                difficulty,
                clock,
                festive: false,
                sky,
                gloom: sky.darkness,
                rules: RuleSet::default(),
            }
        }
    }

    pub(crate) fn redraw(dice: &mut Random, draw: &str) {
        let (call, drawn) = draw.split_once('=').unwrap();
        match call.trim_end_matches(')').split_once('(').unwrap() {
            ("entier", bound) => {
                assert_eq!(
                    dice.bounded(bound.parse().unwrap()),
                    drawn.parse::<i32>().unwrap()
                );
            }
            ("float", _) => assert_eq!(dice.float(), drawn.parse::<f32>().unwrap()),
            ("double", _) => assert_eq!(dice.double(), drawn.parse::<f64>().unwrap()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn les_96_groupes_releves_sur_le_jar_se_rejouent() {
        let births: Vec<Value> = serde_json::from_str(BIRTHS).unwrap();
        assert_eq!(births.len(), 96);
        let mut count = 0;
        for group in &births {
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            let species = species_of_name(&text(&group["kind"])).unwrap();
            let climate = Climate::of(biome(&text(&group["biome"])));
            let seed = group["seed"].as_i64().unwrap();
            let mut dice = Random::seeded(seed);
            for (rank, born) in group["born"].as_array().unwrap().iter().enumerate() {
                let own = Random::seeded(0);
                let mut creature = Creature::new(species, [0.0; 3], 0.0, own);
                arrive(&mut creature, climate, rank == 0, &mut dice);
                let marks = creature.marks;
                assert_eq!(i64::from(creature.age), born["age"].as_i64().unwrap());
                assert_eq!(creature.stretched(), text(&born["reach"]).parse().ok());
                assert_eq!(marks.left_handed, born["left"].as_bool().unwrap());
                match &species.attire {
                    Attire::Skinned { tones, .. } => {
                        assert_eq!(SKINS[usize::from(marks.coat.skin)], born["skin"]);
                        assert_eq!(tones[usize::from(marks.coat.tone)], born["tone"]);
                    }
                    Attire::Woolly => {
                        assert_eq!(DYES[usize::from(marks.coat.wool)], born["wool"]);
                    }
                    Attire::Bare => panic!("{}", species.name),
                }
                count += 1;
            }
            let mut reference = Random::seeded(seed);
            for draw in group["draws"].as_array().unwrap() {
                redraw(&mut reference, draw.as_str().unwrap());
            }
            assert_eq!(dice.state(), reference.state());
        }
        assert!(count > 150, "{count}");
    }

    fn shown(species: &'static Species, act: fn(&mut Creature)) -> Vec<u8> {
        let mut creature = Creature::new(species, [0.0; 3], 0.0, Random::seeded(0));
        act(&mut creature);
        let changes = Guise::of(&creature).changes(&Guise::plain(species));
        let known: Vec<(u8, EntityDataValue)> = changes
            .into_iter()
            .filter(|(index, _)| *index > 9)
            .collect();
        let mut payload = set_entity_data_payload(0, &known);
        payload.remove(0);
        payload.pop();
        payload
    }

    #[test]
    fn seules_les_valeurs_differentes_du_defaut_partent() {
        assert!(shown(&COW, |_| {}).is_empty());
        assert!(shown(&PIG, |_| {}).is_empty());
        assert!(shown(&SHEEP, |_| {}).is_empty());
        assert_eq!(shown(&COW, |cow| cow.marks.coat.skin = 0), [0x12, 0x17, 0]);
        assert_eq!(
            shown(&SHEEP, |sheep| {
                sheep.marks.coat.wool = 14;
                sheep.marks.coat.shorn = true;
            }),
            [0x12, 0, 0x1e]
        );
        assert_eq!(
            shown(&PIG, |pig| {
                pig.age = -1;
                pig.marks.left_handed = true;
                pig.marks.coat.skin = 2;
                pig.marks.coat.tone = 0;
            }),
            [15, 0, 2, 16, 8, 1, 19, 28, 2, 20, 29, 0]
        );
    }

    #[test]
    fn le_climat_suit_les_tags_de_biome() {
        for (name, climate) in [
            ("plains", Climate::Temperate),
            ("snowy_plains", Climate::Cold),
            ("taiga", Climate::Cold),
            ("desert", Climate::Warm),
            ("savanna", Climate::Warm),
            ("swamp", Climate::Temperate),
        ] {
            assert_eq!(Climate::of(biome(name)), climate, "{name}");
        }
    }
}
