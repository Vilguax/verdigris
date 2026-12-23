use verdigris_protocol::World;

use crate::difficulty::Difficulty;

const PHASE: i64 = 24_000;
const MOONS: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];
const LULL: f32 = 72_000.0;
const RISE: f32 = 1_440_000.0;
const SETTLED: f32 = 3_600_000.0;
const START: f32 = 0.75;
const PART: f32 = 0.25;
const MILD: f32 = 2.0;
const FIERCE: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Peril {
    pub(crate) difficulty: Difficulty,
    pub(crate) local: f32,
}

impl Peril {
    pub(crate) fn at(world: &World, difficulty: Difficulty, clock: i64, feet: [i32; 3]) -> Self {
        let column = world.loaded_chunk(feet[0] >> 4, feet[2] >> 4);
        let inhabited = column.map_or(0, |column| column.lock().unwrap().inhabited);
        Peril::after(difficulty, clock, inhabited)
    }

    fn after(difficulty: Difficulty, clock: i64, inhabited: i64) -> Self {
        let phase = clock.div_euclid(PHASE).rem_euclid(MOONS.len() as i64);
        Peril::under(difficulty, clock, inhabited, MOONS[phase as usize])
    }

    pub(crate) fn under(difficulty: Difficulty, clock: i64, inhabited: i64, moon: f32) -> Self {
        let risen = ((clock as f32 - LULL) / RISE).clamp(0.0, 1.0) * PART;
        let weight = if difficulty == Difficulty::Hard {
            1.0
        } else {
            START
        };
        let mut lived = (inhabited as f32 / SETTLED).clamp(0.0, 1.0) * weight;
        lived += (moon * PART).clamp(0.0, risen);
        if difficulty == Difficulty::Easy {
            lived *= 0.5;
        }
        Peril {
            difficulty,
            local: difficulty.id() as f32 * (START + risen + lived),
        }
    }

    pub(crate) fn special(&self) -> f32 {
        if self.local < MILD {
            0.0
        } else if self.local > FIERCE {
            1.0
        } else {
            (self.local - MILD) / (FIERCE - MILD)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const NIGHTS: &str = include_str!("../../../../tests-data/creature-nights.json");

    #[test]
    fn les_398_difficultes_relevees_sur_le_jar_se_retrouvent() {
        let nights: Value = serde_json::from_str(NIGHTS).unwrap();
        let cases = nights["perils"].as_array().unwrap();
        assert_eq!(cases.len(), 398);
        for case in cases {
            let text = |index: usize| case[index].as_str().unwrap();
            let number = |index: usize| text(index).parse::<f32>().unwrap();
            let whole = |index: usize| case[index].as_i64().unwrap();
            let difficulty = Difficulty::parse(text(0)).unwrap();
            let peril = Peril::after(difficulty, whole(1), whole(2));
            assert_eq!(peril.local, number(4), "{case}");
            assert_eq!(peril.special(), number(5), "{case}");
            assert_eq!(
                peril,
                Peril::under(difficulty, whole(1), whole(2), number(3))
            );
        }
    }

    #[test]
    fn la_difficulte_se_lit_dans_le_chunk_de_la_position() {
        let world = World::flat().unwrap();
        world.chunk(-1, 2).lock().unwrap().inhabited = 3_600_000;
        world.chunk(0, 2);
        let local = |feet| Peril::at(&world, Difficulty::Hard, 0, feet).local;
        assert_eq!(local([-1, -60, 40]), 3.0 * 1.75);
        assert_eq!(local([0, -60, 40]), 3.0 * 0.75);
        assert_eq!(local([4000, -60, 40]), 3.0 * 0.75);
    }
}
