use verdigris_protocol::ItemStack;
use verdigris_protocol::survival::ENTITY_EVENT_DEATH;

use super::creature::{Creature, Note};
use super::health::Hit;
use super::random::Random;
use super::species::Nature;
use crate::enchants::Enchant;
use crate::loot_creature::{Slain, creature_loot};
use crate::orb_entity::{MERGE_STRIDE, split};
use crate::sequences::Sequences;

const POINTS: i32 = 3;
const MOUNT_POINTS: i32 = 10;
const MONSTER_POINTS: i32 = 5;
const YOUNG_MONSTER_POINTS: i32 = 12;

pub(crate) struct Toll<'a> {
    pub(crate) notes: &'a mut Vec<Note>,
    pub(crate) dice: &'a mut Random,
    pub(crate) sequences: &'a Sequences,
    pub(crate) yields: bool,
}

impl Toll<'_> {
    fn drop(&mut self, at: [f64; 3], stack: ItemStack) {
        self.notes.push(Note::Drop { at, stack });
    }
}

impl Creature {
    fn points(&mut self) -> i32 {
        let mut roll = || 1 + self.dice.bounded(POINTS);
        if self.species.nature == Nature::Animal {
            return if self.lasting { roll() } else { MOUNT_POINTS };
        }
        let worn: i32 = (0..self.gear.unsure()).map(|_| roll()).sum();
        worn + if self.is_young() {
            YOUNG_MONSTER_POINTS
        } else {
            MONSTER_POINTS
        }
    }
}

pub(crate) fn perish(creature: &mut Creature, hit: &Hit<'_>, toll: &mut Toll<'_>) {
    let weapon = hit.weapon;
    let leaves = toll.yields;
    if leaves && (creature.species.nature == Nature::Monster || !creature.is_young()) {
        let slain = Slain {
            burning: creature.burning > 0,
            wool: creature.marks.coat.wool,
            shorn: creature.marks.coat.shorn,
            young: creature.is_young(),
            credited: creature.credit.is_some(),
            mount: creature.saddle.steed,
            weapon,
            slayer: hit.slayer,
        };
        let (name, at, sequences) = (creature.species.name, creature.pos, toll.sequences);
        if let Ok(loot) = creature_loot() {
            loot.draw(name, &slain, sequences, &mut |stack| toll.drop(at, stack));
        }
        let looting = weapon.map_or(0, |weapon| weapon.level(Enchant::Looting));
        for piece in creature.shed_gear(looting) {
            toll.drop(at, piece);
        }
        if creature.credit.is_some() {
            for value in split(creature.points()) {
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
    use verdigris_protocol::{
        ENTITY_TYPE_REGISTRY, item_id_of_name, item_name_of_id, static_registry_id,
    };

    use super::super::gear::{PLACES, Piece, SADDLE, SADDLE_PLACE};
    use super::super::health::hurt;
    use super::super::quarry::Quarry;
    use super::super::species::species_of_name;
    use super::*;
    use crate::enchants::Enchants;
    use crate::enchants::tests::enchanted;
    use crate::loot_creature::DYES;
    use crate::player::ItemSlot;
    use crate::sequences::sequence;

    const DEATHS: &str = include_str!("../../../../tests-data/creature-deaths.json");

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
        match species.nature {
            Nature::Animal => victim.age = if has('y') { -24_000 } else { 0 },
            Nature::Monster => victim.set_small(has('y')),
        }
        victim.marks.coat.shorn = has('t');
        let color = death[4].as_str().unwrap();
        let wool = DYES.iter().position(|dye| *dye == color);
        victim.marks.coat.wool = wool.unwrap_or_default() as u8;
        for (place, piece) in death[8].as_object().into_iter().flatten() {
            let name = format!("minecraft:{}", piece[0].as_str().unwrap());
            let mut piece_worn = Piece::usual(ItemSlot::new(item_id_of_name(&name).unwrap(), 1));
            if let Some(chance) = piece[1].as_f64() {
                piece_worn.chance = chance as f32;
            }
            let place = PLACES.iter().position(|known| known == place).unwrap();
            victim.wear(place, Some(piece_worn));
        }
        if has('s') {
            let saddle = item_id_of_name(SADDLE).unwrap();
            let saddle = Piece::usual(ItemSlot::new(saddle, 1));
            victim.wear(SADDLE_PLACE, Some(saddle));
        }
        victim
    }

    fn kind_of(name: &str) -> Option<i32> {
        static_registry_id(ENTITY_TYPE_REGISTRY, &format!("minecraft:{name}"))
    }

    fn drawn(death: &Value) -> Random {
        let mut dice = Random::seeded(death[0].as_i64().unwrap());
        for draw in death[6].as_str().unwrap().split(' ') {
            if let Some((bound, wear)) = draw.split_once(':') {
                let drawn = dice.bounded(bound.parse().unwrap());
                assert_eq!(drawn, wear.parse::<i32>().unwrap());
            } else if let Ok(points) = draw.parse::<i32>() {
                assert_eq!(dice.bounded(POINTS), points);
            } else {
                assert_eq!(dice.float(), draw.parse::<f32>().unwrap());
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
                        by: Some(Quarry::Player(1)),
                        weapon: Some(&weapon),
                        ..Hit::of(PLAYER_ATTACK, 1000.0)
                    }
                } else {
                    Hit {
                        slayer: death[9].as_str().and_then(kind_of),
                        ..Hit::of(GENERIC_KILL, 1000.0)
                    }
                };
                let mut notes = Vec::new();
                let mut toll = Toll {
                    notes: &mut notes,
                    dice: &mut level,
                    sequences: &sequences,
                    yields: true,
                };
                assert!(hurt(&mut victim, &hit, &mut toll));
                let mut left = Vec::new();
                let mut lanes = Vec::new();
                for note in notes {
                    match note {
                        Note::Drop { stack, .. } => {
                            let ItemStack::Item {
                                item,
                                count,
                                components,
                            } = stack
                            else {
                                panic!("pile vide");
                            };
                            let name = &item_name_of_id(item).unwrap()["minecraft:".len()..];
                            left.push(match components.damage() {
                                0 => format!("{name} {count}"),
                                wear => format!("{name} {count} use={wear}"),
                            });
                        }
                        Note::Orb { value, lane, .. } => {
                            left.push(format!("xp {value}"));
                            lanes.push(lane.unwrap().to_string());
                        }
                        _ => {}
                    }
                }
                let wanted: Vec<&str> = death[5].as_str().unwrap().split_terminator(',').collect();
                let mut next = wanted.iter().peekable();
                let mut kept: Vec<String> = Vec::new();
                for one in left {
                    if next.next_if(|next| **next == one).is_some() {
                        kept.push(one);
                    } else {
                        assert!(
                            one.starts_with("xp") && kept.contains(&one),
                            "{kind} {death}"
                        );
                        merged += 1;
                    }
                }
                assert_eq!(kept, wanted, "{kind} {death}");
                assert_eq!(
                    lanes.join(" "),
                    death[7].as_str().unwrap(),
                    "{kind} {death}"
                );
                assert_eq!(victim.dice.state(), drawn(death).state(), "{kind} {death}");
                count += 1;
            }
        }
        assert_eq!((count, merged), (2400, 21));
    }
}
