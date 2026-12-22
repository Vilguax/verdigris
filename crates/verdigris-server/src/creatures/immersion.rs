use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{fluid_state, is_face_sturdy};

use super::creature::{Creature, Note};
use super::scene::Scene;
use super::terrain::{Terrain, cells, traits};
use crate::current::push;
use crate::item_physics::{cell, fluid_depth, fluid_height};

const SPLASH_SPREAD: f32 = 0.4;
const DROPS_PER_BLOCK: f32 = 20.0;

pub(crate) fn soak<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    let was_wet = creature.water > 0.0;
    creature.water = 0.0;
    creature.lava = 0.0;
    creature.eyes_wet = false;
    let bounds = creature.bounds();
    let state = |at: [i32; 3]| scene.terrain.state(at);
    if cells(&bounds).all(|at| traits(state(at)).fluid.is_none()) {
        return;
    }
    creature.water = fluid_depth(&bounds, FluidKind::Water, &state);
    creature.lava = fluid_depth(&bounds, FluidKind::Lava, &state);
    push(&bounds, &mut creature.velocity, &state);
    creature.eyes_wet = covers_eye(creature.eye(), &state);
    if creature.water > 0.0 {
        if !was_wet && !creature.fresh {
            let note = splash(creature);
            scene.notes.push(note);
        }
        creature.fall = 0.0;
    }
}

fn covers_eye(eye: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> bool {
    let at = eye.map(cell);
    let Some(height) = fluid_height(at, FluidKind::Water, state) else {
        return false;
    };
    let source = fluid_state(state(at)).is_some_and(|fluid| fluid.source);
    let lidded = source && is_face_sturdy(state([at[0], at[1] + 1, at[2]]), Direction::Down);
    let height = if lidded { 1.0 } else { height };
    eye[1] < f64::from(at[1]) + height
}

fn splash(creature: &mut Creature) -> Note {
    let [vx, vy, vz] = creature.velocity;
    let force = (vx * vx * 0.2 + vy * vy + vz * vz * 0.2).sqrt() as f32;
    let note = Note::Sound {
        name: "minecraft:entity.generic.splash",
        volume: (force * 0.2).min(1.0),
        pitch: creature.dice.pitch(1.0, SPLASH_SPREAD),
    };
    let most = 1.0 + creature.build().width * DROPS_PER_BLOCK;
    let drops = (0..).take_while(|&drop| (drop as f32) < most).count();
    for _ in 0..drops * 5 {
        creature.dice.double();
    }
    note
}
