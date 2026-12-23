use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::damage::{TAG_PANIC_CAUSES, has_damage_tag};

use crate::creatures::mind::Being;
use crate::creatures::terrain::{Terrain, traits};
use crate::creatures::urges::{Drive, MOVE};
use crate::creatures::wander::{Aim, random_spot};

const MEMORY: i64 = 40;
const FLIGHT: i32 = 5;
const FLIGHT_RISE: i32 = 4;
const WATER_REACH: i32 = 5;
const WATER_RISE: i32 = 1;

#[derive(Debug, Clone)]
pub(crate) struct Panic {
    pace: f64,
    refuge: [f64; 3],
}

impl Panic {
    pub(crate) fn new(pace: f64) -> Self {
        Panic {
            pace,
            refuge: [0.0; 3],
        }
    }
}

fn nearby_water(terrain: &impl Terrain, [x, y, z]: [i32; 3]) -> Option<[i32; 3]> {
    if traits(terrain.state([x, y, z])).shaped {
        return None;
    }
    let is_water = |at: &[i32; 3]| traits(terrain.state(*at)).fluid == Some(FluidKind::Water);
    (0..=2 * WATER_REACH + WATER_RISE).find_map(|depth| {
        let wide = WATER_REACH.min(depth);
        (-wide..=wide).find_map(|dx| {
            let tall = WATER_RISE.min(depth - dx.abs());
            (-tall..=tall).find_map(|dy| {
                let dz = depth - dx.abs() - dy.abs();
                let sides = [dz, -dz].map(|dz| [x + dx, y + dy, z + dz]);
                sides
                    .into_iter()
                    .filter(|_| dz <= WATER_REACH)
                    .find(is_water)
            })
        })
    })
}

impl Drive for Panic {
    const HOLDS: &'static [usize] = &[MOVE];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let body = &mut *being.body;
        let frightened = body.wound.is_some_and(|(kind, at)| {
            being.scene.now - at <= MEMORY && has_damage_tag(kind, TAG_PANIC_CAUSES)
        });
        if !frightened {
            return false;
        }
        let terrain = being.scene.terrain;
        let water = (body.burning > 0)
            .then(|| nearby_water(terrain, body.feet()))
            .flatten();
        let refuge = match water {
            Some(at) => Some(at.map(f64::from)),
            None => random_spot(body, terrain, Aim::Anywhere, FLIGHT, FLIGHT_RISE),
        };
        self.refuge = refuge.unwrap_or(self.refuge);
        refuge.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        !being.limbs.navigator.is_done()
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.go(self.refuge, self.pace);
    }
}
