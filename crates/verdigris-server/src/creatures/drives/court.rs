use verdigris_protocol::survival::ENTITY_EVENT_LOVE_HEARTS;

use crate::creatures::arrival::NEWBORN_AGE;
use crate::creatures::creature::{Creature, Note};
use crate::creatures::herd::Kin;
use crate::creatures::mind::Being;
use crate::creatures::random::Random;
use crate::creatures::terrain::Terrain;
use crate::creatures::urges::{Drive, LOOK, MOVE};
use crate::presence::distance_squared;
use crate::teleport::next_rand;

const REACH: f64 = 8.0;
const LONGEST: i32 = 60;
const COURTSHIP: i32 = 30;
const TOUCHING_SQUARED: f64 = 9.0;
const PARENT_AGE: i32 = 6000;
const MOST_POINTS: i32 = 7;

#[derive(Debug, Clone)]
pub(crate) struct Court {
    pace: f64,
    partner: Option<Kin>,
    spent: i32,
}

impl Court {
    pub(crate) fn new(pace: f64) -> Self {
        Court {
            pace,
            partner: None,
            spent: 0,
        }
    }
}

impl Drive for Court {
    const HOLDS: &'static [usize] = &[MOVE, LOOK];

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        if being.body.love <= 0 {
            return false;
        }
        let body = &*being.body;
        let near = |best: f64, distance: f64| distance <= REACH * REACH && distance < best;
        let suits = |other: &Creature| other.love > 0;
        let area = body.bounds().inflate([REACH; 3]);
        self.partner = being.scene.nearest_kin(body, &area, suits, near);
        self.partner.is_some()
    }

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        let partner = self.partner.as_mut();
        let partner = partner.and_then(|kin| being.scene.herd.find(kin));
        self.spent < LONGEST && partner.is_some_and(|other| other.is_alive() && other.love > 0)
    }

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {
        self.partner = None;
        self.spent = 0;
    }

    fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        let Some(kin) = self.partner.as_mut() else {
            return;
        };
        let Some((pos, eye)) = being
            .scene
            .herd
            .find(kin)
            .map(|other| (other.pos, other.eye()))
        else {
            return;
        };
        being.limbs.gaze.rest_on(eye);
        being.follow(pos, self.pace);
        self.spent += 1;
        if self.spent >= COURTSHIP && distance_squared(being.body.pos, pos) < TOUCHING_SQUARED {
            breed(being, kin);
        }
    }
}

fn breed<T: Terrain>(being: &mut Being<'_, '_, T>, kin: &mut Kin) {
    let Being { body, scene, .. } = being;
    let mine = body.marks.coat;
    let theirs = scene.herd.find(kin).map_or(mine, |one| one.marks.coat);
    let attire = &body.species.attire;
    let coat = attire.inherit([mine, theirs], &mut body.dice, scene.dice);
    let dice = Random::seeded(next_rand(scene.seeds) as i64);
    let mut newborn = Creature::new(body.species, body.pos, 0.0, dice);
    newborn.age = NEWBORN_AGE;
    newborn.marks.coat = coat;
    body.set_age(PARENT_AGE, scene.terrain);
    body.love = 0;
    if scene.herd.find(kin).is_some()
        && let Some(mut partner) = scene.herd.take(kin.slot)
    {
        partner.set_age(PARENT_AGE, scene.terrain);
        partner.love = 0;
        scene.herd.put_back(kin.slot, partner);
    }
    scene.notes.push(Note::Status(ENTITY_EVENT_LOVE_HEARTS));
    scene.notes.push(Note::Orb {
        at: body.pos,
        value: body.dice.bounded(MOST_POINTS) + 1,
        lane: None,
    });
    scene.herd.add(newborn);
}
