use tokio::sync::mpsc::UnboundedReceiver;
use verdigris_protocol::{
    BlockPos, Direction, ENTITY_POSITION_SYNC_ID, MOVE_ENTITY_POS_ID, MOVE_ENTITY_POS_ROT_ID,
    read_var_int, write_var_int,
};

use super::super::species::{SKELETON, SPIDER};
use super::*;
use crate::presence::distance_squared;
use crate::presence::scene::{packets, scene};
use crate::registry::{Outbound, PlayerRegistry};
use crate::simulation::TickingSections;

const FLOOR: BlockPos = BlockPos { x: 9, y: -61, z: 0 };
const HOME: [f64; 3] = [9.5, -60.0, 0.5];
const NIGHT: i64 = 18_000;

struct Field {
    registry: PlayerRegistry,
    world: World,
    channel: UnboundedReceiver<Outbound>,
}

impl Field {
    fn new() -> Self {
        let (registry, world, mut channels) = scene(1);
        registry.set_overworld_time(NIGHT);
        registry.set_gamemode(1, 0);
        let mut store = registry.creatures.lock();
        (store.rng, store.dice) = (1, Random::seeded(1));
        drop(store);
        Field {
            registry,
            world,
            channel: channels.remove(0),
        }
    }

    fn hatch(&mut self) -> Option<[i32; 2]> {
        let mut store = self.registry.creatures.lock();
        store.herd.retain(|_| false);
        store.links.clear();
        drop(store);
        packets(&mut self.channel);
        let creatures = &self.registry.creatures;
        let up = Direction::Up;
        let born = creatures.hatch(&self.registry, &self.world, &SPIDER, FLOOR, up);
        let store = creatures.lock();
        let ids: Vec<i32> = store.links.iter().map(|link| link.presence.id()).collect();
        assert_eq!(born, Some(ids[0]));
        let [spider, skeleton] = ids[..] else {
            return None;
        };
        let [under, over] = [0, 1].map(|slot| store.herd.get(slot).unwrap());
        assert_eq!([under.species, over.species], [&SPIDER, &SKELETON]);
        assert_eq!((under.pos, over.pos, over.yaw), (HOME, HOME, under.yaw));
        let links = [under, over].map(|one| (one.saddle.mount, one.saddle.rider));
        assert_eq!(links, [(None, Some(1)), (Some(0), None)]);
        Some([spider, skeleton])
    }

    fn mounted(&mut self) -> [i32; 2] {
        let mut hatched = (0..5_000).filter_map(|_| self.hatch());
        hatched.next().unwrap()
    }

    fn run(&self) {
        self.registry.tick_time();
        self.registry.arrows.tick(&self.registry, &self.world);
        let sections = &mut TickingSections::default();
        let creatures = &self.registry.creatures;
        creatures.tick(&self.registry, &self.world, sections);
    }
}

#[test]
fn un_oeuf_d_araignee_sur_cent_amene_une_cavaliere() {
    let mut field = Field::new();
    let mounted = (0..3_000).filter(|_| field.hatch().is_some()).count();
    assert!((6..=70).contains(&mounted), "{mounted}");
}

#[test]
fn la_cavaliere_s_annonce_armee_apres_son_araignee() {
    let mut field = Field::new();
    let [spider, skeleton] = field.mounted();
    field.run();
    let told = packets(&mut field.channel).into_iter().filter_map(|told| {
        let (id, body) = told;
        let what = match id {
            play_cb::ADD_ENTITY => "ajout",
            play_cb::SET_ENTITY_DATA => "etat",
            play_cb::SET_EQUIPMENT => "arme",
            play_cb::SET_PASSENGERS => "porte",
            _ => return None,
        };
        let who = read_var_int(&body).unwrap()?.0;
        assert!([spider, skeleton].contains(&who));
        let who = if who == spider {
            "araignee"
        } else {
            "squelette"
        };
        Some(format!("{what} {who}"))
    });
    let told: Vec<String> = told.collect();
    let wanted = [
        "ajout araignee",
        "etat araignee",
        "porte araignee",
        "ajout squelette",
        "etat squelette",
        "arme squelette",
        "porte araignee",
        "porte araignee",
    ];
    assert_eq!(told[..8], wanted);
    assert!(told[8..].iter().all(|one| !one.starts_with("porte")));
}

#[test]
fn la_cavaliere_mene_l_araignee_au_joueur_et_tire_de_son_dos() {
    let mut field = Field::new();
    let [spider, skeleton] = field.mounted();
    let mut farthest: f64 = 0.0;
    for _ in 0..200 {
        field.run();
        let store = field.registry.creatures.lock();
        let away = distance_squared(store.herd.get(0).unwrap().pos, HOME);
        farthest = farthest.max(away.sqrt());
    }
    let mut owner = Vec::new();
    write_var_int(skeleton, &mut owner);
    let arrow = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:arrow").unwrap();
    let (mut arrows, mut steps) = (0, 0);
    for (id, body) in packets(&mut field.channel) {
        let Some((who, read)) = read_var_int(&body).unwrap() else {
            continue;
        };
        match id {
            play_cb::ADD_ENTITY => {
                let kind = read_var_int(&body[read + 16..]).unwrap().unwrap().0;
                arrows += usize::from(kind == arrow && body.ends_with(&owner));
            }
            ENTITY_POSITION_SYNC_ID | MOVE_ENTITY_POS_ID | MOVE_ENTITY_POS_ROT_ID => {
                assert_ne!(who, skeleton);
                steps += usize::from(who == spider);
            }
            _ => {}
        }
    }
    assert!(arrows >= 2 && steps >= 10, "{arrows} {steps}");
    assert!(farthest > 1.5, "{farthest}");
    let store = field.registry.creatures.lock();
    let [under, over] = [0, 1].map(|slot| store.herd.get(slot).unwrap());
    let mut seated = over.clone();
    seated.sit_on(under);
    assert_eq!((over.pos, over.trunk), (seated.pos, under.trunk));
}
