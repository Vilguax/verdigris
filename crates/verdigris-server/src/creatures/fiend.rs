use super::creature::Creature;
use super::species::Nature;
use super::terrain::Terrain;
use crate::item_physics::cell;

const DAZZLED: i32 = 2;
const DAZZLING: u8 = 12;
pub(crate) const STEADY: i32 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Fiend {
    pub(crate) breaks_doors: bool,
    pub(crate) wet: i32,
    pub(crate) turning: i32,
}

impl Default for Fiend {
    fn default() -> Self {
        Fiend {
            breaks_doors: false,
            wet: 0,
            turning: STEADY,
        }
    }
}

impl Fiend {
    pub(crate) fn is_turning(&self) -> bool {
        self.turning > STEADY
    }
}

impl Creature {
    pub(crate) fn dislikes_light(&mut self, terrain: &impl Terrain) {
        if self.species.nature != Nature::Monster {
            return;
        }
        if terrain.is_lit(self.eye().map(cell), DAZZLING) {
            self.idle += DAZZLED;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use verdigris_protocol::damage::{GENERIC, IN_WALL, damage_type_id};

    use super::super::health::{Hit, hurt};
    use super::super::random::Random;
    use super::super::species::{COW, Species, ZOMBIE};
    use super::super::spoils::Toll;
    use super::super::stage::Stage;
    use super::super::wander::{HALF_LIGHT, brightness};
    use super::*;
    use crate::sequences::Sequences;

    fn stood(species: &'static Species) -> Creature {
        Creature::new(species, [0.5, 64.0, 0.5], 0.0, Random::seeded(3))
    }

    #[test]
    fn un_monstre_est_ebloui_au_dela_de_la_demi_luminosite() {
        for light in 0..=15 {
            assert_eq!(brightness(light) > HALF_LIGHT, light >= DAZZLING, "{light}");
        }
    }

    #[test]
    fn la_lumiere_a_hauteur_d_oeil_use_la_patience_d_un_monstre() {
        let lights = json!({"11": "0 64 0", "13": "0 65 0"});
        let stage = Stage::new("stone", &json!({}));
        for (species, small, darkness, worn) in [
            (&ZOMBIE, false, 0, 2),
            (&ZOMBIE, true, 0, 0),
            (&ZOMBIE, false, 3, 0),
            (&COW, false, 0, 0),
        ] {
            let mut creature = stood(species);
            creature.set_small(small);
            creature.dislikes_light(&stage.clone().lit(&lights, darkness));
            assert_eq!(creature.idle, worn, "{} {small} {darkness}", species.name);
        }
    }

    #[test]
    fn la_peau_d_un_zombie_vaut_deux_points_d_armure() {
        let left = |species, kind, amount| {
            let mut creature = stood(species);
            let mut toll = Toll {
                notes: &mut Vec::new(),
                dice: &mut Random::seeded(1),
                sequences: &Sequences::default(),
            };
            assert!(hurt(&mut creature, &Hit::of(kind, amount), &mut toll));
            creature.health
        };
        let blow = damage_type_id("minecraft:mob_attack").unwrap();
        assert_eq!(left(&ZOMBIE, blow, 3.0), 20.0 - 3.0 * (1.0 - 0.5 / 25.0));
        assert_eq!(left(&ZOMBIE, blow, 10.0), 20.0 - 10.0 * (1.0 - 0.4 / 25.0));
        assert_eq!(left(&ZOMBIE, IN_WALL, 3.0), 17.0);
        assert_eq!(left(&ZOMBIE, GENERIC, 3.0), 17.0);
        assert_eq!(left(&COW, blow, 3.0), 7.0);
    }
}
