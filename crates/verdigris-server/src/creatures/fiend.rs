use verdigris_protocol::combat_tables::WornSlot;

use super::creature::{Creature, Note};
use super::gear::{HEAD, Piece};
use super::scene::Scene;
use super::species::Nature;
use super::terrain::Terrain;
use super::wander::brightness;
use crate::item_physics::cell;

const DAZZLED: i32 = 2;
pub(crate) const DAZZLING: u8 = 12;
const SUNBURN_ODDS: f32 = 30.0;
const SUNBURN_LEVEL: f32 = 0.4;
const SUNBURN_TICKS: i32 = 160;
const HELMET_WEAR: i32 = 2;
const SOAKED: i32 = 600;
const TURNING_TIME: i32 = 300;
const DROWNED_EVENT: i32 = 1040;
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
    pub(crate) fn is_dazzled(&self, terrain: &impl Terrain) -> bool {
        terrain.is_lit(self.eye().map(cell), DAZZLING)
    }

    pub(crate) fn dislikes_light(&mut self, terrain: &impl Terrain) {
        if self.species.nature == Nature::Monster && self.is_dazzled(terrain) {
            self.idle += DAZZLED;
        }
    }

    pub(crate) fn bask<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) {
        let eye = self.eye().map(cell);
        let terrain = scene.terrain;
        if !self.species.undead || !scene.moment.sky.scorching || !self.is_dazzled(terrain) {
            return;
        }
        let bright = brightness(terrain.light(eye));
        if self.dice.float() * SUNBURN_ODDS >= (bright - SUNBURN_LEVEL) * 2.0 {
            return;
        }
        if self.water > 0.0 || self.powdered || !terrain.is_exposed(scene.moment, eye) {
            return;
        }
        let Some(mut helmet) = self.gear.at(HEAD).cloned() else {
            self.burning = self.burning.max(SUNBURN_TICKS);
            return;
        };
        let Piece { item, .. } = &mut helmet;
        if !item.components.is_damageable(item.item) {
            return;
        }
        let damage = item.components.damage() + self.dice.bounded(HELMET_WEAR);
        if damage == item.components.damage() {
            return;
        }
        if damage < item.components.max_damage(item.item) {
            item.components = item.components.with_damage(damage);
            self.refit(HEAD, Some(helmet));
        } else {
            let snap = WornSlot::Head.break_event();
            scene.notes.push(Note::Status(snap));
            self.wear(HEAD, None);
        }
    }

    pub(crate) fn drowns<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) -> bool {
        self.species.habits.turns
            && self.is_alive()
            && self.turns_by(self.eyes_wet, SOAKED, DROWNED_EVENT, scene)
    }

    pub(crate) fn turns_by<T: Terrain>(
        &mut self,
        exposed: bool,
        longest: i32,
        event: i32,
        scene: &mut Scene<'_, T>,
    ) -> bool {
        let fiend = &mut self.fiend;
        if !exposed {
            (fiend.wet, fiend.turning) = (STEADY, STEADY);
        } else if fiend.is_turning() {
            fiend.turning -= 1;
            if !fiend.is_turning() {
                let (kind, at) = (event, self.feet());
                scene.notes.push(Note::Event { kind, at, data: 0 });
                return true;
            }
        } else {
            fiend.wet += 1;
            if fiend.wet >= longest {
                fiend.turning = TURNING_TIME;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use verdigris_protocol::damage::{GENERIC, IN_WALL, damage_type_id};
    use verdigris_protocol::item_id_of_name;

    use super::super::arrival::Moment;
    use super::super::health::{Hit, hurt};
    use super::super::random::Random;
    use super::super::replay::Life;
    use super::super::species::{COW, Species, ZOMBIE};
    use super::super::spoils::Toll;
    use super::super::stage::Stage;
    use super::super::wander::{HALF_LIGHT, brightness};
    use super::*;
    use crate::attributes::Attribute;
    use crate::difficulty::Difficulty;
    use crate::player::ItemSlot;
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

    fn basking(hour: i64, blocks: &Value, light: &Value, hat: Option<&str>) -> Life<Stage> {
        let mut life = Life::bare("zombie", [0.5, 64.0, 0.5]);
        life.moment = Moment::calm(Difficulty::Normal, hour);
        life.terrain = Stage::new("stone", blocks).lit(light, 0);
        let attributes = &mut life.creature.attributes;
        attributes.set_base(Attribute::MovementSpeed, 0.0);
        let hat = hat.map(|name| item_id_of_name(&format!("minecraft:{name}")).unwrap());
        let hat = hat.map(|item| Piece::usual(ItemSlot::new(item, 1)));
        life.creature.wear(HEAD, hat);
        life
    }

    #[test]
    fn un_zombie_brule_de_jour_a_ciel_ouvert_et_au_sec() {
        let none = json!({});
        let shade = json!({"14": "0 65 0"});
        let dusk = json!({"11": "0 65 0"});
        for (label, hour, blocks, light, hat, burns) in [
            ("midi", 6_000, &none, &none, None, true),
            ("nuit", 18_000, &none, &none, None, false),
            ("abri", 6_000, &none, &shade, None, false),
            ("penombre", 6_000, &none, &dusk, None, false),
            (
                "eau",
                6_000,
                &json!({"water": "0 64 0"}),
                &none,
                None,
                false,
            ),
            (
                "neige",
                6_000,
                &json!({"powder_snow": "0 64 0"}),
                &none,
                None,
                false,
            ),
            (
                "neige sur la tete",
                6_000,
                &json!({"powder_snow": "0 65 0"}),
                &none,
                None,
                false,
            ),
            (
                "citrouille",
                6_000,
                &none,
                &none,
                Some("carved_pumpkin"),
                false,
            ),
        ] {
            let mut life = basking(hour, blocks, light, hat);
            let lit = (0..600).any(|_| {
                life.pass();
                life.creature.burning > 0
            });
            assert_eq!(lit, burns, "{label}");
            assert_eq!(
                life.creature.burning,
                if burns { 160 } else { 0 },
                "{label}"
            );
            assert_eq!(life.creature.gear.at(HEAD).is_some(), hat.is_some());
        }
    }

    #[test]
    fn un_casque_s_use_au_soleil_puis_casse_et_laisse_bruler() {
        let none = json!({});
        let mut life = basking(6_000, &none, &none, Some("leather_helmet"));
        let mut worn = 0;
        for _ in 0..50_000 {
            let Some(helmet) = life.creature.gear.at(HEAD) else {
                break;
            };
            let damage = helmet.item.components.damage();
            assert!(
                [worn, worn + 1].contains(&damage) && damage < 55,
                "{damage}"
            );
            assert_eq!(life.creature.burning, 0);
            worn = damage;
            life.notes.clear();
            life.pass();
        }
        assert_eq!(worn, 54);
        let snap = |note: &Note| matches!(note, Note::Status(49));
        assert!(life.notes.iter().any(snap));
        assert_eq!(life.creature.burning, 0);
        assert!((0..600).any(|_| {
            life.pass();
            life.creature.burning == 160
        }));
    }

    #[test]
    fn la_tete_hors_de_l_eau_la_noyade_repart_de_zero() {
        let none = json!({});
        let mut life = basking(18_000, &none, &none, None);
        for (wet, turning) in [(599, STEADY), (0, 150)] {
            life.creature.fiend.wet = wet;
            life.creature.fiend.turning = turning;
            life.pass();
            let fiend = life.creature.fiend;
            assert_eq!((fiend.wet, fiend.turning), (STEADY, STEADY));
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
                yields: true,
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
