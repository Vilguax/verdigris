use verdigris_protocol::ItemStack;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat_tables::{Operation, SwingStyle};

use super::care::Care;
use super::coat::Coat;
use super::fiend::Fiend;
use super::fuse::Fuse;
use super::gear::Gear;
use super::mind::{Limbs, Mind};
use super::quarry::Hunt;
use super::random::Random;
use super::saddle::Saddle;
use super::species::{Build, Nature, Species, Voice};
use super::terrain::{EPSILON, Obstacle, Terrain, obstacles};
use super::urges::Urges;
use crate::attributes::{Attribute, Attributes, Modifier};
use crate::difficulty::Difficulty;
use crate::item_physics::{Body, cell};
use crate::vitals::{DamageSource, MAX_AIR};

const YOUNG_PITCH: f32 = 1.5;
const ADULT_PITCH: f32 = 1.0;
const PITCH_SPREAD: f32 = 0.2;
const SWIM_LEVEL: f64 = 0.4;
const FIRST_STRIDE: f32 = 1.0;
const GROWTH_SLACK: f64 = 1.0e-6;
const TRUNK_TWIST: f32 = 75.0;
const GLANCE: f32 = 15.0;
const STILL_TICKS: i32 = 10;
const MOVED_SQUARED: f32 = 2.500_000_3e-7;
const LAYING_PERIOD: i32 = 6000;
const SMALL: &str = "minecraft:baby";
const SMALL_HASTE: f64 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Note {
    Sound {
        name: &'static str,
        volume: f32,
        pitch: f32,
    },
    EggCrack {
        at: [i32; 3],
        pitch: f32,
    },
    Clad(String),
    Status(i8),
    Swing(SwingStyle),
    Hurt(DamageSource),
    Event {
        kind: i32,
        at: [i32; 3],
        data: i32,
    },
    Crack {
        at: [i32; 3],
        stage: i8,
    },
    Drop {
        at: [f64; 3],
        stack: ItemStack,
    },
    Orb {
        at: [f64; 3],
        value: i32,
        lane: Option<i32>,
    },
    Fling {
        at: [f64; 3],
        push: [f64; 3],
        stack: ItemStack,
    },
    Spark {
        particle: i32,
        at: [f64; 3],
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Marks {
    pub(crate) coat: Coat,
    pub(crate) left_handed: bool,
    pub(crate) loots: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Credit {
    pub(crate) player: u128,
    pub(crate) left: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Leg {
    pub(crate) from: [f64; 3],
    pub(crate) to: [f64; 3],
    pub(crate) wanted: Option<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub(crate) struct Creature {
    pub(crate) id: i32,
    pub(crate) species: &'static Species,
    pub(crate) mind: Option<Box<Mind>>,
    pub(crate) lived: i32,
    pub(crate) pos: [f64; 3],
    pub(crate) earlier: [f64; 3],
    pub(crate) velocity: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) head: f32,
    pub(crate) trunk: f32,
    head_mark: f32,
    still: i32,
    pub(crate) on_ground: bool,
    pub(crate) bumped: bool,
    pub(crate) clings: bool,
    pub(crate) support: Option<[i32; 3]>,
    pub(crate) unsupported: bool,
    pub(crate) water: f64,
    pub(crate) lava: f64,
    pub(crate) eyes_wet: bool,
    pub(crate) powdered: bool,
    pub(crate) stuck: Option<[f64; 3]>,
    pub(crate) fall: f64,
    pub(crate) stride: f32,
    pub(crate) next_stride: f32,
    pub(crate) trail: Vec<Leg>,
    pub(crate) dice: Random,
    pub(crate) fresh: bool,
    pub(crate) age: i32,
    small: bool,
    pub(crate) love: i32,
    pub(crate) egg: i32,
    pub(crate) care: Care,
    pub(crate) health: f32,
    pub(crate) burning: i32,
    pub(crate) frost: i32,
    pub(crate) air: i32,
    pub(crate) guard: i32,
    pub(crate) flinch: i32,
    pub(crate) credit: Option<Credit>,
    pub(crate) last_blow: f32,
    pub(crate) wound: Option<(i32, i64)>,
    pub(crate) now: i64,
    pub(crate) difficulty: Difficulty,
    pub(crate) dying: i32,
    pub(crate) silence: i32,
    pub(crate) jumping: bool,
    pub(crate) jump_delay: i32,
    pub(crate) forward: f32,
    pub(crate) sideways: f32,
    pub(crate) pace: f32,
    pub(crate) idle: i32,
    pub(crate) lasting: bool,
    pub(crate) shoved: bool,
    pub(crate) jolted: bool,
    pub(crate) attributes: Attributes,
    pub(crate) gear: Gear,
    pub(crate) rearmed: bool,
    pub(crate) fiend: Fiend,
    pub(crate) fuse: Fuse,
    pub(crate) hunt: Hunt,
    pub(crate) marks: Marks,
    pub(crate) saddle: Saddle,
}

pub(crate) fn wrap(degrees: f32) -> f32 {
    let mut turned = degrees % 360.0;
    if turned >= 180.0 {
        turned -= 360.0;
    }
    if turned < -180.0 {
        turned += 360.0;
    }
    turned
}

pub(crate) fn toward(from: f32, to: f32, most: f32) -> f32 {
    from + wrap(to - from).clamp(-most, most)
}

pub(crate) fn held(value: f32, around: f32, most: f32) -> f32 {
    around - wrap(around - value).clamp(-most, most)
}

fn bounds_of(build: &Build, [x, y, z]: [f64; 3]) -> Aabb {
    let half = f64::from(build.width / 2.0);
    Aabb {
        min: [x - half, y, z - half],
        max: [x + half, y + f64::from(build.height), z + half],
    }
}

pub(crate) fn laying_time(dice: &mut Random) -> i32 {
    dice.bounded(LAYING_PERIOD) + LAYING_PERIOD
}

impl Credit {
    pub(crate) fn faded(self) -> Option<Self> {
        let left = self.left - 1;
        (left > 0).then_some(Credit { left, ..self })
    }
}

impl Creature {
    pub(crate) fn new(species: &'static Species, pos: [f64; 3], yaw: f32, dice: Random) -> Self {
        let mut dice = dice;
        let egg = if species.habits.lays {
            laying_time(&mut dice)
        } else {
            0
        };
        let mind = Mind {
            targets: Urges::new((species.habits.hunts)()),
            urges: Urges::new((species.habits.urges)()),
            limbs: Limbs::default(),
        };
        let attributes = Attributes::with_bases(species.bases);
        Creature {
            id: 0,
            species,
            mind: Some(Box::new(mind)),
            lived: 0,
            pos,
            earlier: pos,
            velocity: [0.0; 3],
            yaw,
            pitch: 0.0,
            head: yaw,
            trunk: yaw,
            head_mark: 0.0,
            still: 0,
            on_ground: false,
            bumped: false,
            clings: false,
            support: None,
            unsupported: false,
            water: 0.0,
            lava: 0.0,
            eyes_wet: false,
            powdered: false,
            stuck: None,
            fall: 0.0,
            stride: 0.0,
            next_stride: FIRST_STRIDE,
            trail: Vec::new(),
            dice,
            fresh: true,
            age: 0,
            small: false,
            love: 0,
            egg,
            care: Care::default(),
            health: attributes.value(Attribute::MaxHealth) as f32,
            burning: 0,
            frost: 0,
            air: MAX_AIR,
            guard: 0,
            flinch: 0,
            credit: None,
            last_blow: 0.0,
            wound: None,
            now: 0,
            difficulty: Difficulty::Normal,
            dying: 0,
            silence: 0,
            jumping: false,
            jump_delay: 0,
            forward: 0.0,
            sideways: 0.0,
            pace: 0.0,
            idle: 0,
            lasting: species.nature == Nature::Animal,
            shoved: false,
            jolted: false,
            attributes,
            gear: Gear::default(),
            rearmed: false,
            fiend: Fiend::default(),
            fuse: Fuse::default(),
            hunt: Hunt::default(),
            marks: Marks {
                coat: species.attire.plain(),
                left_handed: false,
                loots: false,
            },
            saddle: Saddle::default(),
        }
    }

    pub(crate) fn range(&self) -> f64 {
        self.attributes.value(Attribute::FollowRange)
    }

    pub(crate) fn speed(&self) -> f64 {
        self.attributes.value(Attribute::MovementSpeed)
    }

    pub(crate) fn most_health(&self) -> f32 {
        self.attributes.value(Attribute::MaxHealth) as f32
    }

    pub(crate) fn is_young(&self) -> bool {
        self.small || self.age < 0
    }

    pub(crate) fn is_small(&self) -> bool {
        self.small
    }

    pub(crate) fn set_small(&mut self, small: bool) {
        self.small = small;
        let haste = Modifier {
            attribute: Attribute::MovementSpeed,
            id: SMALL.to_owned(),
            amount: SMALL_HASTE,
            operation: Operation::AddMultipliedBase,
        };
        self.attributes.toggle(small, haste);
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.health > 0.0
    }

    pub(crate) fn build(&self) -> &'static Build {
        if self.is_young() {
            &self.species.young
        } else {
            &self.species.adult
        }
    }

    pub(crate) fn voice(&self) -> &'static Voice {
        self.species.voice(self.is_young(), self.marks.coat.tone)
    }

    pub(crate) fn bounds(&self) -> Aabb {
        bounds_of(self.build(), self.pos)
    }

    pub(crate) fn shown(&self) -> Body {
        let mut body = Body::new(self.pos, self.velocity);
        body.on_ground = self.on_ground;
        body
    }

    pub(crate) fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.pos;
        [x, y + f64::from(self.build().eye), z]
    }

    pub(crate) fn drift(&self) -> [f64; 3] {
        std::array::from_fn(|axis| self.pos[axis] - self.earlier[axis])
    }

    pub(crate) fn feet(&self) -> [i32; 3] {
        self.pos.map(cell)
    }

    pub(crate) fn swim_level(&self) -> f64 {
        if f64::from(self.build().eye) < SWIM_LEVEL {
            0.0
        } else {
            SWIM_LEVEL
        }
    }

    pub(crate) fn cry(&mut self, name: &'static str) -> Note {
        let base = if self.is_young() {
            YOUNG_PITCH
        } else {
            ADULT_PITCH
        };
        Note::Sound {
            name,
            volume: self.species.volume,
            pitch: self.dice.pitch(base, PITCH_SPREAD),
        }
    }

    pub(crate) fn is_in_liquid(&self) -> bool {
        self.water > 0.0 || self.lava > 0.0
    }

    pub(crate) fn turn(&mut self, yaw: f32) {
        (self.yaw, self.head, self.trunk) = (yaw, yaw, yaw);
    }

    pub(crate) fn pushed(&mut self, x: f64, z: f64) {
        self.velocity[0] += x;
        self.velocity[2] += z;
        self.shoved = true;
    }

    pub(crate) fn turn_trunk(&mut self) {
        let dx = self.pos[0] - self.earlier[0];
        let dz = self.pos[2] - self.earlier[2];
        if (dx * dx + dz * dz) as f32 > MOVED_SQUARED {
            self.trunk = self.yaw;
            self.head = held(self.head, self.trunk, TRUNK_TWIST);
            self.head_mark = self.head;
            self.still = 0;
        } else if (self.head - self.head_mark).abs() > GLANCE {
            self.still = 0;
            self.head_mark = self.head;
            self.trunk = held(self.trunk, self.head, TRUNK_TWIST);
        } else {
            self.still += 1;
            if self.still > STILL_TICKS {
                let settled = ((self.still - STILL_TICKS) as f32 / 10.0).clamp(0.0, 1.0);
                self.trunk = held(self.trunk, self.head, TRUNK_TWIST * (1.0 - settled));
            }
        }
    }

    pub(crate) fn set_age(&mut self, age: i32, terrain: &impl Terrain) {
        let before = self.build();
        self.age = age;
        let after = self.build();
        if after.width > before.width && !self.fresh {
            self.recentre(before, after, terrain);
        }
    }

    fn recentre(&mut self, before: &Build, after: &Build, terrain: &impl Terrain) {
        let [x, y, z] = self.pos;
        let middle = [x, y + f64::from(before.height) / 2.0, z];
        let widened = f64::from((after.width - before.width).max(0.0)) + GROWTH_SLACK;
        let raised = f64::from((after.height - before.height).max(0.0)) + GROWTH_SLACK;
        let tall = [after.width, after.height, after.width];
        if let Some(free) = free_point(middle, [widened, raised, widened], tall, terrain) {
            self.pos = [free[0], free[1] - f64::from(after.height) / 2.0, free[2]];
            return;
        }
        let low = [after.width, before.height, after.width];
        if let Some(free) = free_point(middle, [widened, GROWTH_SLACK, widened], low, terrain) {
            let foot = free[1] - f64::from(before.height) / 2.0 + GROWTH_SLACK;
            self.pos = [free[0], foot, free[2]];
        }
    }
}

fn free_point(
    middle: [f64; 3],
    spread: [f64; 3],
    size: [f32; 3],
    terrain: &impl Terrain,
) -> Option<[f64; 3]> {
    let half = size.map(|side| f64::from(side) / 2.0);
    let zone = Aabb {
        min: std::array::from_fn(|axis| middle[axis] - spread[axis] / 2.0),
        max: std::array::from_fn(|axis| middle[axis] + spread[axis] / 2.0),
    };
    let mut around: Vec<Obstacle> = Vec::new();
    obstacles(terrain, &zone.inflate(half), &mut around);
    let blocked: Vec<Aabb> = around
        .iter()
        .flat_map(Obstacle::parts)
        .map(|part| part.inflate(half))
        .collect();
    let cuts: [Vec<f64>; 3] = std::array::from_fn(|axis| {
        let mut cuts: Vec<f64> = blocked
            .iter()
            .flat_map(|part| [part.min[axis], part.max[axis]])
            .filter(|cut| (zone.min[axis] + EPSILON..zone.max[axis] - EPSILON).contains(cut))
            .chain([zone.min[axis], zone.max[axis]])
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts
    });
    let mut best: Option<(f64, [f64; 3])> = None;
    for y in cuts[1].windows(2) {
        for x in cuts[0].windows(2) {
            for z in cuts[2].windows(2) {
                let sides = [x, y, z];
                let centre = sides.map(|side| (side[0] + side[1]) / 2.0);
                let taken = blocked.iter().any(|part| {
                    (0..3).all(|axis| (part.min[axis]..part.max[axis]).contains(&centre[axis]))
                });
                if taken {
                    continue;
                }
                let near: [f64; 3] =
                    std::array::from_fn(|axis| middle[axis].clamp(sides[axis][0], sides[axis][1]));
                let distance: f64 = (0..3).map(|axis| (near[axis] - middle[axis]).powi(2)).sum();
                if best.is_none_or(|(closest, _)| distance < closest) {
                    best = Some((distance, near));
                }
            }
        }
    }
    best.map(|(_, near)| near)
}
