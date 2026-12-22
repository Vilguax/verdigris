use verdigris_protocol::BlockPos;
use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::survival::{DeathLocation, OVERWORLD};

use crate::vitals::{
    DROWNING_AIR, FIRE_REST, MAX_AIR, MAX_EXHAUSTION, MAX_FOOD, MAX_HEALTH, MAX_SATURATION,
    SLOW_REGENERATION_TICKS, START_SATURATION,
};

const LAST_DEATH: &str = "LastDeathLocation";
const DIMENSIONS: [&str; 3] = [OVERWORLD, "minecraft:the_nether", "minecraft:the_end"];

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    pub food_timer: i32,
    pub air: i32,
    pub fire: i32,
    pub fall_distance: f64,
    pub death_time: u32,
    pub last_death: Option<DeathLocation>,
}

impl Default for Condition {
    fn default() -> Self {
        Condition {
            health: MAX_HEALTH,
            food: MAX_FOOD,
            saturation: START_SATURATION,
            exhaustion: 0.0,
            food_timer: 0,
            air: MAX_AIR,
            fire: FIRE_REST,
            fall_distance: 0.0,
            death_time: 0,
            last_death: None,
        }
    }
}

struct Reader<'a> {
    root: &'a Compound,
    altered: usize,
}

impl Reader<'_> {
    fn number(&mut self, name: &str, fallback: f64, least: f64, most: f64) -> f64 {
        let Some(tag) = self.root.get(name) else {
            return fallback;
        };
        match tag.as_f64().filter(|value| value.is_finite()) {
            Some(value) => value.clamp(least, most),
            None => {
                self.altered += 1;
                fallback
            }
        }
    }

    fn whole(&mut self, name: &str, fallback: i32, least: i32, most: i32) -> i32 {
        self.number(name, fallback.into(), least.into(), most.into()) as i32
    }

    fn single(&mut self, name: &str, fallback: f32, most: f32) -> f32 {
        self.number(name, fallback.into(), 0.0, most.into()) as f32
    }

    fn last_death(&mut self) -> Option<DeathLocation> {
        let tag = self.root.get(LAST_DEATH)?;
        let place = tag.as_compound().and_then(death_location);
        if place.is_none() {
            self.altered += 1;
        }
        place
    }
}

fn death_location(tag: &Compound) -> Option<DeathLocation> {
    let dimension = tag.get("dimension")?.as_text()?;
    let Some(Tag::IntArray(pos)) = tag.get("pos") else {
        return None;
    };
    let &[x, y, z] = pos.as_slice() else {
        return None;
    };
    DIMENSIONS
        .contains(&dimension.as_str())
        .then_some(DeathLocation {
            dimension,
            pos: BlockPos { x, y, z },
        })
}

impl Condition {
    pub fn read(root: &Compound) -> (Condition, usize) {
        let mut from = Reader { root, altered: 0 };
        let healthy = Condition::default();
        let condition = Condition {
            health: from.single("Health", healthy.health, MAX_HEALTH),
            food: from.whole("foodLevel", healthy.food, 0, MAX_FOOD),
            saturation: from.single("foodSaturationLevel", healthy.saturation, MAX_SATURATION),
            exhaustion: from.single("foodExhaustionLevel", healthy.exhaustion, MAX_EXHAUSTION),
            food_timer: from.whole("foodTickTimer", 0, 0, SLOW_REGENERATION_TICKS),
            air: from.whole("Air", healthy.air, DROWNING_AIR, MAX_AIR),
            fire: from.whole("Fire", healthy.fire, FIRE_REST, i16::MAX.into()),
            fall_distance: from.number("fall_distance", 0.0, 0.0, f64::MAX),
            death_time: from
                .whole("DeathTime", 0, 0, i16::MAX.into())
                .unsigned_abs(),
            last_death: from.last_death(),
        };
        (condition, from.altered)
    }

    pub fn write(&self, root: &mut Compound) {
        let short = |value: i32| Tag::Short(value.clamp(i16::MIN.into(), i16::MAX.into()) as i16);
        for (name, tag) in [
            ("Health", Tag::Float(self.health)),
            ("foodLevel", Tag::Int(self.food)),
            ("foodSaturationLevel", Tag::Float(self.saturation)),
            ("foodExhaustionLevel", Tag::Float(self.exhaustion)),
            ("foodTickTimer", Tag::Int(self.food_timer)),
            ("Air", short(self.air)),
            ("Fire", short(self.fire)),
            ("fall_distance", Tag::Double(self.fall_distance)),
            (
                "DeathTime",
                short(self.death_time.min(i16::MAX as u32) as i32),
            ),
        ] {
            root.set(name, tag);
        }
        if let Some(death) = &self.last_death {
            let BlockPos { x, y, z } = death.pos;
            let mut place = Compound::new();
            place.set("dimension", Tag::text(&death.dimension));
            place.set("pos", Tag::IntArray(vec![x, y, z]));
            root.set(LAST_DEATH, Tag::Compound(place));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worn_out() -> Condition {
        Condition {
            health: 9.5,
            food: 7,
            saturation: 0.0,
            exhaustion: 1.3,
            food_timer: 4,
            air: -12,
            fire: 300,
            fall_distance: 3.6,
            death_time: 0,
            last_death: Some(DeathLocation {
                dimension: OVERWORLD.to_owned(),
                pos: BlockPos {
                    x: -9,
                    y: -60,
                    z: 6,
                },
            }),
        }
    }

    #[test]
    fn types_du_fichier_vanilla() {
        let mut root = Compound::new();
        worn_out().write(&mut root);
        for (name, tag) in [
            ("Health", Tag::Float(9.5)),
            ("foodLevel", Tag::Int(7)),
            ("foodSaturationLevel", Tag::Float(0.0)),
            ("foodExhaustionLevel", Tag::Float(1.3)),
            ("foodTickTimer", Tag::Int(4)),
            ("Air", Tag::Short(-12)),
            ("Fire", Tag::Short(300)),
            ("fall_distance", Tag::Double(3.6)),
            ("DeathTime", Tag::Short(0)),
        ] {
            assert_eq!(root.get(name), Some(&tag), "{name}");
        }
        let place = root.get(LAST_DEATH).unwrap().as_compound().unwrap();
        assert_eq!(place.get("pos"), Some(&Tag::IntArray(vec![-9, -60, 6])));
        assert_eq!(place.get("dimension"), Some(&Tag::text(OVERWORLD)));
        assert_eq!(Condition::read(&root), (worn_out(), 0));
    }

    #[test]
    fn champs_absents_en_pleine_forme() {
        assert_eq!(Condition::read(&Compound::new()), (Condition::default(), 0));
    }

    #[test]
    fn valeurs_du_disque_bornees_ou_ecartees() {
        let mut root = Compound::new();
        for (name, tag) in [
            ("Health", Tag::Float(1024.0)),
            ("foodLevel", Tag::Int(-3)),
            ("foodSaturationLevel", Tag::Float(f32::NAN)),
            ("foodExhaustionLevel", Tag::text("beaucoup")),
            ("foodTickTimer", Tag::Int(i32::MIN)),
            ("Air", Tag::Short(i16::MIN)),
            ("Fire", Tag::Int(i32::MAX)),
            ("fall_distance", Tag::Double(f64::INFINITY)),
            ("DeathTime", Tag::Short(-1)),
            (LAST_DEATH, Tag::Compound(Compound::new())),
        ] {
            root.set(name, tag);
        }
        let expected = Condition {
            food: 0,
            air: DROWNING_AIR,
            fire: i16::MAX.into(),
            ..Condition::default()
        };
        assert_eq!(Condition::read(&root), (expected, 4));
    }

    #[test]
    fn lieu_de_mort_d_une_dimension_inconnue_ignore_mais_garde() {
        let mut place = Compound::new();
        place.set("dimension", Tag::text("ailleurs:monde"));
        place.set("pos", Tag::IntArray(vec![1, 2, 3]));
        let mut root = Compound::new();
        root.set(LAST_DEATH, Tag::Compound(place.clone()));
        let (condition, altered) = Condition::read(&root);
        assert_eq!((condition.last_death.clone(), altered), (None, 1));
        condition.write(&mut root);
        assert_eq!(root.get(LAST_DEATH), Some(&Tag::Compound(place)));
    }
}
