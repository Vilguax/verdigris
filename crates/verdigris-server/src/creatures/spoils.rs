use verdigris_protocol::survival::ENTITY_EVENT_DEATH;
use verdigris_protocol::{ItemStack, item_id_of_name};

use super::creature::{Creature, Note};
use super::random::Random;
use super::saddle::SADDLE;
use crate::enchants::{Enchant, Enchants};
use crate::loot_creature::{Slain, creature_loot};
use crate::orb_entity::{MERGE_STRIDE, split};
use crate::sequences::Sequences;

const POINTS: i32 = 3;

pub(crate) struct Toll<'a> {
    pub(crate) notes: &'a mut Vec<Note>,
    pub(crate) dice: &'a mut Random,
    pub(crate) sequences: &'a Sequences,
}

impl Toll<'_> {
    fn drop(&mut self, at: [f64; 3], stack: ItemStack) {
        self.notes.push(Note::Drop { at, stack });
    }
}

pub(crate) fn perish(creature: &mut Creature, weapon: Option<&Enchants>, toll: &mut Toll<'_>) {
    if !creature.is_young() {
        let slain = Slain {
            burning: creature.burning > 0,
            wool: creature.marks.coat.wool,
            shorn: creature.marks.coat.shorn,
            weapon,
        };
        let (name, at, sequences) = (creature.species.name, creature.pos, toll.sequences);
        if let Ok(loot) = creature_loot() {
            loot.draw(name, &slain, sequences, &mut |stack| toll.drop(at, stack));
        }
        let looting = weapon.map_or(0, |weapon| weapon.level(Enchant::Looting));
        if creature.shed_saddle(looting)
            && let Some(saddle) = item_id_of_name(SADDLE)
        {
            toll.drop(at, ItemStack::new(saddle, 1));
        }
        if creature.credit.is_some() {
            for value in split(1 + creature.dice.bounded(POINTS)) {
                let lane = Some(toll.dice.bounded(MERGE_STRIDE));
                toll.notes.push(Note::Orb { at, value, lane });
            }
        }
    }
    toll.notes.push(Note::Status(ENTITY_EVENT_DEATH));
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use verdigris_protocol::damage::{GENERIC_KILL, PLAYER_ATTACK};
    use verdigris_protocol::item_name_of_id;

    use super::super::health::{Hit, hurt};
    use super::super::saddle::Saddle;
    use super::super::species::species_of_name;
    use super::*;
    use crate::enchants::tests::enchanted;
    use crate::loot_creature::DYES;
    use crate::sequences::sequence;

    const DEATHS: &str = include_str!("../../../../tests-data/creature-deaths.json");
    const SUMMONED_CHANCE: f32 = 0.085;

    fn sword(looting: i32, fire_aspect: i32) -> Enchants {
        let item = item_id_of_name("minecraft:diamond_sword").unwrap();
        let levels = [("looting", looting), ("fire_aspect", fire_aspect)];
        let held: Vec<(&str, i32)> = levels.into_iter().filter(|(_, level)| *level > 0).collect();
        Enchants::of(Some(&enchanted(item, &held)))
    }

    fn victim(kind: &str, death: &Value) -> Creature {
        let species = species_of_name(&format!("minecraft:{kind}")).unwrap();
        let dice = Random::seeded(0);
        let mut victim = Creature::new(species, [0.5, 64.0, 0.5], 0.0, dice);
        victim.dice = Random::seeded(death[0].as_i64().unwrap());
        let has = |flag: char| death[1].as_str().unwrap().contains(flag);
        victim.burning = if has('f') { 100 } else { 0 };
        victim.age = if has('y') { -24_000 } else { 0 };
        victim.marks.coat.shorn = has('t');
        let color = death[4].as_str().unwrap();
        let wool = DYES.iter().position(|dye| *dye == color);
        victim.marks.coat.wool = wool.unwrap_or_default() as u8;
        victim.saddle = has('s').then_some(Saddle {
            chance: SUMMONED_CHANCE,
        });
        victim
    }

    fn drawn(death: &Value) -> Random {
        let mut dice = Random::seeded(death[0].as_i64().unwrap());
        for draw in death[6].as_str().unwrap().split(' ') {
            match draw.parse::<i32>() {
                Ok(points) => assert_eq!(dice.bounded(POINTS), points),
                Err(_) => assert_eq!(dice.float(), draw.parse::<f32>().unwrap()),
            }
        }
        dice
    }

    #[test]
    fn chaque_mort_laisse_le_butin_et_l_experience_du_jeu() {
        let data: Value = serde_json::from_str(DEATHS).unwrap();
        let (mut count, mut merged) = (0, 0);
        for group in data["species"].as_array().unwrap() {
            let kind = group["kind"].as_str().unwrap();
            let sequences = Sequences::default();
            let name = format!("minecraft:entities/{kind}");
            let start = sequence(&name, group["salt"].as_i64().unwrap());
            sequences.with(&name, |dice| *dice = start);
            let mut level = Random::seeded(0);
            for death in group["deaths"].as_array().unwrap() {
                let mut victim = victim(kind, death);
                let [looting, fire] = [2, 3].map(|rank| death[rank].as_i64().unwrap() as i32);
                let weapon = sword(looting, fire);
                let player = death[1].as_str().unwrap().contains('p');
                let hit = if player {
                    Hit {
                        origin: Some([3.5, 64.0, 0.5]),
                        by: Some(1),
                        weapon: Some(&weapon),
                        ..Hit::of(PLAYER_ATTACK, 1000.0)
                    }
                } else {
                    Hit::of(GENERIC_KILL, 1000.0)
                };
                let mut notes = Vec::new();
                let mut toll = Toll {
                    notes: &mut notes,
                    dice: &mut level,
                    sequences: &sequences,
                };
                assert!(hurt(&mut victim, &hit, &mut toll));
                let mut left = Vec::new();
                let mut lanes = Vec::new();
                for note in notes {
                    match note {
                        Note::Drop { stack, .. } => {
                            let ItemStack::Item { item, count, .. } = stack else {
                                panic!("pile vide");
                            };
                            let name = item_name_of_id(item).unwrap();
                            left.push(format!("{} {count}", &name["minecraft:".len()..]));
                        }
                        Note::Orb { value, lane, .. } => {
                            left.push(format!("xp {value}"));
                            lanes.push(lane.unwrap().to_string());
                        }
                        _ => {}
                    }
                }
                let wanted: Vec<&str> = death[5].as_str().unwrap().split_terminator(',').collect();
                let absorbed = left.len() - wanted.len();
                left.truncate(wanted.len());
                assert_eq!(left, wanted, "{kind} {death}");
                assert!(absorbed < lanes.len().max(1), "{kind} {death}");
                merged += absorbed;
                assert_eq!(
                    lanes.join(" "),
                    death[7].as_str().unwrap(),
                    "{kind} {death}"
                );
                assert_eq!(victim.dice.state(), drawn(death).state(), "{kind} {death}");
                count += 1;
            }
        }
        assert_eq!((count, merged), (1200, 3));
    }
}
