use verdigris_protocol::collision::Aabb;

use super::creature::Note;
use super::herd::Herd;
use super::random::Random;
use super::terrain::{Obstacle, Terrain};

const WIDTH: f32 = 0.6;
const HEIGHT: f32 = 1.8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Passerby {
    pub(crate) pos: [f64; 3],
    pub(crate) solid: bool,
}

impl Passerby {
    pub(crate) fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let half = f64::from(WIDTH / 2.0);
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + f64::from(HEIGHT), z + half],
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
    pub(crate) scratch: &'a mut Scratch,
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn state(&self, at: [i32; 3]) -> i32 {
        self.terrain.state(at)
    }
}
