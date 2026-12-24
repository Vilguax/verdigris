use verdigris_protocol::collision::{Aabb, collision_boxes};
use verdigris_protocol::damage::{CRAMMING, DROWN, IN_WALL, ON_FIRE, OUT_OF_WORLD};
use verdigris_protocol::survival::{ENTITY_EVENT_DROWN_PARTICLES, ENTITY_EVENT_POOF};
use verdigris_protocol::{ItemStack, item_id_of_name};

use super::contact::touch_blocks;
use super::creature::{Creature, Credit, Note, laying_time};
use super::health::Hit;
use super::immersion::soak;
use super::mind::think;
use super::motion::travel;
use super::scene::Scene;
use super::terrain::{Terrain, cells, traits};
use crate::rules::Rule;
use crate::vitals::{
    AIR_RECOVERY, DROWNING_AIR, DROWNING_DAMAGE, MAX_AIR, ON_FIRE_DAMAGE, SUFFOCATION_DAMAGE,
    VANISH_TICKS, VOID_DAMAGE, VOID_Y,
};

const NEAR_SQUARED: f64 = 32.0 * 32.0;
const FAR_SQUARED: f64 = 128.0 * 128.0;
const LONG_IDLE: i32 = 600;
const FORGET_ODDS: i32 = 800;
const VOICE_ODDS: i32 = 1000;
const SLOWEST: f64 = 0.003;
const INPUT_DRAG: f32 = 0.98;
const HEAD_WIDTH: f32 = 0.8;
const HEAD_HEIGHT: f64 = 1.0e-6;
const TOUCHING: f64 = 0.01_f32 as f64;
const SHOVE: f64 = 0.05_f32 as f64;
const CROWD_DAMAGE: f32 = 6.0;
const FLUTTER: f64 = 0.6;
const HEART_PERIOD: i32 = 10;
const EGG_SPREAD: f32 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    Stays,
    Leaves,
    Bursts,
}

pub(crate) fn tick<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) -> Fate {
    scene.rally(creature);
    if is_forgotten(creature, scene) {
        return Fate::Leaves;
    }
    pass(creature, scene)
}

pub(crate) fn pass<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) -> Fate {
    let drift = creature.drift();
    creature.earlier = creature.pos;
    creature.lived = creature.lived.wrapping_add(1);
    creature.now = scene.now;
    creature.difficulty = scene.difficulty;
    if creature.smoulder(scene.notes) {
        creature.turn_trunk();
        return Fate::Bursts;
    }
    if creature.freezes(scene) {
        creature.turn_trunk();
        return Fate::Leaves;
    }
    let fate = live(creature, scene);
    creature.strain();
    if fate == Fate::Stays {
        scene.ram(creature, drift);
        act(creature, scene);
    }
    creature.clings = creature.species.habits.arachnid && creature.bumped;
    creature.turn_trunk();
    creature.rein_in();
    if fate == Fate::Stays && creature.drowns(scene) {
        return Fate::Leaves;
    }
    fate
}

pub(crate) fn is_forgotten<T: Terrain>(creature: &mut Creature, scene: &Scene<'_, T>) -> bool {
    if creature.species.is_barred(scene.difficulty) {
        return true;
    }
    let nearest = scene
        .players
        .iter()
        .map(|player| crate::presence::distance_squared(player.pos, creature.pos))
        .reduce(f64::min);
    let Some(distance) = nearest else {
        return false;
    };
    let kept = creature.care.kept || creature.saddle.mount.is_some();
    if !kept && !creature.lasting && distance > FAR_SQUARED {
        return true;
    }
    if !kept
        && creature.idle > LONG_IDLE
        && creature.dice.bounded(FORGET_ODDS) == 0
        && distance > NEAR_SQUARED
        && !creature.lasting
    {
        return true;
    }
    if distance < NEAR_SQUARED {
        creature.idle = 0;
    }
    false
}

fn live<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) -> Fate {
    soak(creature, scene);
    let in_lava = creature.lava > 0.0 && !creature.fresh;
    if creature.burning > 0 {
        if creature.burning % 20 == 0 && !in_lava {
            suffer(creature, scene, ON_FIRE, ON_FIRE_DAMAGE);
        }
        creature.burning -= 1;
    }
    if in_lava {
        creature.fall *= 0.5;
    }
    if creature.pos[1] < VOID_Y {
        suffer(creature, scene, OUT_OF_WORLD, VOID_DAMAGE);
    }
    if creature.is_alive() {
        if is_stifled(creature, scene) {
            suffer(creature, scene, IN_WALL, SUFFOCATION_DAMAGE);
        }
        breathe(creature, scene);
    }
    creature.guard = (creature.guard - 1).max(0);
    creature.flinch = (creature.flinch - 1).max(0);
    creature.fresh = false;
    if !creature.is_alive() {
        creature.dying += 1;
        if creature.dying >= VANISH_TICKS as i32 {
            scene.notes.push(Note::Status(ENTITY_EVENT_POOF));
            return Fate::Leaves;
        }
        return Fate::Stays;
    }
    creature.credit = creature.credit.and_then(Credit::faded);
    creature.hold_grudge(scene);
    let drawn = creature.dice.bounded(VOICE_ODDS);
    if drawn < creature.silence {
        creature.silence = creature.species.nature.silence();
        if let Some(name) = creature.voice().idle {
            let note = creature.cry(name);
            scene.notes.push(note);
        }
    } else {
        creature.silence += 1;
    }
    Fate::Stays
}

fn suffer<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, kind: i32, amount: f32) {
    scene.hurt(creature, &Hit::of(kind, amount));
}

fn is_stifled<T: Terrain>(creature: &Creature, scene: &Scene<'_, T>) -> bool {
    let half = f64::from(creature.build().width * HEAD_WIDTH) / 2.0;
    let eye = creature.eye();
    let head = Aabb { min: eye, max: eye }.inflate([half, HEAD_HEIGHT / 2.0, half]);
    cells(&head).any(|at| {
        let state = scene.state(at);
        traits(state).stifling
            && collision_boxes(state)
                .iter()
                .any(|part| part.offset(at.map(f64::from)).intersects(&head))
    })
}

fn breathe<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    if !creature.eyes_wet || creature.species.undead {
        creature.air = (creature.air + AIR_RECOVERY).min(MAX_AIR);
        return;
    }
    creature.air -= 1;
    if creature.air <= DROWNING_AIR {
        creature.air = 0;
        scene.notes.push(Note::Status(ENTITY_EVENT_DROWN_PARTICLES));
        suffer(creature, scene, DROWN, DROWNING_DAMAGE);
    }
}

fn act<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    creature.dislikes_light(scene.terrain);
    creature.rearm(scene);
    creature.jump_delay = (creature.jump_delay - 1).max(0);
    for speed in &mut creature.velocity {
        if speed.abs() < SLOWEST {
            *speed = 0.0;
        }
    }
    creature.sideways *= INPUT_DRAG;
    creature.forward *= INPUT_DRAG;
    if creature.is_alive() {
        think(creature, scene);
    } else {
        creature.jumping = false;
        creature.sideways = 0.0;
        creature.forward = 0.0;
    }
    if creature.jumping {
        creature.leap(scene.terrain);
    } else {
        creature.jump_delay = 0;
    }
    travel(creature, scene);
    creature.powdered = false;
    touch_blocks(creature, scene);
    creature.chill(scene);
    shove_neighbors(creature, scene);
    creature.sparkle(scene.notes);
    if creature.is_alive() {
        creature.bask(scene);
        creature.glean(scene);
        creature.rearm(scene);
        grow(creature, scene);
    }
    if creature.age != 0 {
        creature.love = 0;
    }
    if creature.love > 0 {
        creature.love -= 1;
        if creature.love % HEART_PERIOD == 0 {
            for _ in 0..3 {
                creature.dice.gauss();
            }
            for _ in 0..3 {
                creature.dice.double();
            }
        }
    }
    if creature.species.flutters && !creature.on_ground && creature.velocity[1] < 0.0 {
        creature.velocity[1] *= FLUTTER;
    }
    let lays = creature.species.habits.lays && creature.lasting;
    if lays && creature.is_alive() && !creature.is_young() {
        lay(creature, scene);
    }
}

fn lay<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    creature.egg -= 1;
    if creature.egg > 0 {
        return;
    }
    if let Some(egg) = item_id_of_name("minecraft:egg") {
        let (at, stack) = (creature.pos, ItemStack::new(egg, 1));
        scene.notes.push(Note::Drop { at, stack });
    }
    scene.notes.push(Note::Sound {
        name: "minecraft:entity.chicken.egg",
        volume: 1.0,
        pitch: creature.dice.pitch(1.0, EGG_SPREAD),
    });
    creature.egg = laying_time(&mut creature.dice);
}

fn grow<T: Terrain>(creature: &mut Creature, scene: &Scene<'_, T>) {
    match creature.age {
        0 => {}
        age if age < 0 && creature.care.locked => {}
        age if age < 0 => creature.set_age(age + 1, scene.terrain),
        age => creature.age = age - 1,
    }
}

fn shove_neighbors<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    let bounds = creature.bounds();
    let mut neighbors = std::mem::take(&mut scene.scratch.neighbors);
    scene.herd.around(&bounds, &mut neighbors);
    neighbors.retain(|&slot| {
        let other = scene.herd.get(slot);
        other.is_some_and(|other| other.yields(scene.terrain))
    });
    let yields = creature.yields(scene.terrain) && !creature.is_ridden();
    let players = scene
        .players
        .iter()
        .filter(|player| player.solid && player.bounds().intersects(&bounds));
    let crowd = neighbors.len() + players.clone().count();
    let seated = |slot: &&usize| {
        let other = scene.herd.get(**slot);
        other.is_some_and(|other| other.saddle.mount.is_some())
    };
    let afoot = crowd - neighbors.iter().filter(seated).count();
    let most = scene.moment.rules.number(Rule::MaxEntityCramming) as usize;
    if most > 0 && crowd >= most && creature.dice.bounded(4) == 0 && afoot >= most {
        suffer(creature, scene, CRAMMING, CROWD_DAMAGE);
    }
    for &slot in &neighbors {
        if scene.herd.shares_mount(creature, slot) {
            continue;
        }
        if let Some(other) = scene.herd.get_mut(slot)
            && let Some([x, z]) = shove(creature.pos, other.pos)
        {
            if !other.is_ridden() {
                other.pushed(-x, -z);
            }
            if yields {
                creature.pushed(x, z);
            }
        }
    }
    for player in players {
        if yields && let Some([x, z]) = shove(creature.pos, player.pos) {
            creature.pushed(x, z);
        }
    }
    scene.scratch.neighbors = neighbors;
}

fn shove(here: [f64; 3], there: [f64; 3]) -> Option<[f64; 2]> {
    let gap = [here[0] - there[0], here[2] - there[2]];
    let widest = gap[0].abs().max(gap[1].abs());
    if widest < TOUCHING {
        return None;
    }
    let root = widest.sqrt();
    let strength = (1.0 / root).min(1.0);
    Some(gap.map(|side| side / root * strength * SHOVE))
}
