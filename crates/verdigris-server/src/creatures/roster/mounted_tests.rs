use std::collections::HashSet;

use tokio::sync::mpsc::UnboundedReceiver;
use verdigris_protocol::damage::GENERIC;
use verdigris_protocol::{
    ENTITY_POSITION_SYNC_ID, MOVE_ENTITY_POS_ID, MOVE_ENTITY_POS_ROT_ID, MOVE_ENTITY_ROT_ID,
    ROTATE_HEAD_ID, read_var_int,
};

use super::super::creature::Creature;
use super::super::health::{Hit, hurt};
use super::super::quarry::Quarry;
use super::super::random::Random;
use super::super::saddle::{Partner, Saddle};
use super::super::species::{CHICKEN, ZOMBIE};
use super::super::spoils::Toll;
use super::*;
use crate::attributes::Attribute;
use crate::difficulty::Difficulty;
use crate::presence::scene::{packets, scene};
use crate::registry::{Outbound, PlayerRegistry};
use crate::simulation::TickingSections;

const GROUND: [f64; 3] = [4.5, -60.0, 0.5];
const NIGHT: i64 = 18_000;
const MOUNT: usize = 0;
const RIDER: usize = 1;

struct Pair {
    registry: PlayerRegistry,
    world: World,
    channels: Vec<UnboundedReceiver<Outbound>>,
    ids: [i32; 2],
}

fn pair(viewers: i32) -> Pair {
    let (registry, world, channels) = scene(viewers);
    registry.set_overworld_time(NIGHT);
    let mut store = registry.creatures.lock();
    let mut rider = Creature::new(&ZOMBIE, GROUND, 30.0, Random::seeded(2));
    rider.set_small(true);
    let mount = Creature::new(&CHICKEN, GROUND, 30.0, Random::seeded(1));
    assert_eq!(
        store.enter(rider, Some(Partner::Mount(Box::new(mount)))),
        Some(RIDER)
    );
    for slot in [MOUNT, RIDER] {
        let creature = store.herd.get_mut(slot).unwrap();
        creature.mind = Some(Box::default());
        creature.silence = -100_000;
    }
    let ids = [MOUNT, RIDER].map(|slot| store.links[slot].presence.id());
    drop(store);
    Pair {
        registry,
        world,
        channels,
        ids,
    }
}

impl Pair {
    fn run(&self, ticks: usize) {
        for _ in 0..ticks {
            self.registry.tick_time();
            let sections = &mut TickingSections::default();
            self.registry
                .creatures
                .tick(&self.registry, &self.world, sections);
        }
    }

    fn change(&self, slot: usize, act: impl FnOnce(&mut Creature)) {
        act(self.registry.creatures.lock().herd.get_mut(slot).unwrap());
    }

    fn slay(&self, slot: usize) {
        self.wound(slot, 100.0);
    }

    fn wound(&self, slot: usize, amount: f32) {
        self.change(slot, |creature| {
            let mut toll = Toll {
                notes: &mut Vec::new(),
                dice: &mut Random::seeded(1),
                sequences: &self.registry.sequences,
                yields: true,
            };
            assert!(hurt(creature, &Hit::of(GENERIC, amount), &mut toll));
        });
    }

    fn told(&mut self, viewer: usize) -> Vec<String> {
        let name = |id: i32| match self.ids.iter().position(|known| *known == id) {
            Some(MOUNT) => "poule",
            Some(RIDER) => "petit",
            _ => "autre",
        };
        let found = packets(&mut self.channels[viewer]);
        let told = found.into_iter().filter_map(|(id, payload)| {
            let mut rest = &payload[..];
            let mut next = || {
                let (value, read) = read_var_int(rest).unwrap()?;
                rest = &rest[read..];
                Some(value)
            };
            let what = match id {
                play_cb::ADD_ENTITY => "ajout",
                play_cb::SET_ENTITY_MOTION => "vitesse",
                ENTITY_POSITION_SYNC_ID => "place",
                MOVE_ENTITY_POS_ID | MOVE_ENTITY_POS_ROT_ID => "pas",
                MOVE_ENTITY_ROT_ID => "regard",
                ROTATE_HEAD_ID => "tete",
                play_cb::REMOVE_ENTITIES => {
                    next()?;
                    "retrait"
                }
                play_cb::SET_PASSENGERS => {
                    let mount = name(next()?);
                    let count = next()?;
                    let riders: Vec<&str> = (0..count).filter_map(|_| next()).map(name).collect();
                    return Some(format!("{mount} porte [{}]", riders.join(" ")));
                }
                _ => return None,
            };
            Some(format!("{what} {}", name(next()?)))
        });
        told.collect()
    }
}

const ARRIVAL: [&str; 4] = [
    "ajout poule",
    "poule porte [petit]",
    "ajout petit",
    "poule porte [petit]",
];

#[test]
fn le_couple_s_annonce_la_monture_d_abord() {
    let mut pair = pair(2);
    let nothing = HashSet::new();
    pair.registry.update_sent_chunks(2, &nothing);
    pair.run(1);
    let first = pair.told(0);
    assert_eq!(first[..4], ARRIVAL);
    assert_eq!(first[4], "poule porte [petit]");
    assert_eq!(first.iter().filter(|one| one.contains("porte")).count(), 3);
    pair.run(9);
    assert!(pair.told(0).iter().all(|one| !one.contains("porte")));
    assert!(pair.told(1).is_empty());
    pair.registry
        .update_sent_chunks(2, &HashSet::from([(0, 0)]));
    pair.run(1);
    let late = pair.told(1);
    assert_eq!(late[..4], ARRIVAL);
    assert!(late[4..].iter().all(|one| !one.contains("porte")));
}

#[test]
fn le_cavalier_suit_sa_monture_sans_dire_sa_place() {
    let mut pair = pair(1);
    pair.run(1);
    pair.told(0);
    let [mut steps, mut turns] = [0; 2];
    for now in 0..60_u8 {
        pair.change(MOUNT, |mount| mount.velocity[0] = 0.2);
        pair.change(RIDER, |rider| rider.head = f32::from(now) * 5.0);
        pair.run(1);
        let told = pair.told(0);
        steps += told.iter().filter(|one| *one == "pas poule").count();
        turns += told.iter().filter(|one| *one == "tete petit").count();
        for silent in ["pas petit", "place petit", "vitesse petit"] {
            assert!(!told.iter().any(|one| one == silent), "{now} {told:?}");
        }
        let store = pair.registry.creatures.lock();
        let [mount, rider] = [MOUNT, RIDER].map(|slot| store.herd.get(slot).unwrap());
        let mut seated = rider.clone();
        seated.sit_on(mount);
        assert_eq!((rider.pos, rider.trunk), (seated.pos, seated.trunk));
        assert!(!rider.on_ground && rider.pos[1] > mount.pos[1] + 0.5);
    }
    assert!(steps >= 15 && turns >= 15, "{steps} {turns}");
}

#[test]
fn seul_un_coup_fait_dire_la_vitesse_du_cavalier() {
    let mut pair = pair(1);
    pair.run(1);
    pair.told(0);
    let spoken = |told: Vec<String>| told.iter().filter(|one| *one == "vitesse petit").count();
    for _ in 0..20 {
        pair.change(RIDER, |rider| rider.pushed(0.05, 0.0));
        pair.run(1);
        assert_eq!(spoken(pair.told(0)), 0);
    }
    pair.wound(RIDER, 1.0);
    pair.run(1);
    assert_eq!(spoken(pair.told(0)), 1);
    pair.run(5);
    assert_eq!(spoken(pair.told(0)), 0);
}

#[test]
fn un_cavalier_dans_un_chunk_endormi_suit_sa_monture() {
    let mut pair = pair(1);
    pair.registry = pair.registry.with_distances(2, 2);
    for z in -1..=1 {
        pair.world.chunk(3, z);
    }
    pair.change(MOUNT, |mount| {
        (mount.pos, mount.yaw) = ([47.95, -60.0, 0.5], 90.0);
    });
    for _ in 0..10 {
        pair.change(MOUNT, |mount| mount.velocity[2] = 0.2);
        pair.run(1);
    }
    let store = pair.registry.creatures.lock();
    let [mount, rider] = [MOUNT, RIDER].map(|slot| store.herd.get(slot).unwrap());
    assert!(mount.pos[0] < 48.0 && rider.pos[0] > 48.0);
    assert!(store.links[MOUNT].active && !store.links[RIDER].active);
    assert!(mount.pos[2] > 1.5, "{:?}", mount.pos);
    let mut seated = rider.clone();
    seated.sit_on(mount);
    assert_eq!(rider.pos, seated.pos);
}

#[test]
fn un_cavalier_frappe_en_difficile_appelle_un_renfort() {
    let pair = pair(1);
    pair.registry.set_gamemode(1, 0);
    pair.registry.update_difficulty(|state| {
        state.value = Difficulty::Hard;
        true
    });
    pair.registry.creatures.lock().dice = Random::seeded(1);
    let odds = Attribute::SpawnReinforcements;
    pair.change(RIDER, |rider| rider.attributes.set_base(odds, 1.0));
    for _ in 0..15 {
        pair.change(RIDER, |rider| {
            (rider.health, rider.guard) = (20.0, 0);
            rider.hunt.quarry = Some(Quarry::Player(1));
        });
        pair.wound(RIDER, 1.0);
        pair.run(1);
        if pair.registry.creatures.lock().herd.len() > 2 {
            return;
        }
    }
    panic!("aucun renfort");
}

#[test]
fn la_mort_du_cavalier_rend_la_poule_libre_au_tick_suivant() {
    let mut pair = pair(1);
    pair.run(3);
    pair.told(0);
    pair.slay(RIDER);
    pair.run(1);
    assert_eq!(pair.told(0).last().unwrap(), "vitesse petit");
    pair.run(18);
    assert!(!pair.told(0).contains(&"vitesse petit".to_owned()));
    assert_eq!(pair.registry.creatures.lock().herd.len(), 2);
    pair.told(0);
    pair.run(1);
    assert_eq!(pair.told(0).last().unwrap(), "retrait petit");
    pair.run(1);
    assert_eq!(pair.told(0)[0], "poule porte []");
    let store = pair.registry.creatures.lock();
    let mount = store.herd.get(MOUNT).unwrap();
    assert!(store.herd.len() == 1 && !mount.is_ridden() && !mount.lasting);
}

#[test]
fn la_mort_de_la_poule_pose_le_cavalier_ou_il_est() {
    let mut pair = pair(1);
    pair.run(3);
    pair.slay(MOUNT);
    pair.run(19);
    let seated = pair.registry.creatures.lock().herd.get(RIDER).unwrap().pos;
    pair.told(0);
    pair.run(1);
    assert!(pair.told(0).contains(&"retrait poule".to_owned()));
    {
        let store = pair.registry.creatures.lock();
        let rider = store.herd.get(MOUNT).unwrap();
        assert_eq!((store.herd.len(), rider.saddle), (1, Saddle::default()));
        assert_eq!([rider.pos[0], rider.pos[2]], [seated[0], seated[2]]);
        assert!(rider.pos[1] < seated[1] && rider.velocity[1] < -0.1);
    }
    pair.run(3);
    let told = pair.told(0);
    let place = told.iter().position(|one| one == "place petit");
    let step = told.iter().position(|one| one == "pas petit");
    assert!(place.is_some() && step.is_none_or(|step| place < Some(step)));
    pair.run(10);
    let store = pair.registry.creatures.lock();
    assert_eq!(store.herd.get(MOUNT).unwrap().pos[1], GROUND[1]);
}

#[test]
fn en_paisible_le_cavalier_part_et_la_poule_reste() {
    let mut pair = pair(1);
    pair.run(2);
    pair.told(0);
    pair.registry.update_difficulty(|state| {
        state.value = Difficulty::Peaceful;
        true
    });
    pair.run(1);
    assert_eq!(pair.told(0).last().unwrap(), "retrait petit");
    pair.run(1);
    assert_eq!(pair.told(0)[0], "poule porte []");
    let store = pair.registry.creatures.lock();
    assert_eq!(store.herd.len(), 1);
    assert_eq!(store.herd.get(MOUNT).unwrap().species.name, CHICKEN.name);
}
