use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat_tables::{SwingStyle, combat_traits};

use super::creature::{Creature, Note};
use super::gear::MAIN_HAND;
use super::herd::Kin;
use super::lance::Lance;
use super::mind::Being;
use super::scene::{Passerby, Scene};
use super::sight::sees;
use super::terrain::Terrain;
use crate::difficulty::Difficulty;
use crate::presence::distance_squared;
use crate::target::Prey;

const LONGEST_GRUDGE: i32 = 100;
const NEAREST_RANGE: f64 = 2.0;
const CROUCHED: f64 = 0.8;
const LAST_THIRD: f32 = 0.33;
const CAUTION: i32 = 4;
const SWING_REST: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quarry {
    Player(u128),
    Beast(Kin),
}

impl From<Prey> for Quarry {
    fn from(prey: Prey) -> Self {
        match prey {
            Prey::Player(who) => Quarry::Player(who),
            Prey::Creature(id) => Quarry::Beast(Kin::unplaced(id)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mark {
    pub(crate) pos: [f64; 3],
    pub(crate) eye: [f64; 3],
    pub(crate) bounds: Aabb,
    pub(crate) height: f64,
    pub(crate) fair: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Hunt {
    pub(crate) quarry: Option<Quarry>,
    pub(crate) foe: Option<Quarry>,
    pub(crate) struck: i32,
    pub(crate) fierce: bool,
    pub(crate) call: Option<Quarry>,
    pub(crate) lance: Option<Lance>,
    pub(crate) drawn: Option<i32>,
    pub(crate) aside: bool,
    pub(crate) reload: i32,
    pub(crate) swinging_until: i32,
}

impl Mark {
    pub(crate) fn of_player(player: &Passerby) -> Self {
        Mark {
            pos: player.pos,
            eye: player.eye(),
            bounds: player.bounds(),
            height: player.height(),
            fair: player.hunted,
        }
    }

    fn of_beast(beast: &Creature) -> Self {
        Mark {
            pos: beast.pos,
            eye: beast.eye(),
            bounds: beast.bounds(),
            height: f64::from(beast.build().height),
            fair: true,
        }
    }
}

impl Creature {
    pub(crate) fn longest_drop(&self) -> i32 {
        let usual = self.species.habits.longest_drop;
        if self.hunt.quarry.is_none() {
            return usual;
        }
        if self.species.habits.swells {
            return (self.health - 1.0 + usual as f32).floor() as i32;
        }
        let spare = (self.health - self.most_health() * LAST_THIRD) as i32;
        let caution = (Difficulty::Hard.id() - self.difficulty.id()) * CAUTION;
        usual + (spare - caution).max(0)
    }

    fn swing_style(&self) -> SwingStyle {
        let held = self.gear.at(MAIN_HAND).map(|piece| &piece.item);
        held.map(|item| combat_traits(item.item, &item.components).swing)
            .unwrap_or_default()
    }

    pub(crate) fn is_swinging(&self) -> bool {
        self.lived < self.hunt.swinging_until
    }

    pub(crate) fn struck_by(&mut self, foe: Quarry) {
        self.hunt.foe = Some(foe);
        self.hunt.struck = self.lived;
    }

    pub(crate) fn hold_grudge<T: Terrain>(&mut self, scene: &Scene<'_, T>) {
        let Some(foe) = &mut self.hunt.foe else {
            return;
        };
        let known = scene.mark(foe).is_some();
        if !known || self.lived - self.hunt.struck > LONGEST_GRUDGE {
            self.hunt.foe = None;
            self.hunt.struck = self.lived;
        }
    }
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn mark(&self, quarry: &mut Quarry) -> Option<Mark> {
        match quarry {
            Quarry::Player(who) => {
                let player = self.players.iter().find(|player| player.who == *who)?;
                player.alive.then(|| Mark::of_player(player))
            }
            Quarry::Beast(kin) => {
                let beast = self.herd.find(kin)?;
                beast.is_alive().then(|| Mark::of_beast(beast))
            }
        }
    }
}

impl<T: Terrain> Being<'_, '_, T> {
    pub(crate) fn quarry(&mut self) -> Option<(Quarry, Mark)> {
        let mut quarry = self.body.hunt.quarry?;
        let mark = self.scene.mark(&mut quarry);
        self.body.hunt.quarry = mark.map(|_| quarry);
        mark.filter(|mark| mark.fair).map(|mark| (quarry, mark))
    }

    pub(crate) fn swing(&mut self) {
        let style = self.body.swing_style();
        self.body.hunt.swinging_until = self.body.lived + style.duration + SWING_REST;
        self.scene.notes.push(Note::Swing(style));
    }

    pub(crate) fn sees(&mut self, quarry: Quarry, mark: &Mark) -> bool {
        let mut known = self.limbs.glimpses.iter();
        if let Some((_, seen)) = known.find(|(one, _)| *one == quarry) {
            return *seen;
        }
        let seen = sees(self.scene.terrain, self.body.eye(), mark.eye);
        self.limbs.glimpses.push((quarry, seen));
        seen
    }

    fn nearest(
        &mut self,
        marks: impl Iterator<Item = (Quarry, Mark, f64)>,
    ) -> Option<(Quarry, Mark)> {
        let (here, eye) = (self.body.pos, self.body.eye());
        let mut best: Option<(f64, Quarry, Mark)> = None;
        for (quarry, mark, range) in marks {
            let range = range.max(NEAREST_RANGE);
            let distance = distance_squared(mark.pos, eye);
            if distance_squared(here, mark.pos) <= range * range
                && best.is_none_or(|(closest, ..)| distance < closest)
                && self.sees(quarry, &mark)
            {
                best = Some((distance, quarry, mark));
            }
        }
        best.map(|(_, quarry, mark)| (quarry, mark))
    }

    pub(crate) fn nearest_player(&mut self) -> Option<Quarry> {
        let range = self.body.range();
        let players = self.scene.players;
        let fair = players
            .iter()
            .filter(|player| player.alive && player.hunted);
        let marks = fair.map(|player| {
            let stealth = if player.discreet { CROUCHED } else { 1.0 };
            let quarry = Quarry::Player(player.who);
            (quarry, Mark::of_player(player), range * stealth)
        });
        self.nearest(marks).map(|(quarry, _)| quarry)
    }

    pub(crate) fn nearest_beast(
        &mut self,
        kinds: &[&str],
        suits: fn(&Creature) -> bool,
        range: f64,
        around: [f64; 3],
    ) -> Option<(Quarry, Mark)> {
        if !self.scene.herd.has_any(kinds) {
            return None;
        }
        let mut near = std::mem::take(&mut self.scene.scratch.neighbors);
        let area = self.body.bounds().inflate(around);
        self.scene.herd.around(&area, &mut near);
        let marks: Vec<(Quarry, Mark, f64)> = near
            .iter()
            .filter_map(|&slot| Some((slot, self.scene.herd.get(slot)?)))
            .filter(|(_, one)| kinds.contains(&one.species.name) && one.is_alive() && suits(one))
            .map(|(slot, one)| {
                let kin = Kin { slot, id: one.id };
                (Quarry::Beast(kin), Mark::of_beast(one), range)
            })
            .collect();
        self.scene.scratch.neighbors = near;
        self.nearest(marks.into_iter())
    }

    pub(crate) fn pursues(&mut self, patience: Option<i32>, unseen: &mut i32) -> bool {
        let Some((quarry, mark)) = self.quarry() else {
            return false;
        };
        let range = self.body.range();
        if distance_squared(self.body.pos, mark.pos) > range * range {
            return false;
        }
        let Some(patience) = patience else {
            return true;
        };
        if self.sees(quarry, &mark) {
            *unseen = 0;
            return true;
        }
        *unseen += 1;
        *unseen <= patience
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;

    use super::super::arrival::Moment;
    use super::super::random::Random;
    use super::super::replay::Life;
    use super::super::species::ZOMBIE;
    use super::super::stage::{Stage, point, state_of};
    use super::super::step::Fate;
    use super::*;
    use crate::attributes::Attribute;
    use crate::surroundings::Posture;
    use crate::surroundings::tests::POSTURES;

    const NIGHT: i64 = 18_000;
    const LONG: usize = 400;

    pub(crate) fn visitor(who: u128, away: f64) -> Passerby {
        Passerby {
            id: who as i32,
            who,
            pos: [0.5, 64.0, 0.5 + away],
            posture: Posture::Standing,
            hands: [0; 2],
            alive: true,
            solid: false,
            hunted: true,
            discreet: false,
            drift: [0.0; 3],
        }
    }

    pub(crate) fn hunter(players: Vec<Passerby>) -> Life<Stage> {
        let mut life = Life::bare("zombie", [0.5, 64.0, 0.5]);
        life.moment = Moment::calm(Difficulty::Normal, NIGHT);
        let attributes = &mut life.creature.attributes;
        attributes.set_base(Attribute::MovementSpeed, 0.0);
        life.players = players;
        life.pass();
        life
    }

    fn quarry_after(life: &mut Life<Stage>, ticks: usize) -> Option<Quarry> {
        for _ in 0..ticks {
            life.pass();
            if life.creature.hunt.quarry.is_some() {
                break;
            }
        }
        life.creature.hunt.quarry
    }

    fn held_for(life: &mut Life<Stage>) -> usize {
        let held = (1..=LONG).find(|_| {
            life.pass();
            life.creature.hunt.quarry.is_none()
        });
        held.unwrap_or(LONG)
    }

    fn wall_off(life: &Life<Stage>) {
        for x in -4..=4 {
            for y in 64..=67 {
                life.terrain.place([x, y, 3], state_of("stone"));
            }
        }
    }

    #[test]
    fn une_cible_cachee_est_lachee_apres_31_cycles_ou_151_en_represailles() {
        for (avenging, held) in [(false, 62), (true, 302)] {
            for late in [0, 1] {
                let mut life = hunter(vec![visitor(0, 6.0)]);
                if avenging {
                    life.creature.struck_by(Quarry::Player(0));
                }
                let found = quarry_after(&mut life, LONG);
                assert_eq!(found, Some(Quarry::Player(0)));
                (0..late).for_each(|_| assert_eq!(life.pass(), Fate::Stays));
                wall_off(&life);
                assert_eq!(held_for(&mut life), held - late, "{avenging} {late}");
            }
        }
    }

    #[test]
    fn une_cible_est_lachee_au_dela_de_35_blocs() {
        for (away, held) in [(34.9, LONG), (35.1, 2)] {
            let mut life = hunter(vec![visitor(0, 6.0)]);
            quarry_after(&mut life, LONG).unwrap();
            life.players = vec![visitor(0, away)];
            assert_eq!(held_for(&mut life), held, "{away}");
        }
    }

    #[test]
    fn un_joueur_accroupi_se_voit_a_28_blocs() {
        for (away, discreet, seen) in [
            (27.9, true, true),
            (28.1, true, false),
            (28.1, false, true),
            (35.1, false, false),
        ] {
            let mut player = visitor(0, away);
            player.discreet = discreet;
            let found = quarry_after(&mut hunter(vec![player]), LONG);
            assert_eq!(found.is_some(), seen, "{away} {discreet}");
        }
    }

    pub(crate) fn posed(name: &Value, data: &Value) -> Option<Passerby> {
        let posture = match name.as_str().unwrap() {
            "standing" => Posture::Standing,
            "crouching" => Posture::Crouching,
            "swimming" => Posture::Crawling,
            _ => return None,
        };
        let boxes = data["boxes"].as_array().unwrap();
        let place = boxes.iter().find(|told| told[0] == *name).unwrap();
        Some(Passerby {
            posture,
            pos: point(&place[1]),
            ..visitor(0, 0.0)
        })
    }

    #[test]
    fn debout_accroupi_ou_a_la_nage_un_joueur_est_vu_et_atteint_comme_sur_le_jar() {
        let data: Value = serde_json::from_str(POSTURES).unwrap();
        let records = |key: &str| data[key].as_array().unwrap().iter();
        for told in records("boxes") {
            let Some(player) = posed(&told[0], &data) else {
                continue;
            };
            let bounds = player.bounds();
            assert_eq!(
                [bounds.min, bounds.max],
                [2, 3].map(|rank| point(&told[rank]))
            );
            assert_eq!(
                player.eye()[1],
                told[4].as_str().unwrap().parse::<f64>().unwrap()
            );
        }
        let (mut blows, mut landed) = (0, 0);
        for blow in records("blows") {
            let Some(player) = posed(&blow[1], &data) else {
                continue;
            };
            let hunter = Life::bare(blow[0].as_str().unwrap(), point(&blow[2]));
            let mark = Mark::of_player(&player);
            let reached = hunter.herd.reaches(&hunter.creature, &mark);
            assert_eq!(reached, blow[3] == 1, "{blow}");
            (blows, landed) = (blows + 1, landed + i32::from(reached));
        }
        assert_eq!((blows, landed), (504, 132));
    }

    #[test]
    fn un_joueur_en_creatif_plus_proche_n_est_pas_choisi() {
        let mut creative = visitor(1, 3.0);
        creative.hunted = false;
        let mut life = hunter(vec![creative, visitor(2, 12.0), visitor(3, 9.0)]);
        let found = quarry_after(&mut life, LONG);
        assert_eq!(found, Some(Quarry::Player(3)));
    }

    #[test]
    fn un_coup_est_oublie_au_bout_de_cent_ticks() {
        for (wait, avenged) in [(98, true), (102, false)] {
            let mut life = hunter(vec![visitor(0, 6.0)]);
            wall_off(&life);
            life.players[0].hunted = false;
            life.creature.struck_by(Quarry::Player(0));
            assert_eq!(quarry_after(&mut life, wait), None);
            life.players[0].hunted = true;
            let found = quarry_after(&mut life, 2);
            assert_eq!(found.is_some(), avenged, "{wait}");
        }
    }

    #[test]
    fn l_alerte_laisse_leur_cible_aux_voisins_deja_en_chasse() {
        let mut life = hunter(vec![visitor(0, 6.0), visitor(1, 9.0)]);
        for (x, quarry) in [(3.5, None), (5.5, Some(Quarry::Player(1)))] {
            let mut ally = Creature::new(&ZOMBIE, [x, 64.0, 0.5], 0.0, Random::seeded(1));
            ally.hunt.quarry = quarry;
            life.herd.add(ally);
        }
        life.creature.struck_by(Quarry::Player(0));
        quarry_after(&mut life, 2).unwrap();
        let known = [0, 1].map(|slot| life.herd.get(slot).unwrap().hunt.quarry);
        assert_eq!(known, [0, 1].map(|who| Some(Quarry::Player(who))));
    }

    #[test]
    fn la_chute_permise_depend_de_la_sante_et_de_la_difficulte() {
        let prey = Some(Quarry::Player(0));
        for (difficulty, health, drop) in [
            (Difficulty::Easy, 20.0, 8),
            (Difficulty::Normal, 20.0, 12),
            (Difficulty::Hard, 20.0, 16),
            (Difficulty::Hard, 10.0, 6),
            (Difficulty::Normal, 10.0, 3),
        ] {
            let mut zombie = hunter(Vec::new()).creature;
            (zombie.difficulty, zombie.health) = (difficulty, health);
            assert_eq!(zombie.longest_drop(), 3);
            zombie.hunt.quarry = prey;
            assert_eq!(zombie.longest_drop(), drop, "{difficulty:?} {health}");
        }
        for (health, drop) in [(20.0, 22), (7.5, 9), (1.0, 3)] {
            let mut creeper = Life::bare("creeper", [0.5, 64.0, 0.5]).creature;
            (creeper.difficulty, creeper.health) = (Difficulty::Easy, health);
            assert_eq!(creeper.longest_drop(), 3);
            creeper.hunt.quarry = prey;
            assert_eq!(creeper.longest_drop(), drop, "creeper {health}");
        }
    }
}
