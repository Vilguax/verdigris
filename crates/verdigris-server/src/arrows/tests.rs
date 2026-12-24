use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::mpsc::UnboundedReceiver;
use verdigris_protocol::combat_tables::WornSlot;
use verdigris_protocol::damage::{ARROW as ARROW_DAMAGE, EXPLOSION};
use verdigris_protocol::nbtfile::{Compound, Tag, TagList, decode_nbt, encode_nbt};
use verdigris_protocol::survival::packet_ids::clientbound as survival_cb;
use verdigris_protocol::{
    Component, ENTITY_POSITION_SYNC_ID, FlatGenerator, GameMode, MOVE_ENTITY_POS_ROT_ID,
    block_of_state, default_state_of_name, item_id_of_name, item_name_of_id, read_var_int,
    state_with,
};

use super::flight::QUIVER;
use super::record::write;
use super::shot::plain_ammo;
use super::*;
use crate::assault::{Assault, Body, Manner, Reception, Verdict, receive};
use crate::attributes::tests::raise;
use crate::attributes::{Attribute, Attributes};
use crate::creatures::Creatures;
use crate::dice::tests::{Draw, Script};
use crate::difficulty::Difficulty;
use crate::enchants::tests::enchanted;
use crate::guard::{Effects, Gear, Report, Shield};
use crate::presence::scene::{ids, packets, scene as set_scene};
use crate::rules::RuleSet;
use crate::saving::write_out;
use crate::storage::{ChunkStore, DiskLoader};
use crate::target::Prey;
use crate::vitals::tests::primed;
use crate::vitals::{Attacker, DamageSource, Rules, Vitals};

type Channel = UnboundedReceiver<Outbound>;
type Packets = Vec<(i32, Vec<u8>)>;

const SEED: u64 = 42;
const EYE: [f64; 3] = [0.5, -58.48, 0.5];
const EAST: [f64; 3] = [1.0, 0.0, 0.0];
const VICTIM: [f64; 3] = [6.5, -60.0, 0.5];
const FLOOR: f64 = -59.94999999925494;

struct Blow {
    source: DamageSource,
    amount: f32,
    assault: Arc<Assault>,
}

fn received(channel: &mut Channel) -> (Packets, Vec<Blow>) {
    let (sender, mut frames) = unbounded_channel();
    let mut blows = Vec::new();
    while let Ok(told) = channel.try_recv() {
        match told {
            Outbound::Control(ControlMsg::Hurt {
                source,
                amount,
                assault: Some(assault),
            }) => blows.push(Blow {
                source,
                amount,
                assault,
            }),
            other => sender.send(other).unwrap(),
        }
    }
    (packets(&mut frames), blows)
}

fn scene(players: i32) -> (PlayerRegistry, World, Vec<Channel>) {
    let scene = set_scene(players);
    scene.0.arrows.lock().rng = SEED;
    scene
}

fn run(registry: &PlayerRegistry, world: &World, ticks: usize) {
    for _ in 0..ticks {
        registry.arrows.tick(registry, world);
    }
}

fn place(registry: &PlayerRegistry, uuid: u128, [x, y, z]: [f64; 3]) {
    registry.set_position(uuid, x, y, z, true);
}

fn look_at<R>(registry: &PlayerRegistry, id: i32, act: impl FnOnce(&mut Link) -> R) -> R {
    act(registry.arrows.lock().arrows.get_mut(&id).unwrap())
}

fn count(registry: &PlayerRegistry) -> usize {
    registry.arrows.lock().arrows.len()
}

fn bow(kind: &str, levels: &[(&str, i32)]) -> Option<ItemSlot> {
    let item = item_id_of_name(&format!("minecraft:{kind}")).unwrap();
    Some(enchanted(item, levels))
}

fn east(power: f32) -> Shot {
    Shot {
        shooter: Some(Prey::Player(1)),
        ..Shot::new(EYE, EAST, power, 0.0)
    }
}

fn planted(registry: &PlayerRegistry, world: &World, pickup: Pickup) -> i32 {
    let shot = Shot {
        pickup,
        ..Shot::new([1.5, -59.6, 0.5], [0.0, -1.0, 0.0], 0.6, 0.0)
    };
    let id = registry.arrows.launch(registry, shot).unwrap();
    run(registry, world, 2);
    look_at(registry, id, |link| {
        assert_eq!((link.arrow.planted, link.arrow.shake), (true, QUIVER - 1));
        assert_eq!(link.arrow.body.pos, [1.5, FLOOR, 0.5]);
    });
    id
}

#[test]
fn deux_joueurs_voient_la_fleche_partir_se_planter_et_se_repeter() {
    let (registry, world, mut channels) = scene(2);
    let shot = Shot {
        critical: true,
        ..east(1.0)
    };
    let id = registry.arrows.launch(&registry, shot).unwrap();
    let mut told: Vec<Packets> = Vec::new();
    for _ in 0..61 {
        run(&registry, &world, 1);
        let [one, other] = [0, 1].map(|rank| received(&mut channels[rank]).0);
        assert_eq!(one, other);
        told.push(one);
    }
    let first = &told[0];
    assert_eq!(
        ids(first),
        [
            play_cb::BUNDLE_DELIMITER,
            play_cb::ADD_ENTITY,
            play_cb::SET_ENTITY_DATA,
            play_cb::BUNDLE_DELIMITER,
            MOVE_ENTITY_POS_ROT_ID,
            play_cb::SET_ENTITY_DATA,
        ]
    );
    let (shown, read) = read_var_int(&first[1].1).unwrap().unwrap();
    assert_eq!((shown, first[1].1.last()), (id, Some(&1)), "le tireur");
    assert_eq!(first[1].1[read + 16], 6, "minecraft:arrow");
    assert_eq!(first[2].1[read..], [8, 0, 1, 0xFF]);
    assert_eq!(first[2], first[5]);
    assert_eq!(first[4].1[read + 1..], [0, 0, 0, 0, 0, 0, 63, 0]);
    let landed = &told[9].last().unwrap().1[read..];
    assert_eq!(landed, [8, 0, 0, 10, 8, 1, 0xFF]);
    let told: Vec<(usize, Vec<i32>)> = told
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, found)| !found.is_empty())
        .map(|(tick, found)| (tick, ids(found)))
        .collect();
    let moved = vec![MOVE_ENTITY_POS_ROT_ID];
    assert_eq!(
        told,
        [
            (8, vec![survival_cb::SOUND]),
            (
                9,
                vec![
                    play_cb::SET_ENTITY_MOTION,
                    ENTITY_POSITION_SYNC_ID,
                    play_cb::SET_ENTITY_DATA
                ]
            ),
            (20, moved.clone()),
            (40, moved.clone()),
            (60, moved),
        ]
    );
}

#[test]
fn le_mouvement_du_tireur_s_ajoute_sauf_en_hauteur_au_sol() {
    let (registry, _world, _channels) = scene(1);
    registry.update_drift(1, [0.25, 0.5, -0.125]);
    for (on_ground, lift) in [(true, 0.0), (false, 0.5)] {
        registry.set_position(1, 0.5, -60.0, 0.5, on_ground);
        let id = registry.arrows.launch(&registry, east(1.0)).unwrap();
        look_at(&registry, id, |link| {
            assert_eq!(link.arrow.body.velocity, [1.25, lift, -0.125]);
            assert_eq!(link.arrow.look, [89.99999, 0.0], "angles d'avant l'élan");
        });
    }
}

#[test]
fn un_joueur_frappe_repond_puis_la_fleche_disparait_ou_rebondit() {
    for accepted in [true, false] {
        let (registry, world, mut channels) = scene(3);
        place(&registry, 2, VICTIM);
        place(&registry, 3, [6.5, -60.0, 8.5]);
        let id = registry.arrows.launch(&registry, east(3.0)).unwrap();
        run(&registry, &world, 2);
        let (_, blows) = received(&mut channels[1]);
        let [blow] = blows.try_into().ok().unwrap();
        let author = Attacker {
            entity_id: 1,
            is_player: true,
        };
        assert_eq!((blow.source.kind, blow.source.cause), (0, Some(author)));
        assert_eq!((blow.source.direct, blow.amount), (Some(id), 6.0));
        assert_eq!(blow.assault.author, Prey::Player(1));
        assert_eq!(blow.assault.ignition, 0);
        let [x, y, z] = blow.assault.origin;
        assert!(
            (x - 6.2).abs() < 1.0e-6 && y < EYE[1] && z == 0.5,
            "{x} {y} {z}"
        );
        for channel in &mut channels {
            received(channel);
        }
        run(&registry, &world, 45);
        assert!(look_at(&registry, id, |link| link
            .arrow
            .awaited()
            .is_some()));
        assert!(
            received(&mut channels[2]).0.is_empty(),
            "rien avant la réponse"
        );
        blow.assault.answer(Verdict {
            accepted,
            lost: 6.0,
        });
        run(&registry, &world, 1);
        let seen: Vec<Vec<i32>> = channels
            .iter_mut()
            .map(|channel| ids(&received(channel).0))
            .collect();
        if accepted {
            let gone = vec![survival_cb::SOUND, play_cb::REMOVE_ENTITIES];
            let archer = [vec![play_cb::GAME_EVENT], gone.clone()].concat();
            assert_eq!(seen, [archer, gone.clone(), gone]);
            assert_eq!(count(&registry), 0);
        } else {
            assert!(seen.iter().all(Vec::is_empty), "{seen:?}");
            look_at(&registry, id, |link| {
                let [x, _, _] = link.arrow.body.velocity;
                assert!((-0.3..-0.28).contains(&x), "{x}");
            });
            run(&registry, &world, 1);
            let told = ids(&received(&mut channels[2]).0);
            assert_eq!(told, [play_cb::SET_ENTITY_MOTION, MOVE_ENTITY_POS_ROT_ID]);
        }
    }
}

#[test]
fn un_joueur_parti_sans_repondre_ne_retient_pas_la_fleche() {
    let (registry, world, mut channels) = scene(2);
    place(&registry, 2, VICTIM);
    let id = registry.arrows.launch(&registry, east(3.0)).unwrap();
    run(&registry, &world, 2);
    drop(received(&mut channels[1]));
    run(&registry, &world, 1);
    look_at(&registry, id, |link| {
        assert!(link.arrow.awaited().is_none() && link.arrow.body.velocity[0] < 0.0);
    });
}

#[test]
fn la_perforation_traverse_deux_joueurs_un_par_reponse() {
    let (registry, world, mut channels) = scene(4);
    for (uuid, x) in [(2, 4.5), (3, 5.5), (4, 6.5)] {
        place(&registry, uuid, [x, -60.0, 0.5]);
    }
    let shot = Shot {
        weapon: bow("crossbow", &[("piercing", 1), ("flame", 1)]),
        ..east(3.0)
    };
    let id = registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 2);
    let mut struck = Vec::new();
    for _ in 0..6 {
        for (rank, channel) in channels.iter_mut().enumerate() {
            for blow in received(channel).1 {
                assert_eq!(blow.assault.threat().origin, None);
                assert_eq!(blow.assault.ignition, SCORCH_TICKS);
                blow.assault.answer(Verdict {
                    accepted: true,
                    lost: 1.0,
                });
                struck.push(rank + 1);
            }
        }
        run(&registry, &world, 1);
    }
    assert_eq!(struck, [2, 3], "le troisième n'est pas touché");
    assert!(!registry.arrows.lock().arrows.contains_key(&id));
}

#[test]
fn une_fleche_qui_revient_sur_son_tireur_ne_le_felicite_pas() {
    let (registry, world, mut channels) = scene(1);
    let id = registry.arrows.launch(&registry, east(3.0)).unwrap();
    place(&registry, 1, VICTIM);
    look_at(&registry, id, |link| link.arrow.freed = true);
    run(&registry, &world, 2);
    let (_, blows) = received(&mut channels[0]);
    blows[0].assault.answer(Verdict {
        accepted: true,
        lost: 6.0,
    });
    run(&registry, &world, 1);
    let told = ids(&received(&mut channels[0]).0);
    assert_eq!(told, [survival_cb::SOUND, play_cb::REMOVE_ENTITIES]);
}

#[test]
fn une_fleche_sans_elan_refusee_tombe_en_objet() {
    let (registry, world, mut channels) = scene(2);
    place(&registry, 2, VICTIM);
    let shot = Shot {
        pickup: Pickup::Anyone,
        ..Shot::new([6.198, -59.0, 0.5], EAST, 0.003, 0.0)
    };
    registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 1);
    drop(received(&mut channels[1]));
    run(&registry, &world, 1);
    assert_eq!(count(&registry), 0);
    assert_eq!(registry.items.stacks(), [plain_ammo()]);
}

#[test]
fn une_fleche_relue_retrouve_son_tireur_avant_de_l_avoir_quitte() {
    for freed in [false, true] {
        let (registry, world, _channels) = scene(1);
        let id = registry.arrows.launch(&registry, east(1.0)).unwrap();
        look_at(&registry, id, |link| {
            (link.arrow.shooter, link.arrow.freed) = (None, freed);
        });
        run(&registry, &world, 1);
        let found = (!freed).then_some(Prey::Player(1));
        assert_eq!(look_at(&registry, id, |link| link.arrow.shooter), found);
    }
}

#[test]
fn loin_de_tout_joueur_la_fleche_attend() {
    let (registry, world, _channels) = scene(1);
    place(&registry, 1, [900.5, -60.0, 0.5]);
    let id = registry.arrows.launch(&registry, east(1.0)).unwrap();
    run(&registry, &world, 3);
    assert_eq!(look_at(&registry, id, |link| link.arrow.age), 0);
}

#[test]
fn un_joueur_qui_charge_encore_n_est_pas_frappe() {
    let (registry, world, mut channels) = scene(2);
    place(&registry, 2, [7.5, -60.0, 0.5]);
    let (sender, mut late) = unbounded_channel();
    let at = VICTIM.into();
    registry.register(3, 3, at, "Joueur3".into(), 1, 0, sender);
    registry.arrows.launch(&registry, east(3.0)).unwrap();
    run(&registry, &world, 3);
    assert!(received(&mut late).1.is_empty());
    assert_eq!(received(&mut channels[1]).1.len(), 1);
}

#[test]
fn une_fleche_se_voit_a_soixante_quatre_blocs() {
    let (registry, world, mut channels) = scene(3);
    place(&registry, 2, [0.5, -60.0, 63.5]);
    place(&registry, 3, [0.5, -60.0, 65.5]);
    registry.arrows.launch(&registry, east(0.1)).unwrap();
    run(&registry, &world, 1);
    let seen = [1, 2].map(|rank| !received(&mut channels[rank]).0.is_empty());
    assert_eq!(seen, [true, false]);
}

#[test]
fn sans_combat_entre_joueurs_la_fleche_passe() {
    for (pvp, by, hit) in [(false, 1, false), (false, 9, true), (true, 1, true)] {
        let (registry, world, mut channels) = scene(2);
        let registry = registry.with_pvp(pvp);
        place(&registry, 2, VICTIM);
        let shot = Shot {
            shooter: Some(Prey::Player(by)),
            ..east(3.0)
        };
        registry.arrows.launch(&registry, shot).unwrap();
        run(&registry, &world, 2);
        assert_eq!(received(&mut channels[1]).1.len() == 1, hit, "{pvp} {by}");
    }
}

#[test]
fn une_fleche_sans_tireur_porte_son_propre_nom() {
    let (registry, world, mut channels) = scene(2);
    place(&registry, 2, VICTIM);
    let shot = Shot {
        shooter: None,
        ..east(3.0)
    };
    let id = registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 2);
    let (_, blows) = received(&mut channels[1]);
    let source = blows[0].source;
    assert_eq!((source.cause, source.culprit()), (None, Some(id)));
    let kind = EXPLOSION;
    assert_eq!(DamageSource { kind, ..source }.culprit(), None);
    let foe = registry.arrows.foe(id).unwrap();
    assert_eq!(foe.beast, Some(id));
    let mut title = foe.title;
    assert!(title.style.insertion.take().is_some() && title.style.hover.take().is_some());
    assert_eq!(title, Component::translate("entity.minecraft.arrow"));
    assert_eq!(registry.arrows.foe(id + 1), None);
}

#[test]
fn un_tir_de_creature_nomme_son_auteur() {
    let (registry, world, mut channels) = scene(1);
    let zombie = registry.spawn_creature("minecraft:zombie", VICTIM).unwrap();
    let height = VICTIM[1] + f64::from(1.74_f32) - f64::from(0.1_f32);
    let from = [VICTIM[0], height, VICTIM[2]];
    let target = registry.target(1).unwrap();
    let aimed = (target.feet, target.height);
    let shot = Shot::of_creature(zombie, from, aimed, Difficulty::Normal);
    let id = registry.arrows.launch(&registry, shot).unwrap();
    look_at(&registry, id, |link| {
        let arrow = &link.arrow;
        assert_eq!((arrow.pickup, arrow.critical), (Pickup::Never, false));
        assert_eq!(arrow.body.pos, from);
        assert!(arrow.damage != 2.0);
    });
    run(&registry, &world, 6);
    let (_, blows) = received(&mut channels[0]);
    let author = Attacker {
        entity_id: zombie,
        is_player: false,
    };
    assert_eq!(blows[0].source.cause, Some(author));
    assert_eq!(blows[0].assault.author, Prey::Creature(zombie));
}

#[test]
fn le_ramassage_attend_la_fin_de_la_secousse_et_suit_le_mode() {
    let area = Aabb {
        min: [0.0, -61.0, 0.0],
        max: [2.0, -58.0, 1.0],
    };
    for (pickup, [survivor, creative]) in [
        (Pickup::Never, [false, false]),
        (Pickup::Anyone, [true, true]),
        (Pickup::Creative, [false, true]),
    ] {
        let (registry, world, mut channels) = scene(2);
        let id = planted(&registry, &world, pickup);
        let seen = |creative| registry.arrows.within_reach(&area, 1, creative) == [id];
        for _ in 0..5 {
            run(&registry, &world, 1);
            assert!(!seen(false) && !seen(true), "trop tôt");
        }
        run(&registry, &world, 1);
        assert_eq!([seen(false), seen(true)], [survivor, creative]);
        let unseen = registry.arrows.within_reach(&area, 99, true);
        assert!(unseen.is_empty(), "jamais montrée");
        let away = area.offset([5.0, 0.0, 0.0]);
        assert!(registry.arrows.within_reach(&away, 1, true).is_empty());
        if pickup == Pickup::Anyone {
            assert!(registry.arrows.take(id, 1, |stack| stack).is_none());
            assert_eq!(count(&registry), 1, "sac plein");
        }
        for channel in &mut channels {
            received(channel);
        }
        let mut given = Vec::new();
        let taken = registry.arrows.take(id, 1, |stack| {
            given.push(stack);
            ItemStack::Empty
        });
        assert_eq!(taken.unwrap().amount, 1);
        assert_eq!(given.len(), usize::from(pickup == Pickup::Anyone));
        assert!(received(&mut channels[0]).0.is_empty());
        let told = ids(&received(&mut channels[1]).0);
        assert_eq!(told, [play_cb::TAKE_ITEM_ENTITY, play_cb::REMOVE_ENTITIES]);
        assert!(registry.arrows.take(id, 1, |_| ItemStack::Empty).is_none());
    }
}

#[test]
fn une_fleche_en_vol_ne_se_ramasse_pas() {
    let (registry, world, _channels) = scene(1);
    let shot = Shot {
        pickup: Pickup::Anyone,
        ..Shot::new([1.0, -59.0, 0.5], [0.0, 1.0, 0.0], 0.1, 0.0)
    };
    let id = registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 2);
    let area = look_at(&registry, id, |link| link.arrow.body.bounds());
    assert!(registry.arrows.within_reach(&area, 1, true).is_empty());
}

#[test]
fn une_fleche_plantee_vit_mille_deux_cents_ticks() {
    let (registry, world, mut channels) = scene(1);
    planted(&registry, &world, Pickup::Anyone);
    run(&registry, &world, 1198);
    assert_eq!(count(&registry), 1);
    received(&mut channels[0]);
    run(&registry, &world, 1);
    assert_eq!(count(&registry), 0);
    let told = ids(&received(&mut channels[0]).0);
    assert_eq!(told.last(), Some(&play_cb::REMOVE_ENTITIES));
}

#[test]
fn un_bloc_retire_laisse_retomber_la_fleche() {
    let (registry, world, _channels) = scene(1);
    let id = planted(&registry, &world, Pickup::Anyone);
    world.set_state(1, -61, 0, 0);
    run(&registry, &world, 30);
    look_at(&registry, id, |link| {
        assert!(link.arrow.planted);
        assert!((link.arrow.body.pos[1] - (FLOOR - 1.0)).abs() < 0.01);
    });
    world.set_state(8, -60, 8, 1);
    let shot = Shot::new([8.5, -59.5, 8.5], [0.0, 1.0, 0.0], 0.0, 0.0);
    let id = registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 3);
    assert!(look_at(&registry, id, |link| link.arrow.planted));
    world.set_state(8, -60, 8, 0);
    run(&registry, &world, 2);
    assert!(!look_at(&registry, id, |link| link.arrow.planted));
}

#[test]
fn hors_des_chunks_simules_la_fleche_attend() {
    let (registry, world, _channels) = scene(1);
    let shot = Shot::new([40.5, -50.0, 0.5], EAST, 3.0, 0.0);
    let id = registry.arrows.launch(&registry, shot).unwrap();
    run(&registry, &world, 40);
    look_at(&registry, id, |link| {
        assert!(link.arrow.body.pos[0] < 48.0);
        assert!(!link.arrow.planted && link.arrow.age < 5);
    });
}

fn shot(course: [f64; 3], piercing: bool, punch: f64) -> Assault {
    Assault {
        author: Prey::Player(1),
        origin: [0.5, 1.0, 5.0],
        yaw: 0.0,
        manner: Manner::Shot(Strike {
            prey: Prey::Player(2),
            at: [0.5, 1.0, 5.0],
            amount: 6.0,
            course,
            burning: false,
            piercing,
            punch,
        }),
        breach: 0.0,
        disables_shield: 0.0,
        ignition: 0,
        reply: None,
        answered: Default::default(),
    }
}

fn withstood(assault: &Assault, shielded: bool, held: f64) -> (Reception, [f64; 3]) {
    endured(primed(20.0, 0.0, 0, 0.0), assault, shielded, held)
}

fn endured(
    mut vitals: Vitals,
    assault: &Assault,
    shielded: bool,
    held: f64,
) -> (Reception, [f64; 3]) {
    let mut velocity = [0.0; 3];
    let mut attributes = Attributes::new();
    raise(&mut attributes, Attribute::KnockbackResistance, held);
    let mut item = bow("shield", &[]);
    let clang = (shielded && assault.threat().origin.is_some()).then_some(Draw::Float(0.5));
    let mut dice = Script::of(clang);
    let mut own = Script::of([]);
    let mut gear = Gear {
        pieces: &mut [const { None }; 4],
        attributes: &mut attributes,
        effects: Effects::default(),
        shield: shielded.then_some(Shield {
            item: &mut item,
            place: WornSlot::OffHand,
            ticks: 100,
        }),
        threat: assault.threat(),
        feet: [0.5, 0.0, 0.5],
        facing: 0.0,
        wears_out: false,
        dice: &mut dice,
        blocked_with: None,
        report: Report::default(),
    };
    let mut body = Body {
        velocity: &mut velocity,
        on_ground: true,
        keeps_push: false,
        dice: &mut own,
    };
    let rules = Rules {
        mode: GameMode::Survival,
        difficulty: Difficulty::Normal,
        set: RuleSet::default(),
    };
    let source = DamageSource::environment(ARROW_DAMAGE);
    let reception = receive(
        &mut vitals,
        &mut gear,
        &mut body,
        &source,
        6.0,
        assault,
        rules,
    );
    (reception, velocity)
}

#[test]
fn le_recul_suit_la_vitesse_et_le_bouclier_cede_a_la_perforation() {
    let course = [0.0, -1.0, -2.0];
    let (hit, velocity) = withstood(&shot(course, false, 0.0), false, 0.0);
    assert!(hit.verdict.accepted && hit.bumped && hit.tilt.is_some());
    assert_eq!(velocity, [0.0, 0.4, -0.4000000059604645]);
    let (_, sideways) = withstood(&shot([1.5, 0.0, 0.0], false, 0.0), false, 0.0);
    assert_eq!(sideways, [0.4000000059604645, 0.4, 0.0]);
    let (hit, velocity) = withstood(&shot(course, false, 0.6), false, 0.0);
    assert!(hit.pushed);
    assert_eq!(velocity, [0.0, 0.5, -1.0000000059604645]);
    let struck = primed(20.0, 0.0, 20, 1.0);
    let (hit, velocity) = endured(struck, &shot(course, false, 0.6), false, 0.0);
    assert!(hit.pushed && !hit.bumped, "coup partiel : la Frappe seule");
    assert_eq!(velocity, [0.0, 0.1, -0.6]);
    let (_, velocity) = withstood(&shot(course, false, 0.6), false, 1.0);
    assert_eq!(velocity, [0.0; 3]);
    let (hit, velocity) = withstood(&shot(course, false, 0.6), true, 0.0);
    assert!(!hit.verdict.accepted);
    assert_eq!(velocity, [0.0; 3]);
    let (hit, _) = withstood(&shot(course, true, 0.0), true, 0.0);
    assert!(hit.verdict.accepted && hit.verdict.lost == 6.0);
}

fn folder() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("verdigris-arrows-{}-{next}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

struct Depot {
    store: Arc<ChunkStore>,
    world: World,
    creatures: Creatures,
    registry: PlayerRegistry,
}

impl Depot {
    fn open(dir: &Path) -> Self {
        let store = Arc::new(ChunkStore::new(dir));
        let loader = DiskLoader::new(Arc::clone(&store));
        let generator = FlatGenerator::new().unwrap();
        let depot = Depot {
            store,
            world: World::with_loader(Box::new(generator), Box::new(loader)),
            creatures: Creatures::new(),
            registry: PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 0),
        };
        for x in 0..2 {
            depot.world.chunk(x, 0);
        }
        let sections = &mut Default::default();
        depot
            .registry
            .creatures
            .tick(&depot.registry, &depot.world, sections);
        depot
    }

    fn save(&self, whole: bool) -> (usize, usize) {
        let arrows = &self.registry.arrows;
        let claim = arrows.claim(&self.world, whole);
        let mut muster = self.creatures.muster(&self.world, whole);
        arrows.lodge(claim, &mut muster);
        let homes = Some((&self.creatures, arrows));
        write_out(&self.world, &self.store, homes, muster)
    }

    fn kept(&self) -> Vec<(u128, [f64; 3])> {
        let store = self.registry.arrows.lock();
        let links = store.arrows.values();
        links
            .map(|link| (link.presence.uuid(), link.arrow.body.pos))
            .collect()
    }
}

#[test]
fn une_fleche_revient_du_disque_avec_tout_son_etat() {
    let dir = folder();
    let depot = Depot::open(&dir);
    let shot = Shot {
        weapon: bow("crossbow", &[("piercing", 3), ("flame", 1)]),
        critical: true,
        pickup: Pickup::Creative,
        ..Shot::new([15.5, -59.0, 0.5], [1.0, 2.0, 0.5], 1.5, 1.0)
    };
    let id = depot.registry.arrows.launch(&depot.registry, shot).unwrap();
    let stairs = default_state_of_name("minecraft:oak_stairs").unwrap();
    let block = block_of_state(stairs);
    let stairs = state_with(block, &[("facing", "east"), ("half", "top")]).unwrap();
    look_at(&depot.registry, id, |link| {
        let arrow = &mut link.arrow;
        (arrow.life, arrow.shake, arrow.age) = (700, 5, 3);
        (arrow.planted, arrow.freed, arrow.wall) = (true, true, Some(stairs));
        arrow.damage = 2.75;
        link.owner = Some(77);
    });
    let before = depot.kept();
    assert_eq!(depot.save(false), (1, 0));
    let back = Depot::open(&dir);
    assert_eq!(back.kept(), before);
    let [old, new] = [&depot, &back].map(|depot| {
        let store = depot.registry.arrows.lock();
        let link = store.arrows.values().next().unwrap();
        let Arrow {
            body,
            look,
            shooter,
            freed,
            ammo,
            arms,
            pickup,
            damage,
            critical,
            pierce,
            burning,
            planted,
            wall,
            shake,
            life,
            ..
        } = link.arrow.clone();
        let kept = (body.pos, body.velocity, look, shooter, freed, ammo);
        let fight = (arms, pickup, damage, critical, pierce, burning);
        let still = (planted, wall, shake, life, link.owner, link.weapon.clone());
        (kept, fight, still)
    });
    assert_eq!(old, new);
    assert_eq!(new.1.4, 3);
    assert_eq!(back.save(true), (0, 0), "rien de neuf à écrire");
    look_at(&back.registry, back_id(&back), |link| link.arrow.life += 1);
    assert_eq!(back.save(false), (0, 0), "une flèche plantée n'écrit rien");
    assert_eq!(back.save(true), (1, 0), "sauf à l'arrêt");
}

fn back_id(depot: &Depot) -> i32 {
    let store = depot.registry.arrows.lock();
    *store.arrows.keys().next().unwrap()
}

#[test]
fn une_fleche_qui_change_de_chunk_ou_part_ne_laisse_rien_derriere() {
    let dir = folder();
    let depot = Depot::open(&dir);
    let shot = Shot::new([15.5, -59.0, 0.5], EAST, 1.0, 0.0);
    let id = depot.registry.arrows.launch(&depot.registry, shot).unwrap();
    assert_eq!(depot.save(false), (1, 0));
    look_at(&depot.registry, id, |link| link.arrow.body.pos[0] = 17.5);
    assert_eq!(depot.save(false), (2, 0), "les deux chunks ensemble");
    let found = Depot::open(&dir).kept();
    assert_eq!((found.len(), found[0].1[0]), (1, 17.5));
    let taken = depot.registry.arrows.take(id, 1, |_| ItemStack::Empty);
    assert!(taken.is_some());
    assert_eq!(depot.save(false), (1, 0));
    assert_eq!(depot.save(true), (0, 0));
    assert!(Depot::open(&dir).kept().is_empty());
    let shot = Shot::new([15.5, -59.0, 0.5], EAST, 1.0, 0.0);
    let id = depot.registry.arrows.launch(&depot.registry, shot).unwrap();
    assert_eq!(depot.save(false), (1, 0));
    look_at(&depot.registry, id, |link| link.arrow.gone = true);
    run(&depot.registry, &depot.world, 1);
    assert_eq!(depot.save(false), (1, 0));
    assert!(Depot::open(&dir).kept().is_empty());
}

#[test]
fn deux_chunks_lies_par_une_fleche_partent_dans_le_meme_lot() {
    let depot = Depot::open(&folder());
    let shot = Shot::new([15.5, -59.0, 0.5], EAST, 1.0, 0.0);
    let arrows = &depot.registry.arrows;
    let id = arrows.launch(&depot.registry, shot).unwrap();
    depot.save(false);
    look_at(&depot.registry, id, |link| link.arrow.body.pos[0] = 17.5);
    let claim = arrows.claim(&depot.world, false);
    let mut muster = depot.creatures.muster(&depot.world, false);
    arrows.lodge(claim, &mut muster);
    assert_eq!(muster.linked, HashSet::from([(0, 0), (1, 0)]));
}

#[test]
fn une_fleche_en_double_est_ecartee_et_son_chunk_nettoye() {
    let depot = Depot::open(&folder());
    let shot = Shot::new([15.5, -59.0, 0.5], EAST, 1.0, 0.0);
    let arrows = &depot.registry.arrows;
    let id = arrows.launch(&depot.registry, shot).unwrap();
    assert_eq!(depot.save(false), (1, 0));
    let bytes = look_at(&depot.registry, id, |link| write(link)).unwrap();
    let double = read(&bytes, Random::seeded(1)).unwrap();
    arrows.adopt(vec![((1, 0), double)]);
    assert_eq!(count(&depot.registry), 1);
    assert_eq!(depot.save(false), (1, 0));
    assert_eq!(depot.save(false), (0, 0));
}

#[test]
fn une_fleche_ecrite_a_les_champs_du_jeu() {
    let (registry, world, _channels) = scene(1);
    world.set_state(1, -61, 0, 1);
    let id = planted(&registry, &world, Pickup::Anyone);
    let root = look_at(&registry, id, |link| {
        link.weapon = bow("bow", &[]);
        link.owner = Some(1);
        decode_nbt(&write(link).unwrap()).unwrap()
    });
    let mut found: Vec<String> = root.iter().map(|(key, _)| key.to_text().unwrap()).collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            "Fire",
            "HasBeenShot",
            "LeftOwner",
            "Motion",
            "Owner",
            "PierceLevel",
            "Pos",
            "Rotation",
            "SoundEvent",
            "UUID",
            "crit",
            "damage",
            "id",
            "inBlockState",
            "inGround",
            "item",
            "life",
            "pickup",
            "shake",
            "weapon",
        ]
    );
    let id = registry.arrows.launch(&registry, east(1.0)).unwrap();
    for flown in [false, true] {
        let bytes = look_at(&registry, id, |link| write(link)).unwrap();
        let fresh = decode_nbt(&bytes).unwrap();
        assert_eq!(fresh.get("HasBeenShot").is_some(), flown);
        run(&registry, &world, 1);
    }
    let block = root.get("inBlockState").and_then(Tag::as_compound);
    let name = block.and_then(|block| block.get("id")?.as_text());
    assert_eq!(name.as_deref(), Some("minecraft:stone"));
    let item = root.get("item").and_then(Tag::as_compound).unwrap();
    assert_eq!(
        item.get("id").and_then(Tag::as_text).as_deref(),
        Some(ARROW)
    );
}

#[test]
fn un_trait_d_arbalete_garde_son_bruit_jusqu_au_mur() {
    let (registry, world, _channels) = scene(1);
    let bolt = Shot {
        bolt: true,
        ..Shot::new([1.5, -59.6, 0.5], [0.0, -1.0, 0.0], 0.6, 0.0)
    };
    let id = registry.arrows.launch(&registry, bolt).unwrap();
    let heard = |link: &mut Link| {
        let bytes = write(link).unwrap();
        let back = read(&bytes, Random::seeded(1)).unwrap();
        assert_eq!(back.arrow.bolt, link.arrow.bolt);
        let root = decode_nbt(&bytes).unwrap();
        root.get("SoundEvent").and_then(Tag::as_text).unwrap()
    };
    assert_eq!(look_at(&registry, id, heard), "minecraft:item.crossbow.hit");
    run(&registry, &world, 2);
    assert!(look_at(&registry, id, |link| link.arrow.planted));
    assert_eq!(look_at(&registry, id, heard), "minecraft:entity.arrow.hit");
}

#[test]
fn une_fleche_abimee_se_lit_sans_danger() {
    let bytes = |change: &dyn Fn(&mut Compound)| {
        let mut root = Compound::new();
        root.set("id", Tag::text(ARROW));
        let pos = TagList::doubles(&[0.5, 64.0, 0.5]);
        root.set("Pos", Tag::List(pos));
        change(&mut root);
        encode_nbt(&root).unwrap()
    };
    let read = |change: &dyn Fn(&mut Compound)| read(&bytes(change), Random::seeded(1));
    let plain = read(&|_| {}).unwrap().arrow;
    assert_eq!((plain.damage, plain.pickup), (2.0, Pickup::Never));
    assert_eq!((plain.wall, plain.ammo), (None, plain_ammo()));
    assert!(matches!(plain_ammo(), ItemStack::Item { item, .. }
        if item_name_of_id(item) == Some(ARROW)));
    assert!(read(&|root| root.set("id", Tag::text("minecraft:cow"))).is_none());
    assert!(read(&|root| drop(root.remove("Pos"))).is_none());
    let list = |values: &[f64]| Tag::List(TagList::doubles(values));
    assert!(read(&|root| root.set("Pos", list(&[3.1e7, 64.0, 0.5]))).is_none());
    let swift = read(&|root| root.set("Motion", list(&[11.0, 9.0, -11.0])));
    assert_eq!(swift.unwrap().arrow.body.velocity, [0.0, 9.0, 0.0]);
    let wild = read(&|root| {
        root.set("pickup", Tag::Byte(9));
        root.set("PierceLevel", Tag::Byte(-3));
        root.set("life", Tag::Short(-1));
        root.set("shake", Tag::Byte(100));
        root.set("damage", Tag::Double(f64::NAN));
        root.set("item", Tag::text("rien"));
        root.set("inBlockState", Tag::Int(4));
        root.set("Tags", Tag::text("gardé"));
    });
    let wild = wild.unwrap();
    assert_eq!(wild.arrow.pickup, Pickup::Creative);
    assert_eq!((wild.arrow.pierce, wild.arrow.life), (0, 0));
    assert_eq!((wild.arrow.shake, wild.arrow.damage), (QUIVER, 2.0));
    assert_eq!((wild.arrow.wall, wild.arrow.ammo), (None, plain_ammo()));
    assert!(wild.rest.get("Tags").is_some());
}

#[test]
#[ignore = "mesure de cout, a lancer en release avec --ignored --nocapture"]
fn cout_de_deux_cents_fleches_en_vol_et_mille_plantees() {
    let (registry, world, mut channels) = scene(2);
    for index in 0..1000 {
        let [x, z] = [index % 40, index / 40].map(|rank| f64::from(rank) * 1.5 - 28.0);
        let shot = Shot::new([x, -59.5, z], [0.0, -1.0, 0.0], 1.0, 0.0);
        registry.arrows.launch(&registry, shot).unwrap();
    }
    run(&registry, &world, 10);
    let time = |ticks: usize| {
        let start = std::time::Instant::now();
        run(&registry, &world, ticks);
        start.elapsed().as_secs_f64() * 1.0e6 / ticks as f64
    };
    let still = time(200);
    println!("1 000 plantées : {still:.0} us par tick");
    for index in 0..200 {
        let [x, z] = [index % 20, index / 20].map(|rank| f64::from(rank) * 2.0 - 20.0);
        let shot = Shot::new([x, 100.0, z], [0.1, 1.0, 0.1], 1.5, 1.0);
        registry.arrows.launch(&registry, shot).unwrap();
    }
    let flying = time(40);
    println!("avec 200 en vol : {flying:.0} us par tick");
    channels
        .iter_mut()
        .for_each(|channel| drop(received(channel)));
    assert_eq!(count(&registry), 1200);
}
