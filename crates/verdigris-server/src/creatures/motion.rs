use verdigris_protocol::collision::{
    Aabb, BlockContact, FluidKind, block_contact, block_friction, block_speed_factor,
};
use verdigris_protocol::footsteps::footstep;
use verdigris_protocol::is_air;
use verdigris_protocol::mth::{cos_wide, sin_wide};

use super::contact::crush_egg;
use super::creature::{Creature, Leg, Note};
use super::health::Hit;
use super::immersion::soak;
use super::scene::{Scene, Scratch};
use super::terrain::{
    EPSILON, Obstacle, Terrain, is_clear, is_dry, obstacles, pack_snow, slide_all, traits,
};
use crate::fall::{Landing, breaks_fall};
use crate::item_physics::{SNOW_CATCH, cell};
use crate::raycast::cast_ray;
use crate::rules::Rule;

const GRAVITY: f64 = 0.08;
const AIR_DRAG: f32 = 0.98;
const GROUND_DRAG: f32 = 0.91;
const STEP_HEIGHT: f32 = 0.6;
const BUMP: f64 = 1.0e-5_f32 as f64;
const FOOTING: f32 = 0.500_001;
const LANDING_DEPTH: f32 = 0.2;
const TOUCHING: f32 = 1.0e-5;
const SOLE: f64 = 1.0e-6;
const LIQUID_PACE: f32 = 0.02;
const AIR_PACE: f32 = 0.02;
const GRIP: f32 = 0.216_000_02;
const PLAIN_GRIP: f32 = 0.6;
const LADDER_SPEED: f64 = 0.15_f32 as f64;
const LADDER_CLIMB: f64 = 0.2;
const LIQUID_DRAG: f64 = 0.8_f32 as f64;
const DEEP_LAVA_DRAG: f64 = 0.5;
const LIQUID_EXIT: f64 = 0.3_f32 as f64;
const LIQUID_LIFT: f64 = 0.04_f32 as f64;
const JUMP_LIFT: f32 = 0.42;
const HONEY_JUMP: f32 = 0.5;
const JUMP_REST: i32 = 10;
const SWEEP: f64 = 8.0;
const STRIDE: f32 = 0.6;
const STEP_VOLUME: f32 = 0.15;
const TRAMPLER: f32 = 0.512;
const TRAMPLE_FALL: f64 = 0.5;
const LANDED_ODDS: i32 = 3;

fn squared(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

impl Creature {
    pub(crate) fn beneath(&self, depth: f32, terrain: &impl Terrain) -> [i32; 3] {
        let [x, y, z] = self.pos;
        let below = cell(y - f64::from(depth));
        let Some(support) = self.support else {
            return [cell(x), below, cell(z)];
        };
        if depth <= TOUCHING {
            return support;
        }
        let holder = traits(terrain.state(support));
        if holder.wall || (holder.fence && depth <= 0.5) {
            support
        } else {
            [support[0], below, support[2]]
        }
    }

    pub(crate) fn yields(&self, terrain: &impl Terrain) -> bool {
        self.is_alive() && !self.is_climbing(terrain)
    }

    fn is_climbing(&self, terrain: &impl Terrain) -> bool {
        if self.species.habits.arachnid {
            self.clings
        } else {
            traits(terrain.state(self.feet())).climbable
        }
    }

    fn drive(&mut self, pace: f32) {
        let mut side = f64::from(self.sideways);
        let mut ahead = f64::from(self.forward);
        let length = side * side + ahead * ahead;
        if length < EPSILON {
            return;
        }
        if length > 1.0 {
            side /= length.sqrt();
            ahead /= length.sqrt();
        }
        side *= f64::from(pace);
        ahead *= f64::from(pace);
        let radians = f64::from(self.yaw * (std::f64::consts::PI / 180.0) as f32);
        let (sine, cosine) = (f64::from(sin_wide(radians)), f64::from(cos_wide(radians)));
        self.velocity[0] += side * cosine - ahead * sine;
        self.velocity[2] += ahead * cosine + side * sine;
    }

    pub(crate) fn leap(&mut self, terrain: &impl Terrain) {
        let level = self.swim_level();
        let depth = if self.lava > 0.0 {
            self.lava
        } else {
            self.water
        };
        if depth > 0.0 && (!self.on_ground || depth > level) {
            self.velocity[1] += LIQUID_LIFT;
        } else if (self.on_ground || depth > 0.0) && self.jump_delay == 0 {
            let here = jump_factor(terrain.state(self.feet()));
            let factor = if here == 1.0 {
                jump_factor(terrain.state(self.beneath(FOOTING, terrain)))
            } else {
                here
            };
            self.velocity[1] = self.velocity[1].max(f64::from(JUMP_LIFT * factor));
            self.jump_delay = JUMP_REST;
        }
    }
}

fn jump_factor(state: i32) -> f32 {
    if block_contact(state) == BlockContact::Honey {
        HONEY_JUMP
    } else {
        1.0
    }
}

pub(crate) fn travel<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    if creature.water > 0.0 {
        wade(creature, scene, FluidKind::Water);
    } else if creature.lava > 0.0 {
        wade(creature, scene, FluidKind::Lava);
    } else {
        walk(creature, scene);
    }
}

fn walk<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    let mut grip = 1.0;
    let mut pace = AIR_PACE;
    if creature.on_ground {
        let footing = scene.state(creature.beneath(FOOTING, scene.terrain));
        grip = 1.0 - (1.0 - block_friction(footing));
        pace = creature.pace;
        if grip > PLAIN_GRIP {
            pace *= GRIP / (grip * grip * grip);
        }
    }
    creature.drive(pace);
    if creature.is_climbing(scene.terrain) {
        creature.fall = 0.0;
        creature.velocity[0] = creature.velocity[0].clamp(-LADDER_SPEED, LADDER_SPEED);
        creature.velocity[2] = creature.velocity[2].clamp(-LADDER_SPEED, LADDER_SPEED);
        creature.velocity[1] = creature.velocity[1].max(-LADDER_SPEED);
    }
    advance(creature, scene);
    if (creature.bumped || creature.jumping) && creature.is_climbing(scene.terrain) {
        creature.velocity[1] = LADDER_CLIMB;
    }
    let drag = f64::from(grip * GROUND_DRAG);
    creature.velocity[0] *= drag;
    creature.velocity[1] = (creature.velocity[1] - GRAVITY) * f64::from(AIR_DRAG);
    creature.velocity[2] *= drag;
}

fn wade<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, kind: FluidKind) {
    let sinking = creature.velocity[1] <= 0.0;
    let start = creature.pos[1];
    creature.drive(LIQUID_PACE);
    advance(creature, scene);
    match kind {
        FluidKind::Water => {
            if creature.bumped && creature.is_climbing(scene.terrain) {
                creature.velocity[1] = LADDER_CLIMB;
            }
            creature.velocity = creature.velocity.map(|part| part * LIQUID_DRAG);
            creature.velocity[1] = sunk(creature.velocity[1], sinking);
        }
        FluidKind::Lava => {
            if creature.lava <= creature.swim_level() {
                creature.velocity[0] *= DEEP_LAVA_DRAG;
                creature.velocity[1] *= LIQUID_DRAG;
                creature.velocity[2] *= DEEP_LAVA_DRAG;
                creature.velocity[1] = sunk(creature.velocity[1], sinking);
            } else {
                creature.velocity = creature.velocity.map(|part| part * DEEP_LAVA_DRAG);
            }
            creature.velocity[1] -= GRAVITY / 4.0;
        }
    }
    if creature.bumped {
        let [vx, vy, vz] = creature.velocity;
        let lifted = vy + f64::from(STEP_HEIGHT) - creature.pos[1] + start;
        let bounds = creature.bounds().offset([vx, lifted, vz]);
        if is_dry(scene.terrain, &bounds) && is_clear(scene.terrain, &bounds) {
            creature.velocity[1] = LIQUID_EXIT;
        }
    }
}

fn sunk(vertical: f64, sinking: bool) -> f64 {
    let weight = GRAVITY / 16.0;
    if sinking && (vertical - 0.005).abs() >= 0.003 && (vertical - weight).abs() < 0.003 {
        -0.003
    } else {
        vertical - weight
    }
}

fn surround(creature: &Creature, terrain: &impl Terrain, area: &Aabb, found: &mut Vec<Obstacle>) {
    obstacles(terrain, area, found);
    if creature.fall > SNOW_CATCH {
        pack_snow(terrain, area, found);
    }
}

fn possible<T: Terrain>(
    creature: &Creature,
    terrain: &T,
    wanted: [f64; 3],
    scratch: &mut Scratch,
) -> [f64; 3] {
    let bounds = creature.bounds();
    if squared(wanted) == 0.0 {
        return wanted;
    }
    surround(
        creature,
        terrain,
        &bounds.expand_towards(wanted),
        &mut scratch.obstacles,
    );
    let plain = slide_all(bounds, &scratch.obstacles, wanted);
    let landed = plain[1] != wanted[1] && wanted[1] < 0.0;
    let hindered = plain[0] != wanted[0] || plain[2] != wanted[2];
    if !hindered || !(landed || creature.on_ground) {
        return plain;
    }
    let base = if landed {
        bounds.offset([0.0, plain[1], 0.0])
    } else {
        bounds
    };
    let mut reach = base.expand_towards([wanted[0], f64::from(STEP_HEIGHT), wanted[2]]);
    if !landed {
        reach = reach.expand_towards([0.0, -BUMP, 0.0]);
    }
    surround(creature, terrain, &reach, &mut scratch.ledges);
    let level = plain[1] as f32;
    scratch.heights.clear();
    for ledge in &scratch.ledges {
        for height in ledge.heights() {
            let height = (height - base.min[1]) as f32;
            if height < 0.0 || height == level {
                continue;
            }
            if height > STEP_HEIGHT {
                break;
            }
            scratch.heights.push(height);
        }
    }
    scratch.heights.sort_by(f32::total_cmp);
    scratch.heights.dedup();
    let advance = |step: [f64; 3]| step[0] * step[0] + step[2] * step[2];
    for &height in &scratch.heights {
        let raised = [wanted[0], f64::from(height), wanted[2]];
        let step = slide_all(base, &scratch.ledges, raised);
        if advance(step) > advance(plain) {
            return [step[0], step[1] - (bounds.min[1] - base.min[1]), step[2]];
        }
    }
    plain
}

fn nearest_support(creature: &Creature, terrain: &impl Terrain, sole: &Aabb) -> Option<[i32; 3]> {
    let mut under = Vec::new();
    surround(creature, terrain, sole, &mut under);
    let distance = |at: [i32; 3]| {
        let gap = |axis: usize| f64::from(at[axis]) + 0.5 - creature.pos[axis];
        squared([gap(0), gap(1), gap(2)])
    };
    let rank = |[x, y, z]: [i32; 3]| [y, z, x];
    under
        .into_iter()
        .map(|obstacle| (distance(obstacle.at), obstacle.at))
        .reduce(|best, next| {
            if next.0 < best.0 || (next.0 == best.0 && rank(next.1) > rank(best.1)) {
                next
            } else {
                best
            }
        })
        .map(|(_, at)| at)
}

fn find_support(creature: &mut Creature, terrain: &impl Terrain, moved: [f64; 3]) {
    if !creature.on_ground {
        creature.support = None;
        creature.unsupported = false;
        return;
    }
    let mut sole = creature.bounds();
    sole.max[1] = sole.min[1];
    sole.min[1] -= SOLE;
    let mut found = nearest_support(creature, terrain, &sole);
    if found.is_none() && !creature.unsupported {
        let behind = sole.offset([-moved[0], 0.0, -moved[2]]);
        found = nearest_support(creature, terrain, &behind);
    }
    creature.unsupported = found.is_none();
    creature.support = found;
}

fn softened(terrain: &impl Terrain, from: [f64; 3], moved: [f64; 3]) -> bool {
    let length = squared(moved).sqrt().min(SWEEP);
    let read = |at: verdigris_protocol::BlockPos| terrain.state([at.x, at.y, at.z]);
    let soft = |state: i32| traits(state).fluid == Some(FluidKind::Water) || breaks_fall(state);
    cast_ray(from, moved, length, read, soft).is_some()
}

fn advance<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>) {
    let mut wanted = creature.velocity;
    if let Some(grip) = creature.stuck.take()
        && squared(grip) > EPSILON
    {
        wanted = std::array::from_fn(|axis| wanted[axis] * grip[axis]);
        creature.velocity = [0.0; 3];
    }
    let moved = possible(creature, scene.terrain, wanted, scene.scratch);
    let reach = squared(moved);
    if reach > EPSILON || squared(wanted) - reach < EPSILON {
        if creature.fall != 0.0 && reach >= 1.0 && softened(scene.terrain, creature.pos, moved) {
            creature.fall = 0.0;
        }
        let from = creature.pos;
        creature.pos = std::array::from_fn(|axis| from[axis] + moved[axis]);
        creature.trail.push(Leg {
            from,
            to: creature.pos,
            wanted: Some(wanted),
        });
    }
    let stopped = |axis: usize| (moved[axis] - wanted[axis]).abs() >= BUMP;
    creature.bumped = stopped(0) || stopped(2);
    let halted = moved[1] != wanted[1];
    creature.on_ground = halted && wanted[1] < 0.0;
    find_support(creature, scene.terrain, moved);
    let landing = scene.state(creature.beneath(LANDING_DEPTH, scene.terrain));
    measure_fall(creature, scene, moved[1], landing);
    for axis in [0, 2] {
        if stopped(axis) {
            creature.velocity[axis] = 0.0_f64.copysign(-creature.velocity[axis]);
        }
    }
    if halted {
        creature.velocity[1] = rebound(creature, moved[1], landing);
    }
    stride(creature, scene, moved);
    let factor = f64::from(speed_factor(creature, scene.terrain));
    creature.velocity[0] *= factor;
    creature.velocity[2] *= factor;
}

fn rebound(creature: &Creature, moved: f64, landing: i32) -> f64 {
    let speed = creature.velocity[1];
    match traits(landing).bounce {
        Some(strength) if creature.on_ground && -speed > GRAVITY => {
            let part = moved / speed;
            (part * GRAVITY - speed)
                * (1.0 + part * (f64::from(AIR_DRAG) - 1.0))
                * f64::from(strength)
        }
        _ => 0.0,
    }
}

fn speed_factor(creature: &Creature, terrain: &impl Terrain) -> f32 {
    let here = terrain.state(creature.feet());
    let factor = block_speed_factor(here);
    if factor != 1.0 || traits(here).fluid == Some(FluidKind::Water) {
        factor
    } else {
        block_speed_factor(terrain.state(creature.beneath(FOOTING, terrain)))
    }
}

fn stride<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, moved: [f64; 3]) {
    let underfoot = scene.state(creature.beneath(TOUCHING, scene.terrain));
    let climbing = creature.is_climbing(scene.terrain);
    let length = if climbing {
        squared(moved).sqrt()
    } else {
        (moved[0] * moved[0] + moved[2] * moved[2]).sqrt()
    };
    creature.stride += length as f32 * STRIDE;
    if creature.stride <= creature.next_stride || is_air(underfoot) {
        return;
    }
    creature.next_stride = (creature.stride as i32 + 1) as f32;
    if creature.on_ground || climbing {
        let own = creature.voice().step.map(|name| (name, 1.0, 1.0));
        let heard = || footstep(underfoot).map(|on| (on.sound.as_str(), on.volume, on.pitch));
        if let Some((name, volume, pitch)) = own.or_else(heard) {
            scene.notes.push(Note::Sound {
                name,
                volume: volume * STEP_VOLUME,
                pitch,
            });
        }
    } else if creature.water > 0.0 {
        let [vx, vy, vz] = creature.velocity;
        let effort = (vx * vx * 0.2 + vy * vy + vz * vz * 0.2).sqrt() as f32;
        scene.notes.push(Note::Sound {
            name: creature.species.nature.swim(),
            volume: (effort * 0.35).min(1.0),
            pitch: creature.dice.pitch(1.0, 0.4),
        });
    }
}

fn measure_fall<T: Terrain>(
    creature: &mut Creature,
    scene: &mut Scene<'_, T>,
    dropped: f64,
    landing: i32,
) {
    if creature.water <= 0.0 {
        soak(creature, scene);
    }
    if creature.water <= 0.0 && dropped < 0.0 {
        creature.fall -= f64::from(dropped as f32);
    }
    if !creature.on_ground {
        return;
    }
    let height = std::mem::take(&mut creature.fall);
    if height <= 0.0 {
        return;
    }
    if verdigris_protocol::state_to_block(landing).name == "minecraft:farmland" {
        trample(creature, scene, height);
    }
    if !creature.species.habits.spares_eggs {
        let egg = creature.beneath(LANDING_DEPTH, scene.terrain);
        crush_egg(scene, egg, LANDED_ODDS);
    }
    let landed = Landing::on(landing);
    let damage = landed.damage(height);
    if damage > 0.0 && !creature.species.flutters {
        let hit = Hit::of(landed.kind, damage as f32);
        scene.hurt(creature, &hit);
    }
    if creature.species.habits.swells {
        creature.fuse.jolt(height);
    }
}

fn trample<T: Terrain>(creature: &mut Creature, scene: &mut Scene<'_, T>, height: f64) {
    let build = creature.build();
    let heavy = build.width * build.width * build.height > TRAMPLER;
    let slight = f64::from(scene.dice.float()) >= height - TRAMPLE_FALL;
    if slight || !heavy || !scene.moment.rules.allows(Rule::MobGriefing) {
        return;
    }
    let Some(dirt) = verdigris_protocol::default_state_of_name("minecraft:dirt") else {
        return;
    };
    let at = creature.beneath(LANDING_DEPTH, scene.terrain);
    scene.terrain.place(at, dirt);
    let top = f64::from(at[1] + 1);
    let area = Aabb {
        min: at.map(f64::from),
        max: at.map(|side| f64::from(side + 1)),
    };
    let raised = |y: f64| y + (1.0 + (top - (y + 1.0)));
    if creature.bounds().intersects(&area) {
        let from = creature.pos;
        creature.pos[1] = raised(from[1]);
        creature.trail.push(Leg {
            from,
            to: creature.pos,
            wanted: None,
        });
    }
    let mut buried = std::mem::take(&mut scene.scratch.neighbors);
    scene.herd.around(&area, &mut buried);
    for &slot in &buried {
        if let Some(mut other) = scene.herd.take(slot) {
            other.pos[1] = raised(other.pos[1]);
            scene.herd.put_back(slot, other);
        }
    }
    scene.scratch.neighbors = buried;
}
