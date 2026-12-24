use verdigris_protocol::physics_tables::block_has_tag;
use verdigris_protocol::survival::ENTITY_EVENT_GRAZE;
use verdigris_protocol::{AIR_STATE, block_of_state, default_state_of_name, state_to_block};

use crate::creatures::creature::Note;
use crate::creatures::footing::below;
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, JUMP, LOOK, MOVE};
use crate::rules::Rule;
use crate::simulation::BREAK_EVENT;

const ODDS: i32 = 500;
const YOUNG_ODDS: i32 = 25;
const MEAL: i32 = 20;
const BITE: i32 = 2;

#[derive(Debug, Clone, Default)]
pub(crate) struct Graze {
    left: i32,
}

fn is_edible(state: i32) -> bool {
    block_has_tag(block_of_state(state), "minecraft:edible_for_sheep")
}

fn is_grassy(state: i32) -> bool {
    state_to_block(state).name == "minecraft:grass_block"
}

impl Drive for Graze {
    const HOLDS: &'static [usize] = &[MOVE, LOOK, JUMP];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let odds = if being.body.is_young() {
            YOUNG_ODDS
        } else {
            ODDS
        };
        if being.body.dice.bounded(odds) != 0 {
            return false;
        }
        let here = being.body.feet();
        is_edible(being.scene.state(here)) || is_grassy(being.scene.state(below(here)))
    }

    fn lasts<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) -> bool {
        self.left > 0
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.left = MEAL;
        being.scene.notes.push(Note::Status(ENTITY_EVENT_GRAZE));
        being.limbs.navigator.halt();
    }

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.left = 0;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.left -= 1;
        if self.left != BITE {
            return;
        }
        let here = being.body.feet();
        let under = below(here);
        let eaten = if is_edible(being.scene.state(here)) {
            Some((here, i32::from(AIR_STATE)))
        } else if is_grassy(being.scene.state(under)) {
            default_state_of_name("minecraft:dirt").map(|dirt| (under, dirt))
        } else {
            None
        };
        let Some((at, left)) = eaten else {
            return;
        };
        if being.scene.moment.rules.allows(Rule::MobGriefing) {
            let state = being.scene.state(at);
            being.scene.notes.push(Note::Event {
                kind: BREAK_EVENT,
                at,
                data: state,
            });
            being.scene.terrain.place(at, left);
        }
        being.body.graze(being.scene.terrain);
    }
}
