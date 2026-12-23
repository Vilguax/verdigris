use serde_json::{Value, json};
use verdigris_protocol::{EntityDataValue, ItemStack, item_name_of_id};

use super::arrival::tests::redraw;
use super::arrival::{Band, Setting, join};
use super::coat::Climate;
use super::creature::{Creature, Note};
use super::fuse::Fuse;
use super::guise::Guise;
use super::peril::Peril;
use super::quarry::Quarry;
use super::random::Random;
use super::replay::Life;
use super::species::CREEPER;
use super::stage::{Stage, read, state_of};
use super::step::Fate;
use super::terrain::Terrain;
use super::zombie::tests::rows;
use crate::assault::Manner;
use crate::difficulty::Difficulty;
use crate::presence::distance_squared;
use crate::target::Prey;

const BIRTHS: &str = include_str!("../../../../tests-data/creeper-births.json");
const SWELL: usize = 1;
const BRAWL: usize = 4;

fn walking_away() -> Value {
    json!({
        "kind": "creeper", "id": 1, "pos": "-3.5 64.0 3.4933687831458715", "yaw": 0, "on_ground": true,
        "seed": 623_265_531_366_i64, "level_seed": 304_094_011_142_i64, "burning": 0,
        "difficulty": "normal", "hour": 18000, "darkness": 11, "sky": {}, "floor": "grass_block", "blocks": {},
        "players": [["-2.2566595142740495 64.0 4.996071149124346",
                     "0.25428721473623617 0.0 0.24049534802504452", null]],
        "others": [], "hits": [],
    })
}

#[test]
fn un_joueur_qui_s_eloigne_fait_degonfler() {
    let record = walking_away();
    let mut life = Life::<Stage>::staged(&record);
    let mut seen = Vec::new();
    for now in 1..=27 {
        assert_eq!(life.advance(&record, now), Fate::Stays);
        let creeper = &life.creature;
        let away = distance_squared(creeper.pos, life.players[0].pos);
        let mind = creeper.mind.as_ref().unwrap();
        let active: Vec<usize> = mind.urges.active().collect();
        let Fuse {
            swelling, trend, ..
        } = creeper.fuse;
        let hunting = mind.targets.active().next() == Some(0);
        seen.push((format!("{away:.2}"), swelling, trend, hunting, active));
        let state = format!("{:012x}", creeper.dice.state());
        match now {
            17 => assert_eq!(state, "87e11ae2642b"),
            27 => assert_eq!(state, "aa04105a9630"),
            _ => {}
        }
    }
    for (now, away, swelling, trend, urges) in [
        (2, "7.00", 0, -1, None),
        (3, "8.97", 0, 1, Some(vec![SWELL])),
        (4, "11.18", 1, 1, Some(vec![SWELL])),
        (14, "46.79", 11, 1, Some(vec![SWELL])),
        (15, "51.69", 12, -1, Some(vec![SWELL])),
        (16, "56.85", 11, -1, Some(vec![SWELL])),
        (17, "62.24", 10, -1, Some(vec![])),
        (21, "85.13", 6, -1, Some(vec![BRAWL])),
        (27, "112.10", 0, -1, Some(vec![BRAWL])),
    ] {
        let hunting = urges.is_some();
        let known = (
            away.to_owned(),
            swelling,
            trend,
            hunting,
            urges.unwrap_or_default(),
        );
        assert_eq!(seen[now - 1], known, "tick {now}");
    }
}

fn dropped(height: f64, block: &str) -> (Vec<i32>, f32) {
    let mut life = Life::bare("creeper", [0.5, 64.0 + height, 0.5]);
    life.creature.mind = Some(Box::default());
    life.terrain.place([0, 63, 0], state_of(block));
    let mut swollen = Vec::new();
    for _ in 0..200 {
        let before = life.creature.fuse.swelling;
        assert_eq!(life.pass(), Fate::Stays);
        let after = life.creature.fuse.swelling;
        if after > before {
            swollen.push(after);
        }
    }
    (swollen, 20.0 - life.creature.health)
}

#[test]
fn la_chute_avance_la_meche_sans_jamais_la_finir() {
    assert_eq!(dropped(1.0, "stone"), (vec![1], 0.0));
    assert_eq!(dropped(2.5, "stone"), (vec![3], 0.0));
    assert_eq!(
        dropped(2.5, "slime_block"),
        (vec![3, 2, 2, 1, 1, 1, 1], 0.0)
    );
    assert_eq!(dropped(8.0, "hay_block"), (vec![12], 1.0));
    assert_eq!(dropped(18.0, "stone"), (vec![25], 15.0));
    for (before, after) in [(28, 25), (29, 25), (0, 3)] {
        let mut fuse = Fuse {
            swelling: before,
            ..Fuse::default()
        };
        fuse.jolt(2.5);
        assert_eq!(fuse.swelling, after);
        fuse.jolt(f64::MAX);
        assert_eq!(fuse.swelling, 25);
    }
}

#[test]
fn un_creeper_allume_explose_au_dernier_tick_de_sa_meche() {
    for length in [3, 10, 30] {
        let mut life = Life::bare("creeper", [0.5, 64.0, 0.5]);
        life.creature.fuse.length = length;
        life.creature.fuse.lit = true;
        for now in 1..length {
            assert_eq!(life.pass(), Fate::Stays, "{now} sur {length}");
            assert_eq!(life.creature.fuse.swelling, now);
            assert_eq!(life.creature.fuse.trend, -1);
        }
        assert_eq!(life.pass(), Fate::Bursts);
        let primed = |note: &&Note| {
            **note
                == Note::Sound {
                    name: "minecraft:entity.creeper.primed",
                    volume: 1.0,
                    pitch: 0.5,
                }
        };
        assert_eq!(life.notes.iter().filter(primed).count(), 1);
    }
}

#[test]
fn ses_pas_sont_ceux_du_bloc_et_il_n_a_pas_de_voix() {
    for (block, name, volume, pitch) in [
        ("emerald_block", "minecraft:block.metal.step", 1.0, 1.5),
        ("anvil", "minecraft:block.anvil.step", 0.3, 1.0),
    ] {
        let mut life = Life::bare("creeper", [0.5, 64.0, 0.5]);
        life.terrain = Stage::new(block, &json!({}));
        life.creature.mind = Some(Box::default());
        life.creature.silence = 100_000;
        for _ in 0..30 {
            life.creature.velocity[0] = 0.2;
            assert_eq!(life.pass(), Fate::Stays);
        }
        let volume = volume * 0.15;
        let step = Note::Sound {
            name,
            volume,
            pitch,
        };
        let heard = &life.notes;
        assert!(heard.len() >= 3, "{heard:?}");
        assert!(heard.iter().all(|note| *note == step), "{heard:?}");
    }
}

#[test]
fn un_creeper_mort_ne_gonfle_plus() {
    let mut life = Life::bare("creeper", [0.5, 64.0, 0.5]);
    life.creature.fuse.lit = true;
    (0..10).for_each(|_| assert_eq!(life.pass(), Fate::Stays));
    life.creature.health = 0.0;
    (0..19).for_each(|_| assert_eq!(life.pass(), Fate::Stays));
    assert_eq!(life.creature.fuse.swelling, 10);
    assert_eq!(life.pass(), Fate::Leaves);
}

#[test]
fn seul_un_squelette_lui_fait_lacher_un_disque() {
    for (killer, discs) in [("skeleton", 1), ("zombie", 0)] {
        let mut life = Life::bare(killer, [0.5, 64.0, 0.5]);
        let mut creeper = Creature::new(&CREEPER, [1.5, 64.0, 0.5], 0.0, Random::seeded(0));
        (creeper.id, creeper.health) = (7, 1.0);
        life.herd.add(creeper);
        let accepted = life.on_scene(|body, scene| {
            let prey = Quarry::from(Prey::Creature(7));
            scene.deal(body, prey, 5.0, Manner::Strike { shove: 0.0 })
        });
        assert!(accepted);
        let echoes = life.strife.echoes.iter();
        let dropped = echoes.filter(|(_, note)| is_disc(note));
        assert_eq!(dropped.count(), discs, "{killer}");
    }
}

fn is_disc(note: &Note) -> bool {
    let Note::Drop {
        stack: ItemStack::Item { item, .. },
        ..
    } = note
    else {
        return false;
    };
    item_name_of_id(*item).is_some_and(|name| name.starts_with("minecraft:music_disc_"))
}

#[test]
fn la_puissance_suit_le_rayon_et_la_charge() {
    let power = |radius, charged| {
        Fuse {
            radius,
            charged,
            ..Fuse::default()
        }
        .power()
    };
    assert_eq!(
        [power(3, false), power(3, true), power(1, true)],
        [3.0, 6.0, 2.0]
    );
}

#[test]
fn le_gonflement_la_charge_et_l_allumage_se_montrent() {
    let mut creeper = Creature::new(&CREEPER, [0.5, 64.0, 0.5], 0.0, Random::seeded(1));
    let calm = Guise::of(&creeper);
    assert_eq!(calm.changes(&Guise::plain(&CREEPER)).len(), 1, "la santé");
    creeper.fuse.lean(true);
    creeper.fuse.charged = true;
    creeper.fuse.lit = true;
    let shown = Guise::of(&creeper).changes(&calm);
    let truth = |index| (index, EntityDataValue::Bool(true));
    assert_eq!(
        shown,
        [(16, EntityDataValue::VarInt(1)), truth(17), truth(18)]
    );
}

#[test]
fn les_48_creepers_de_24_groupes_naissent_comme_dans_le_jeu() {
    let mut count = 0;
    let groups = rows(BIRTHS, "births");
    for group in &groups {
        let setting = Setting {
            climate: Climate::Temperate,
            peril: Peril {
                difficulty: Difficulty::parse(group[1].as_str().unwrap()).unwrap(),
                local: group[2].as_f64().unwrap() as f32,
            },
            festive: false,
        };
        let seed = group[0].as_i64().unwrap();
        let (mut dice, mut band) = (Random::seeded(seed), Band::default());
        for told in group[3].as_array().unwrap() {
            let mut creeper = Creature::new(&CREEPER, [0.5; 3], 0.0, Random::seeded(1));
            assert!(join(&mut creeper, &mut band, &setting, &mut 1, &mut dice).is_none());
            assert_eq!(creeper.marks.left_handed, told[0] == "l");
            assert_eq!(creeper.range(), read::<f64>(told[1].as_str().unwrap()));
            assert_eq!(creeper.dice.state(), Random::seeded(1).state());
            assert_eq!(creeper.fuse, Fuse::default());
            count += 1;
        }
        let mut reference = Random::seeded(seed);
        for draw in group[4].as_array().unwrap() {
            redraw(&mut reference, draw.as_str().unwrap());
        }
        assert_eq!(dice.state(), reference.state(), "{group}");
    }
    assert_eq!((groups.len(), count), (24, 48));
}
