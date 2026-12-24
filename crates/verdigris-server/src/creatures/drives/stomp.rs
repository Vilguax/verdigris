use verdigris_protocol::{AIR_STATE, is_air};

use crate::creatures::contact::is_egg;
use crate::creatures::creature::Note;
use crate::creatures::footing::{above, below};
use crate::creatures::mind::Being;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, JUMP, MOVE};
use crate::presence::distance_squared;
use crate::rules::Rule;

const RANGE: i32 = 24;
const RISES: [i32; 7] = [0, 1, -1, 2, -2, 3, -3];
const LEAST_WAIT: i32 = 200;
const FOUND_WAIT: i32 = 10;
const PATIENCE: i32 = 1200;
const REPLOT: i32 = 40;
const CLOSE: f64 = 1.14;
const BOUNCE: f64 = 0.3;
const CRUNCH: i32 = 6;
const LAST_STOMP: i32 = 60;
const SHARDS: usize = 60;
const LANDED: f64 = 1.0;

#[derive(Debug, Clone)]
pub(crate) struct Stomp {
    pace: f64,
    egg: [i32; 3],
    wait: i32,
    tries: i32,
    stay: i32,
    stomps: i32,
}

impl Stomp {
    pub(crate) fn new(pace: f64) -> Self {
        Stomp {
            pace,
            egg: [0; 3],
            wait: 0,
            tries: 0,
            stay: 0,
            stomps: 0,
        }
    }

    fn walk<T: Terrain>(&self, being: &mut Being<'_, '_, T>) {
        let [x, y, z] = above(self.egg).map(f64::from);
        being.go([x + 0.5, y, z + 0.5], self.pace);
    }

    fn stomp<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>, at: [i32; 3]) {
        let body = &mut *being.body;
        if self.stomps > 0 {
            body.velocity[1] = BOUNCE;
            for _ in 0..3 {
                body.dice.float();
            }
        }
        if self.stomps % 2 == 0 {
            body.velocity[1] = -BOUNCE;
            if self.stomps % CRUNCH == 0 {
                being.scene.notes.push(Note::Sound {
                    name: "minecraft:entity.zombie.destroy_egg",
                    volume: 0.5,
                    pitch: 0.9 + body.dice.float() * 0.2,
                });
            }
        }
        if self.stomps > LAST_STOMP {
            being.scene.terrain.place(at, i32::from(AIR_STATE));
            for _ in 0..SHARDS {
                body.dice.gauss();
            }
            being.scene.crack_egg(at);
        }
        self.stomps += 1;
    }
}

fn is_ripe(terrain: &impl Terrain, at: [i32; 3]) -> bool {
    is_egg(terrain.state(at))
        && is_air(terrain.state(above(at)))
        && is_air(terrain.state(above(above(at))))
}

fn outward(ring: i32) -> impl Iterator<Item = i32> {
    std::iter::once(0).chain((1..=ring).flat_map(|side| [side, -side]))
}

fn nearby_egg(terrain: &impl Terrain, [x, y, z]: [i32; 3]) -> Option<[i32; 3]> {
    RISES.into_iter().find_map(|rise| {
        (0..RANGE).find_map(|ring| {
            outward(ring).find_map(|dx| {
                let inner = dx.abs() < ring;
                outward(ring)
                    .filter(|dz| !inner || dz.abs() == ring)
                    .map(|dz| [x + dx, y + rise - 1, z + dz])
                    .find(|&at| is_ripe(terrain, at))
            })
        })
    })
}

fn underfoot(terrain: &impl Terrain, foot: [i32; 3]) -> Option<[i32; 3]> {
    let [x, y, z] = foot;
    let near = [
        foot,
        below(foot),
        [x - 1, y, z],
        [x + 1, y, z],
        [x, y, z - 1],
        [x, y, z + 1],
        [x, y - 2, z],
    ];
    near.into_iter().find(|&at| is_egg(terrain.state(at)))
}

impl Drive for Stomp {
    const HOLDS: &'static [usize] = &[MOVE, JUMP];
    const RESTLESS: bool = true;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if !being.scene.moment.rules.allows(Rule::MobGriefing) {
            return false;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        let egg = nearby_egg(being.scene.terrain, being.body.feet());
        self.wait = if egg.is_some() {
            FOUND_WAIT
        } else {
            (LEAST_WAIT + being.body.dice.bounded(LEAST_WAIT) + 1) / 2
        };
        self.egg = egg.unwrap_or(self.egg);
        egg.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        (-self.stay..=PATIENCE).contains(&self.tries) && is_ripe(being.scene.terrain, self.egg)
    }

    fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        self.walk(being);
        let dice = &mut being.body.dice;
        let spread = dice.bounded(PATIENCE) + PATIENCE;
        self.stay = dice.bounded(spread) + PATIENCE;
        (self.tries, self.stomps) = (0, 0);
    }

    fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        being.body.fall = LANDED;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let middle = above(self.egg).map(|side| f64::from(side) + 0.5);
        if distance_squared(middle, being.body.pos) >= CLOSE * CLOSE {
            self.tries += 1;
            if self.tries % REPLOT == 0 {
                self.walk(being);
            }
            return;
        }
        self.tries -= 1;
        if let Some(at) = underfoot(being.scene.terrain, being.body.feet()) {
            self.stomp(being, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::creatures::stage::Stage;

    #[test]
    fn l_oeuf_choisi_est_le_plus_proche_a_decouvert() {
        let feet = [0, 64, 0];
        for (blocks, chosen) in [
            (json!({"turtle_egg": "3 63 0 -2 63 1"}), Some([-2, 63, 1])),
            (json!({"turtle_egg": "2 63 0 -2 63 0"}), Some([2, 63, 0])),
            (json!({"turtle_egg": "3 63 0", "stone": "3 64 0"}), None),
            (json!({"turtle_egg": "3 63 0", "stone": "3 65 0"}), None),
            (
                json!({"turtle_egg": "3 63 0", "stone": "3 66 0"}),
                Some([3, 63, 0]),
            ),
            (json!({"turtle_egg": "1 66 0 5 63 0"}), Some([5, 63, 0])),
            (json!({"turtle_egg": "23 63 23"}), Some([23, 63, 23])),
            (json!({"turtle_egg": "24 63 0"}), None),
            (json!({"turtle_egg": "0 67 0"}), None),
        ] {
            let stage = Stage::new("stone", &blocks);
            assert_eq!(nearby_egg(&stage, feet), chosen, "{blocks}");
        }
    }
}
