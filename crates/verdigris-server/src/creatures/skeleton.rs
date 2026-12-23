use verdigris_protocol::item_tables::tag_ids;

use super::arrival::Setting;
use super::creature::{Creature, Note};
use super::gear::{MAIN_HAND, OFF_HAND};
use super::mind::{Being, Mind};
use super::outfit::piece;
use super::quarry::Mark;
use super::random::Random;
use super::scene::Scene;
use super::terrain::Terrain;
use crate::arrows::Shot;
use crate::difficulty::Difficulty;
use crate::player::ItemSlot;

const BOW: &str = "minecraft:bow";
const ARROWS: &str = "minecraft:arrows";
const SHOOT: &str = "minecraft:entity.skeleton.shoot";
const HANDS: [usize; 2] = [MAIN_HAND, OFF_HAND];
const BELOW_EYE: f64 = 0.1_f32 as f64;
const RELOAD: i32 = 40;
const HARD_RELOAD: i32 = 20;
const FROZEN: i32 = 140;
const FROZEN_EVENT: i32 = 1048;

impl Creature {
    fn in_hand(&self, place: usize) -> Option<&ItemSlot> {
        self.gear.at(place).map(|piece| &piece.item)
    }

    pub(crate) fn bow(&self) -> Option<usize> {
        let bow = verdigris_protocol::item_id_of_name(BOW);
        let holds = |&place: &usize| self.in_hand(place).map(|item| item.item) == bow;
        HANDS.into_iter().find(holds)
    }

    pub(crate) fn draw(&mut self) {
        self.hunt.aside = self.bow() == Some(OFF_HAND);
        self.hunt.drawn = Some(0);
    }

    pub(crate) fn strain(&mut self) {
        if let Some(ticks) = &mut self.hunt.drawn {
            *ticks += 1;
        }
    }

    fn quiver(&self) -> Option<&ItemSlot> {
        let arrows = tag_ids("minecraft:item", ARROWS).unwrap_or_default();
        HANDS.into_iter().find_map(|place| {
            let held = self.in_hand(place)?;
            arrows.contains(&held.item).then_some(held)
        })
    }

    fn shot(&self, mark: &Mark, difficulty: Difficulty) -> Shot {
        let [x, y, z] = self.eye();
        let from = [x, y - BELOW_EYE, z];
        let mut shot = Shot::of_creature(self.id, from, (mark.pos, mark.height), difficulty);
        shot.weapon = self.bow().and_then(|place| self.in_hand(place)).cloned();
        if let Some(arrow) = self.quiver() {
            shot.ammo = ItemSlot {
                count: 1,
                ..arrow.clone()
            }
            .into();
        }
        shot
    }

    pub(crate) fn freezes<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) -> bool {
        self.species.habits.freezes
            && self.is_alive()
            && self.turns_by(self.powdered, FROZEN, FROZEN_EVENT, scene)
    }

    pub(crate) fn rearm<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) {
        if !std::mem::take(&mut self.rearmed) || !self.species.habits.archer {
            return;
        }
        self.hunt.reload = if self.difficulty == Difficulty::Hard {
            HARD_RELOAD
        } else {
            RELOAD
        };
        let Some(mut mind) = self.mind.take() else {
            return;
        };
        let Mind { urges, limbs, .. } = &mut *mind;
        scene.herd.trade_paths(self, limbs);
        let body = &mut *self;
        urges.disarm(&mut Being { body, limbs, scene });
        scene.herd.trade_paths(self, limbs);
        self.mind = Some(mind);
    }
}

impl<T: Terrain> Being<'_, '_, T> {
    pub(crate) fn shoot(&mut self, mark: &Mark) {
        let shot = self.body.shot(mark, self.scene.difficulty);
        self.scene.strife.shots.push(shot);
        self.scene.notes.push(Note::Sound {
            name: SHOOT,
            volume: 1.0,
            pitch: 1.0 / (self.body.dice.float() * 0.4 + 0.8),
        });
    }
}

pub(crate) fn string(skeleton: &mut Creature, setting: &Setting, dice: &mut Random) {
    let peril = &setting.peril;
    skeleton.put_on_armor(peril, dice);
    skeleton.wear(MAIN_HAND, piece("bow"));
    skeleton.enchant_outfit(peril, dice);
    skeleton.may_loot(peril, dice.float());
    if setting.festive {
        skeleton.mask(dice);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;
    use verdigris_protocol::{ItemStack, item_name_of_id};

    use super::super::arrival::Moment;
    use super::super::fiend::STEADY;
    use super::super::gear::HEAD;
    use super::super::quarry::tests::{posed, visitor};
    use super::super::replay::Life;
    use super::super::species::SKELETON;
    use super::super::stage::{Stage, point, state_of};
    use super::super::step::Fate;
    use super::super::zombie::tests::{raise_groups, redraw_births};
    use super::*;
    use crate::attributes::Attribute;
    use crate::knockback::normalized;
    use crate::surroundings::tests::POSTURES;
    use crate::target::Prey;

    const BIRTHS: &str = include_str!("../../../../tests-data/skeleton-births.json");
    const RISINGS: &str = include_str!("../../../../tests-data/skeleton-risings.json");

    const MIDNIGHT: i64 = 18_000;
    const POWDER: &str = "powder_snow";

    #[test]
    fn la_fleche_vise_le_tiers_du_corps_debout_accroupi_ou_a_la_nage() {
        let data: Value = serde_json::from_str(POSTURES).unwrap();
        let mut aimed = 0;
        for told in data["shots"].as_array().unwrap() {
            let Some(player) = posed(&told[0], &data) else {
                continue;
            };
            let mut one = Life::bare("skeleton", point(&told[1])).creature;
            one.pos[1] = 64.0;
            let shot = one.shot(&Mark::of_player(&player), Difficulty::Hard);
            let mean = point(&told[2]);
            let speed = normalized(shot.toward).map(|side| side * f64::from(shot.power));
            for axis in 0..3 {
                let gap = (speed[axis] - mean[axis]).abs();
                assert!(gap < 0.003, "{told} {speed:?}");
            }
            aimed += 1;
        }
        assert_eq!(aimed, 9);
    }

    pub(crate) fn archer(difficulty: Difficulty, held: &[(usize, &'static str)]) -> Life<Stage> {
        let mut life = Life::bare("skeleton", [0.5, 64.0, 0.5]);
        life.moment = Moment::calm(difficulty, MIDNIGHT);
        let attributes = &mut life.creature.attributes;
        attributes.set_base(Attribute::MovementSpeed, 0.0);
        for (place, name) in held {
            life.creature.wear(*place, piece(name));
        }
        life.creature.on_ground = true;
        life.players = vec![visitor(0, 8.0)];
        life
    }

    pub(crate) fn next_shot(life: &mut Life<Stage>) -> usize {
        life.strife.shots.clear();
        let until = |_: &usize| {
            life.pass();
            !life.strife.shots.is_empty()
        };
        (1..400).find(until).unwrap()
    }

    fn named(item: i32) -> &'static str {
        item_name_of_id(item).unwrap()
    }

    #[test]
    fn la_fleche_part_sous_l_oeil_avec_l_arc_et_la_munition_tenue() {
        for (held, ammo) in [
            (vec![(MAIN_HAND, "bow")], "arrow"),
            (vec![(MAIN_HAND, "bow"), (OFF_HAND, "stick")], "arrow"),
            (
                vec![(MAIN_HAND, "bow"), (OFF_HAND, "spectral_arrow")],
                "spectral_arrow",
            ),
            (
                vec![(MAIN_HAND, "tipped_arrow"), (OFF_HAND, "bow")],
                "tipped_arrow",
            ),
        ] {
            let mut life = archer(Difficulty::Normal, &held);
            for (place, _) in &held {
                let mut worn = life.creature.gear.at(*place).cloned().unwrap();
                worn.item.count = 5;
                life.creature.wear(*place, Some(worn));
            }
            next_shot(&mut life);
            let [shot] = &life.strife.shots[..] else {
                panic!("une seule flèche attendue");
            };
            let height = 64.0 + f64::from(1.74_f32) - f64::from(0.1_f32);
            assert_eq!(shot.from, [0.5, height, 0.5]);
            assert_eq!(shot.shooter, Some(Prey::Creature(life.creature.id)));
            let weapon = shot.weapon.as_ref().map(|weapon| named(weapon.item));
            assert_eq!(weapon, Some(BOW));
            let ItemStack::Item { item, count, .. } = &shot.ammo else {
                panic!("aucune munition");
            };
            let told = format!("minecraft:{ammo}");
            assert_eq!((named(*item), *count), (told.as_str(), 1));
            for (place, _) in &held {
                assert_eq!(life.creature.gear.at(*place).unwrap().item.count, 5);
            }
            let heard = life.notes.iter().filter(|note| {
                matches!(note, Note::Sound { name: SHOOT, volume: 1.0, pitch } if (0.83..=1.25).contains(pitch))
            });
            assert_eq!(heard.count(), 1);
        }
    }

    #[test]
    fn un_tir_tous_les_60_ticks_ou_40_en_difficile() {
        for (difficulty, pause) in [
            (Difficulty::Easy, 60),
            (Difficulty::Normal, 60),
            (Difficulty::Hard, 40),
        ] {
            let mut life = archer(difficulty, &[(MAIN_HAND, "bow")]);
            next_shot(&mut life);
            for _ in 0..3 {
                assert_eq!(next_shot(&mut life), pause, "{difficulty:?}");
            }
        }
    }

    #[test]
    fn la_hauteur_du_son_couvre_tout_son_intervalle() {
        let mut life = archer(Difficulty::Hard, &[(MAIN_HAND, "bow")]);
        for _ in 0..80 {
            next_shot(&mut life);
        }
        let heard = life.notes.iter().filter_map(|note| match note {
            Note::Sound {
                name: SHOOT, pitch, ..
            } => Some(*pitch),
            _ => None,
        });
        let heard: Vec<f32> = heard.collect();
        let (low, high) = (1.0 / 1.2, 1.25);
        assert_eq!(heard.len(), 80);
        assert!(heard.iter().all(|pitch| (low..=high).contains(pitch)));
        assert!(heard.iter().any(|pitch| *pitch < low + 0.03));
        assert!(heard.iter().any(|pitch| *pitch > high - 0.03));
    }

    #[test]
    fn un_casque_pose_interrompt_l_arc_mais_pas_son_usure() {
        let drawing = || {
            let held = [(MAIN_HAND, "bow"), (HEAD, "iron_helmet")];
            let mut life = archer(Difficulty::Normal, &held);
            for _ in 0..100 {
                if life.creature.hunt.drawn == Some(10) {
                    return life;
                }
                life.pass();
            }
            panic!("arc jamais tendu");
        };
        let mut life = drawing();
        life.creature.refit(HEAD, piece("iron_helmet"));
        assert_eq!(next_shot(&mut life), 10);
        for hat in [piece("iron_helmet"), None] {
            let mut life = drawing();
            life.creature.wear(HEAD, hat);
            life.pass();
            assert!(life.creature.hunt.drawn.is_none_or(|ticks| ticks == 0));
            assert!(next_shot(&mut life) >= 19);
        }
    }

    #[test]
    fn un_casque_qui_casse_au_soleil_interrompt_l_arc() {
        let mut cut = 0;
        for seed in 0..20 {
            let mut life = archer(Difficulty::Normal, &[(MAIN_HAND, "bow")]);
            life.creature.dice = Random::seeded(seed);
            life.moment = Moment::calm(Difficulty::Normal, 6_000);
            let mut helmet = piece("golden_helmet").unwrap();
            let most = helmet.item.components.max_damage(helmet.item.item);
            helmet.item.components = helmet.item.components.with_damage(most - 1);
            life.creature.wear(HEAD, Some(helmet));
            let mut held = None;
            let broken = (0..2_000).any(|_| {
                held = life.creature.hunt.drawn;
                life.pass();
                life.creature.gear.at(HEAD).is_none()
            });
            assert!(broken);
            assert_eq!(life.creature.hunt.drawn, None);
            cut += i32::from(held.is_some_and(|ticks| ticks < 20));
        }
        assert!(cut > 2, "{cut}");
    }

    #[test]
    fn sans_arc_un_squelette_avance_et_frappe() {
        for held in ["crossbow", "stick"] {
            let mut life = archer(Difficulty::Normal, &[(MAIN_HAND, held)]);
            life.players = vec![visitor(0, 1.0)];
            for _ in 0..200 {
                life.pass();
            }
            assert!(!life.strife.raids.is_empty(), "{held}");
            assert!(life.strife.shots.is_empty(), "{held}");
        }
    }

    fn snowed(at: [f64; 3], cells: &[[i32; 3]]) -> Life<Stage> {
        let mut life = archer(Difficulty::Normal, &[]);
        life.players.clear();
        life.creature.pos = at;
        for cell in cells {
            life.terrain.place(*cell, state_of(POWDER));
        }
        life
    }

    #[test]
    fn toucher_la_poudreuse_du_corps_suffit() {
        let (low, high, east) = ([0, 64, 0], [0, 65, 0], [1, 64, 0]);
        for (x, cell, frozen) in [
            (0.5, low, 9),
            (0.5, high, 9),
            (0.75, east, 9),
            (0.5, east, STEADY),
        ] {
            let mut life = snowed([x, 64.0, 0.5], &[cell]);
            for _ in 0..11 {
                life.pass();
            }
            assert_eq!(life.creature.fiend.wet, frozen, "{x} {cell:?}");
        }
    }

    #[test]
    fn un_squelette_mort_ne_se_change_plus() {
        let mut life = snowed([0.5, 64.0, 0.5], &[[0, 64, 0]]);
        life.pass();
        life.creature.fiend.turning = 3;
        life.creature.health = 0.0;
        for _ in 0..6 {
            life.pass();
        }
        assert_eq!(life.creature.fiend.turning, 3);
    }

    #[test]
    fn sortir_de_la_poudreuse_annule_tout() {
        let cells = [[0, 64, 0], [0, 65, 0]];
        for (out, back, turning, leaves) in [(100, 105, 246, 547), (320, 325, 142, 767)] {
            let mut life = snowed([0.5, 64.0, 0.5], &cells);
            let mut began = None;
            let gone = (1..1_000).find(|now| {
                for (when, block) in [(out, "air"), (back, POWDER)] {
                    if *now == when {
                        for cell in cells {
                            life.terrain.place(cell, state_of(block));
                        }
                    }
                }
                let left = life.pass() == Fate::Leaves;
                if life.creature.fiend.is_turning() {
                    began.get_or_insert(*now);
                }
                assert!(*now != out + 1 || !life.creature.fiend.is_turning());
                left
            });
            assert_eq!((began, gone), (Some(turning), Some(leaves)));
            let told = Note::Event {
                kind: 1048,
                at: [0, 64, 0],
                data: 0,
            };
            assert!(life.notes.contains(&told));
        }
    }

    #[test]
    fn les_60_groupes_releves_se_rejouent_tirage_par_tirage() {
        assert_eq!(redraw_births(BIRTHS, &SKELETON), 120);
    }

    #[test]
    fn mille_groupes_de_squelettes_sont_ceux_du_jar() {
        assert_eq!(raise_groups(RISINGS, &SKELETON), [2500, 2500, 571, 0]);
    }
}
