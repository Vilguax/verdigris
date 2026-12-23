use std::collections::HashMap;

use verdigris_protocol::collision::Aabb;
use verdigris_protocol::{ItemStack, default_state_of_name};

use super::flight::{Arrow, BASE_DAMAGE, Field, Pickup, Ruling, Sound, Strike};
use super::shot::{Shot, plain_ammo};
use crate::creatures::Random;
use crate::difficulty::Difficulty;
use crate::target::{Prey, Target};

const SOUTH: [f64; 3] = [0.0, 0.0, 1.0];
const START: [f64; 3] = [0.5, 1.0, 0.5];
const STONE: &str = "minecraft:stone";

struct Butts {
    blocks: HashMap<[i32; 3], i32>,
    targets: Vec<Target>,
    ruling: Ruling,
    struck: Vec<Prey>,
    dropped: Vec<[f64; 3]>,
}

impl Butts {
    fn new(targets: Vec<Target>, ruling: Ruling) -> Self {
        Butts {
            blocks: HashMap::new(),
            targets,
            ruling,
            struck: Vec::new(),
            dropped: Vec::new(),
        }
    }

    fn built(blocks: &[([i32; 3], &str)]) -> Self {
        let blocks = blocks.iter();
        let state = |name: &str| default_state_of_name(name).unwrap();
        Butts {
            blocks: blocks.map(|(at, name)| (*at, state(name))).collect(),
            ..Butts::new(Vec::new(), Ruling::Refused)
        }
    }
}

impl Field for Butts {
    fn state(&self, at: [i32; 3]) -> i32 {
        self.blocks.get(&at).copied().unwrap_or(0)
    }

    fn around(&self, area: &Aabb) -> Vec<Target> {
        let near = self.targets.iter();
        near.filter(|target| target.bounds().intersects(area))
            .cloned()
            .collect()
    }

    fn shooter(&self, _prey: Prey) -> Option<Aabb> {
        None
    }

    fn strike(&mut self, strike: &Strike) -> Ruling {
        self.struck.push(strike.prey);
        self.ruling
    }

    fn play(&mut self, _at: [f64; 3], _sound: Sound) {}

    fn drop(&mut self, at: [f64; 3], _stack: ItemStack) {
        self.dropped.push(at);
    }
}

fn target(id: i32, z: f64) -> Target {
    Target {
        prey: Prey::Creature(id),
        entity_type: 0,
        feet: [0.5, 0.0, z],
        half: 0.3,
        height: 1.8,
        on_ground: true,
        drift: [0.0; 3],
        alive: true,
        spectator: false,
    }
}

fn arrow(velocity: [f64; 3]) -> Arrow {
    Arrow::new(START, velocity, plain_ammo(), Random::seeded(3))
}

#[test]
fn un_mort_et_un_spectateur_ne_sont_pas_frappes() {
    let mut row = vec![target(1, 1.5), target(2, 2.5), target(3, 3.5)];
    row[0].alive = false;
    row[1].spectator = true;
    let mut butts = Butts::new(row, Ruling::Accepted);
    arrow([0.0, 0.0, 4.0]).tick(&mut butts);
    assert_eq!(butts.struck, [Prey::Creature(3)]);
}

#[test]
fn une_fleche_qui_perce_ne_frappe_personne_deux_fois_et_s_arrete_a_un_refus() {
    for (ruling, struck) in [
        (Ruling::Accepted, vec![Prey::Creature(1), Prey::Creature(2)]),
        (Ruling::Refused, vec![Prey::Creature(1)]),
    ] {
        let mut butts = Butts::new(vec![target(1, 1.5), target(2, 2.2)], ruling);
        let mut arrow = arrow([0.0, 0.0, 4.0]);
        arrow.pierce = 4;
        arrow.tick(&mut butts);
        assert_eq!(butts.struck, struck);
        assert!(!arrow.gone);
    }
}

#[test]
fn une_fleche_refusee_sans_elan_rend_sa_munition_au_survivant_seulement() {
    for (pickup, speed, dropped, gone) in [
        (Pickup::Anyone, 0.003, 1, true),
        (Pickup::Creative, 0.003, 0, true),
        (Pickup::Never, 0.003, 0, true),
        (Pickup::Anyone, 0.004, 0, false),
    ] {
        let mut butts = Butts::new(vec![target(1, 0.801)], Ruling::Refused);
        let mut arrow = arrow([0.0, 0.0, speed]);
        arrow.pickup = pickup;
        arrow.tick(&mut butts);
        assert_eq!(butts.struck.len(), 1);
        assert_eq!((butts.dropped.len(), arrow.gone), (dropped, gone));
        assert!(butts.dropped.iter().all(|at| at[1] == START[1] + 0.1));
    }
}

#[test]
fn une_fleche_plantee_perd_critique_et_perforation_puis_previent_en_tombant() {
    let mut butts = Butts::built(&[([0, 1, 2], STONE)]);
    let mut arrow = arrow([0.0, 0.0, 3.0]);
    (arrow.critical, arrow.pierce) = (true, 2);
    arrow.tick(&mut butts);
    assert!(arrow.planted);
    assert_eq!((arrow.critical, arrow.pierce), (false, 0));
    arrow.jolted = false;
    arrow.tick(&mut butts);
    assert!(arrow.planted && !arrow.jolted);
    butts.blocks.clear();
    arrow.tick(&mut butts);
    assert!(!arrow.planted && arrow.jolted);
}

#[test]
fn le_vide_emporte_la_fleche_a_soixante_quatre_blocs_sous_le_monde() {
    for (height, gone) in [(-127.9, false), (-128.1, true)] {
        let mut arrow = arrow([0.0; 3]);
        arrow.body.pos[1] = height;
        arrow.tick(&mut Butts::built(&[]));
        assert_eq!(arrow.gone, gone, "{height}");
    }
}

#[test]
fn une_fleche_mouillee_s_eteint() {
    for (wet, burning) in [(true, 0), (false, 99)] {
        let mut arrow = arrow(SOUTH);
        (arrow.wet, arrow.burning) = (wet, 100);
        arrow.tick(&mut Butts::built(&[]));
        assert_eq!(arrow.burning, burning);
    }
}

#[test]
fn les_bulles_portent_une_fleche_en_vol_mais_pas_une_plantee() {
    let mut butts = Butts::built(&[([0, 1, 0], "minecraft:bubble_column")]);
    let mut loose = arrow([0.0; 3]);
    loose.body.pos[1] = 1.4;
    loose.tick(&mut butts);
    let sinking = loose.body.velocity[1];
    butts.blocks.clear();
    let mut falling = arrow([0.0; 3]);
    falling.body.pos[1] = 1.4;
    falling.tick(&mut butts);
    assert_ne!(sinking, falling.body.velocity[1]);

    let mut butts = Butts::built(&[([0, 1, 0], "minecraft:bubble_column"), ([0, 0, 0], STONE)]);
    let mut planted = arrow([0.0, -1.0, 0.0]);
    for _ in 0..5 {
        planted.tick(&mut butts);
    }
    assert!(planted.planted);
    assert_eq!(planted.body.velocity, [0.0; 3]);
}

#[test]
fn le_miel_freine_la_chute() {
    let fall = |block: &str| {
        let mut arrow = arrow([0.0, -0.5, 0.0]);
        arrow.body.pos = [1.2, 1.7, 0.5];
        arrow.tick(&mut Butts::built(&[([0, 1, 0], block)]));
        arrow.body.velocity[1]
    };
    assert!(fall("minecraft:honey_block") > -0.2);
    assert!(fall(STONE) < -0.5);
}

#[test]
fn la_difficulte_regle_les_degats_et_la_dispersion_d_une_creature() {
    for (difficulty, spread) in [
        (Difficulty::Easy, 10.0),
        (Difficulty::Normal, 6.0),
        (Difficulty::Hard, 2.0),
    ] {
        let shot = Shot::of_creature(1, START, ([0.5, 0.0, 9.5], 1.8), difficulty);
        assert_eq!((shot.spread, shot.rage), (spread, Some(difficulty)));
        let mut arrow = arrow(SOUTH);
        let mut dice = arrow.dice.clone();
        arrow.rage(difficulty.id());
        let drawn = 0.57425 * (dice.double() - dice.double());
        let mood = f64::from(difficulty.id()) * 0.11 + drawn;
        assert_eq!(arrow.damage, BASE_DAMAGE + mood);
    }
}
