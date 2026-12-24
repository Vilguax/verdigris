use verdigris_protocol::collision::Aabb;

use super::arrival::Moment;
use super::blow::Strife;
use super::creature::{Creature, Note};
use super::herd::{Herd, Kin};
use super::random::Random;
use super::spoils::Toll;
use super::terrain::{Obstacle, Terrain};
use crate::difficulty::Difficulty;
use crate::item_entity::ItemEntities;
use crate::presence::distance_squared;
use crate::rules::Rule;
use crate::sequences::Sequences;
use crate::surroundings::Posture;

const WIDTH: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Passerby {
    pub(crate) id: i32,
    pub(crate) who: u128,
    pub(crate) pos: [f64; 3],
    pub(crate) posture: Posture,
    pub(crate) hands: [i32; 2],
    pub(crate) alive: bool,
    pub(crate) solid: bool,
    pub(crate) hunted: bool,
    pub(crate) discreet: bool,
    pub(crate) drift: [f64; 3],
}

impl Passerby {
    pub(crate) fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.pos;
        [x, y + f64::from(self.posture.eye_height() as f32), z]
    }

    pub(crate) fn height(&self) -> f64 {
        f64::from(self.posture.height() as f32)
    }

    pub(crate) fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let half = f64::from(WIDTH / 2.0);
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + self.height(), z + half],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Scratch {
    pub(crate) obstacles: Vec<Obstacle>,
    pub(crate) ledges: Vec<Obstacle>,
    pub(crate) heights: Vec<f32>,
    pub(crate) neighbors: Vec<usize>,
    pub(crate) seen: Vec<[i32; 3]>,
}

pub(crate) struct Scene<'a, T> {
    pub(crate) terrain: &'a T,
    pub(crate) dice: &'a mut Random,
    pub(crate) players: &'a [Passerby],
    pub(crate) herd: &'a mut Herd,
    pub(crate) notes: &'a mut Vec<Note>,
    pub(crate) strife: &'a mut Strife,
    pub(crate) scratch: &'a mut Scratch,
    pub(crate) seeds: &'a mut u64,
    pub(crate) sequences: &'a Sequences,
    pub(crate) difficulty: Difficulty,
    pub(crate) now: i64,
    pub(crate) moment: &'a Moment,
    pub(crate) litter: &'a ItemEntities,
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn toll(&mut self) -> Toll<'_> {
        Toll {
            notes: self.notes,
            dice: self.dice,
            sequences: self.sequences,
            yields: self.moment.rules.allows(Rule::MobDrops),
        }
    }

    pub(crate) fn state(&self, at: [i32; 3]) -> i32 {
        self.terrain.state(at)
    }

    pub(crate) fn nearest_kin(
        &mut self,
        body: &Creature,
        area: &Aabb,
        suits: impl Fn(&Creature) -> bool,
        nearer: impl Fn(f64, f64) -> bool,
    ) -> Option<Kin> {
        let mut near = std::mem::take(&mut self.scratch.neighbors);
        self.herd.around(area, &mut near);
        let mut best: Option<(f64, Kin)> = None;
        for &slot in &near {
            let Some(other) = self.herd.get(slot) else {
                continue;
            };
            if other.species.name != body.species.name || !other.is_alive() || !suits(other) {
                continue;
            }
            let distance = distance_squared(body.pos, other.pos);
            if nearer(best.map_or(f64::INFINITY, |(closest, _)| closest), distance) {
                best = Some((distance, Kin { slot, id: other.id }));
            }
        }
        self.scratch.neighbors = near;
        best.map(|(_, kin)| kin)
    }
}
