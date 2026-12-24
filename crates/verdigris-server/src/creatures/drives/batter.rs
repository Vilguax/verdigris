use verdigris_protocol::physics_tables::block_has_tag;
use verdigris_protocol::{
    AIR_STATE, ItemStack, block_of_state, is_air, item_id_of_name, property_of, state_to_block,
};

use crate::creatures::creature::Note;
use crate::creatures::footing::{above, below};
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::Drive;
use crate::difficulty::Difficulty;
use crate::presence::distance_squared;
use crate::rules::Rule;
use crate::simulation::BREAK_EVENT;

const DOORS: &str = "minecraft:mob_interactable_doors";
const REACH_SQUARED: f64 = 2.25;
const HOLD_SQUARED: f64 = 4.0;
const NODES_AHEAD: usize = 2;
const KNOCK_ODDS: i32 = 20;
const KNOCK_EVENT: i32 = 1019;
const SMASH_EVENT: i32 = 1021;
const LABOUR: i32 = 240;
const STAGES: f32 = 10.0;
const MENDED: i8 = -1;
const DROP_SPREAD: f64 = 0.5;
const DROP_SINK: f64 = 0.125;

#[derive(Debug, Clone, Default)]
pub(crate) struct Batter {
    door: [i32; 3],
    blows: i32,
    shown: i8,
}

fn is_door(state: i32) -> bool {
    !is_air(state) && block_has_tag(block_of_state(state), DOORS)
}

fn is_open(state: i32) -> bool {
    is_door(state) && property_of(state, "open") == Some("true")
}

fn door_ahead<T: Terrain>(being: &Being<'_, '_, T>) -> Option<[i32; 3]> {
    let route = being.limbs.navigator.route()?;
    if route.is_done() {
        return None;
    }
    let [x, _, z] = being.body.pos;
    let ahead = route.steps.iter().take(route.next + NODES_AHEAD);
    let near = ahead.map(|step| above(step.at)).filter(|at| {
        let away = [f64::from(at[0]) - x, f64::from(at[2]) - z];
        away[0] * away[0] + away[1] * away[1] <= REACH_SQUARED
    });
    near.chain([above(being.body.feet())])
        .find(|&at| is_door(being.scene.state(at)))
}

fn smash<T: Terrain>(being: &mut Being<'_, '_, T>, at: [i32; 3]) {
    let scene = &mut *being.scene;
    let upper = property_of(scene.state(at), "half") == Some("upper");
    let other = if upper { below(at) } else { above(at) };
    let left = scene.state(other);
    scene.terrain.place(at, i32::from(AIR_STATE));
    if is_door(left) {
        scene.terrain.place(other, i32::from(AIR_STATE));
        scene.notes.push(Note::Event {
            kind: BREAK_EVENT,
            at: other,
            data: left,
        });
        let falls = upper && scene.moment.rules.allows(Rule::BlockDrops);
        if let Some(item) = item_id_of_name(&state_to_block(left).name).filter(|_| falls) {
            let spread = |side| f64::from(side) + 0.5 + (scene.dice.double() - 0.5) * DROP_SPREAD;
            let [x, y, z] = other.map(spread);
            scene.notes.push(Note::Drop {
                at: [x, y - DROP_SINK, z],
                stack: ItemStack::new(item, 1),
            });
        }
    }
    for kind in [SMASH_EVENT, BREAK_EVENT] {
        scene.notes.push(Note::Event { kind, at, data: 0 });
    }
}

impl Drive for Batter {
    const HOLDS: &'static [usize] = &[];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let able = being.body.fiend.breaks_doors && being.body.difficulty == Difficulty::Hard;
        let allowed = being.scene.moment.rules.allows(Rule::MobGriefing);
        if !able || !allowed || !being.body.bumped {
            return false;
        }
        let door = door_ahead(being).filter(|&at| !is_open(being.scene.state(at)));
        self.door = door.unwrap_or(self.door);
        door.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let middle = self.door.map(|side| f64::from(side) + 0.5);
        self.blows <= LABOUR
            && !is_open(being.scene.state(self.door))
            && distance_squared(middle, being.body.pos) < HOLD_SQUARED
    }

    fn start<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        (self.blows, self.shown) = (0, MENDED);
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let (at, stage) = (self.door, MENDED);
        being.scene.notes.push(Note::Crack { at, stage });
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let at = self.door;
        if being.body.dice.bounded(KNOCK_ODDS) == 0 {
            let kind = KNOCK_EVENT;
            being.scene.notes.push(Note::Event { kind, at, data: 0 });
            if !being.body.is_swinging() {
                being.swing();
            }
        }
        self.blows += 1;
        let stage = (self.blows as f32 / LABOUR as f32 * STAGES) as i8;
        if stage != self.shown {
            self.shown = stage;
            being.scene.notes.push(Note::Crack { at, stage });
        }
        if self.blows == LABOUR && being.body.difficulty == Difficulty::Hard {
            smash(being, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::creatures::replay::{Life, recorded};
    use crate::creatures::terrain::Terrain;

    fn assaulted(difficulty: &str) -> (Vec<(i64, Note)>, usize) {
        let mut record = recorded("porte");
        record["difficulty"] = json!(difficulty);
        let mut life = Life::staged(&record);
        let mut doors = Vec::new();
        for x in -20..=20 {
            for z in -20..=20 {
                doors.extend([64, 65].map(|y| [x, y, z]));
            }
        }
        doors.retain(|&at| is_door(life.terrain.state(at)));
        assert_eq!(doors.len(), 2);
        let mut told = Vec::new();
        for now in 1..=500 {
            life.advance(&record, now);
            told.extend(life.notes.drain(..).map(|note| (now, note)));
        }
        let left = doors.iter().filter(|&&at| is_door(life.terrain.state(at)));
        (told, left.count())
    }

    #[test]
    fn une_porte_ne_cede_qu_en_difficile() {
        for (difficulty, left) in [("easy", 2), ("normal", 2), ("hard", 0)] {
            let (told, found) = assaulted(difficulty);
            assert_eq!(found, left, "{difficulty}");
            let cracks = told
                .iter()
                .any(|(_, note)| matches!(note, Note::Crack { .. }));
            assert_eq!(cracks, left == 0, "{difficulty}");
        }
    }

    #[test]
    fn la_fissure_grandit_puis_s_efface_et_le_bras_ne_se_coupe_pas() {
        let (told, _) = assaulted("hard");
        let stages = told.iter().filter_map(|(_, note)| match note {
            Note::Crack { stage, .. } => Some(*stage),
            _ => None,
        });
        assert_eq!(
            stages.collect::<Vec<i8>>(),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, -1]
        );
        let of = |wanted: fn(&Note) -> bool| -> Vec<i64> {
            let found = told.iter().filter(|(_, note)| wanted(note));
            found.map(|(now, _)| *now).collect()
        };
        let knocks = of(|note| {
            matches!(
                note,
                Note::Event {
                    kind: KNOCK_EVENT,
                    ..
                }
            )
        });
        let swings = of(|note| matches!(note, Note::Swing(_)));
        assert!(knocks.len() > swings.len(), "{knocks:?} {swings:?}");
        assert!(swings.windows(2).all(|pair| pair[1] - pair[0] >= 8));
    }
}
