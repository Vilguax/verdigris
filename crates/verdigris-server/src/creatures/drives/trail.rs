use crate::creatures::creature::Creature;
use crate::creatures::herd::Kin;
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::Drive;
use crate::presence::distance_squared;

const AREA: [f64; 3] = [8.0, 4.0, 8.0];
const NEAR_SQUARED: f64 = 9.0;
const FAR_SQUARED: f64 = 256.0;
const PERIOD: i32 = 5;

#[derive(Debug, Clone)]
pub(crate) struct Trail {
    pace: f64,
    parent: Option<Kin>,
    wait: i32,
}

impl Trail {
    pub(crate) fn new(pace: f64) -> Self {
        Trail {
            pace,
            parent: None,
            wait: 0,
        }
    }

    fn parent_place<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> Option<[f64; 3]> {
        let parent = being.scene.herd.find(self.parent.as_mut()?)?;
        parent.is_alive().then_some(parent.pos)
    }
}

impl Drive for Trail {
    const HOLDS: &'static [usize] = &[];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let body = &*being.body;
        if !body.is_young() {
            return false;
        }
        let area = body.bounds().inflate(AREA);
        let suits = |other: &Creature| !other.is_young();
        let near = |best: f64, distance: f64| distance <= best;
        self.parent = being.scene.nearest_kin(body, &area, suits, near);
        self.parent_place(being)
            .is_some_and(|place| distance_squared(being.body.pos, place) >= NEAR_SQUARED)
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        being.body.is_young()
            && self.parent_place(being).is_some_and(|place| {
                let distance = distance_squared(being.body.pos, place);
                (NEAR_SQUARED..=FAR_SQUARED).contains(&distance)
            })
    }

    fn start<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.wait = 0;
    }

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.parent = None;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.wait -= 1;
        if self.wait > 0 {
            return;
        }
        self.wait = PERIOD;
        if let Some(place) = self.parent_place(being) {
            being.follow(place, self.pace);
        }
    }
}
