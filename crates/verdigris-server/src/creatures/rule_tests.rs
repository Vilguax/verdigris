use serde_json::json;
use verdigris_protocol::damage::{CRAMMING, GENERIC};

use super::creature::{Creature, Note};
use super::gear::{MAIN_HAND, Piece};
use super::health::Hit;
use super::quarry::Quarry;
use super::random::Random;
use super::replay::{Life, item, recorded};
use super::spider_tests::at_noon;
use super::stage::{Stage, state_of};
use super::strangers::anyone;
use super::terrain::Terrain;
use crate::player::ItemSlot;
use crate::rules::{Rule, RuleSet};

const HERE: [f64; 3] = [0.5, 64.0, 0.5];
const FLOOR: i32 = 63;

fn ruled(rule: Rule, value: i32) -> RuleSet {
    RuleSet::default().with(rule, value)
}

fn bare(kind: &str, floor: &str, rules: RuleSet) -> Life<Stage> {
    let mut life = Life::bare(kind, HERE);
    life.terrain = Stage::new(floor, &json!({}));
    life.moment.rules = rules;
    life
}

fn ground(life: &Life<Stage>, name: &str) -> usize {
    let wanted = state_of(name);
    let cells = (-14..=14).flat_map(|x| (-14..=14).map(move |z| [x, FLOOR, z]));
    cells.filter(|at| life.terrain.state(*at) == wanted).count()
}

fn drops(notes: &[Note]) -> usize {
    let dropped = |note: &&Note| matches!(note, Note::Drop { .. });
    notes.iter().filter(dropped).count()
}

fn orbs(notes: &[Note]) -> usize {
    let orb = |note: &&Note| matches!(note, Note::Orb { .. });
    notes.iter().filter(orb).count()
}

#[test]
fn la_foule_etouffe_des_que_le_nombre_regle_est_atteint() {
    for (most, neighbors, stifles) in [
        (24, 24, true),
        (24, 23, false),
        (3, 3, true),
        (3, 2, false),
        (0, 40, false),
    ] {
        let mut life = bare("zombie", "stone", ruled(Rule::MaxEntityCramming, most));
        for _ in 0..neighbors {
            let cow = Creature::new(anyone("cow"), HERE, 0.0, Random::seeded(0));
            life.herd.add(cow);
        }
        let stifled = (0..40).any(|_| {
            life.creature.pos = HERE;
            life.pass();
            let mut told = std::mem::take(&mut life.notes).into_iter();
            told.any(|note| matches!(note, Note::Hurt(source) if source.kind == CRAMMING))
        });
        assert_eq!(stifled, stifles, "{most} {neighbors}");
    }
}

#[test]
fn un_zombie_ne_ramasse_que_si_les_creatures_ont_prise_sur_le_monde() {
    for allowed in [true, false] {
        let mut life = bare("zombie", "stone", ruled(Rule::MobGriefing, allowed.into()));
        life.creature.marks.loots = true;
        life.creature.wear(MAIN_HAND, None);
        let sword = ItemSlot::new(item("iron_sword"), 1);
        life.litter.lay([0.9, 64.0, 0.9], sword.into());
        life.glean();
        let held = life.creature.gear.at(MAIN_HAND).is_some();
        assert_eq!(held, allowed);
        assert_eq!(life.litter.stacks().is_empty(), allowed);
    }
}

#[test]
fn un_mouton_se_nourrit_toujours_mais_n_abime_l_herbe_qu_avec_la_regle() {
    for allowed in [true, false] {
        let rules = ruled(Rule::MobGriefing, allowed.into());
        let mut life = bare("sheep", "grass_block", rules);
        life.creature.marks.coat.shorn = true;
        for _ in 0..20_000 {
            life.pass();
            if !life.creature.marks.coat.shorn {
                break;
            }
        }
        assert!(!life.creature.marks.coat.shorn);
        assert_eq!(ground(&life, "dirt"), usize::from(allowed));
    }
}

#[test]
fn une_porte_tient_sans_la_regle_et_tombe_en_objet_selon_les_butins() {
    for (rules, broken, fallen) in [
        (RuleSet::default(), true, 1),
        (ruled(Rule::BlockDrops, 0), true, 0),
        (ruled(Rule::MobGriefing, 0), false, 0),
    ] {
        let mut record = recorded("porte");
        record["difficulty"] = json!("hard");
        let mut life = Life::staged(&record);
        life.moment.rules = rules;
        for now in 1..=500 {
            life.advance(&record, now);
        }
        let cracked = |note: &Note| matches!(note, Note::Crack { .. });
        assert_eq!(life.notes.iter().any(cracked), broken);
        assert_eq!(drops(&life.notes), fallen);
    }
}

#[test]
fn les_oeufs_de_tortue_ne_sont_vises_et_ecrases_qu_avec_la_regle() {
    for allowed in [true, false] {
        let record = recorded("oeuf");
        let mut life = Life::staged(&record);
        life.moment.rules = ruled(Rule::MobGriefing, allowed.into());
        for now in 1..=600 {
            life.advance(&record, now);
        }
        let cracked = |note: &Note| matches!(note, Note::EggCrack { .. });
        assert_eq!(life.notes.iter().any(cracked), allowed);
    }
}

#[test]
fn une_chute_ne_pietine_la_terre_labouree_qu_avec_la_regle() {
    for allowed in [true, false] {
        let rules = ruled(Rule::MobGriefing, allowed.into());
        let mut life = bare("zombie", "farmland", rules);
        life.creature.pos = [0.5, 67.0, 0.5];
        for _ in 0..30 {
            life.pass();
        }
        assert!(life.creature.on_ground);
        assert_eq!(ground(&life, "dirt"), usize::from(allowed));
    }
}

#[test]
fn une_bete_en_feu_ne_fait_fondre_la_poudreuse_qu_avec_la_regle() {
    let at = [0, 64, 0];
    for allowed in [true, false] {
        let rules = ruled(Rule::MobGriefing, allowed.into());
        let mut life = bare("cow", "stone", rules);
        life.terrain = Stage::new("stone", &json!({"powder_snow": "0 64 0"}));
        life.creature.burning = 100;
        life.pass();
        assert_eq!(life.terrain.state(at) == 0, allowed);
        assert!(life.creature.burning <= 0);
    }
}

#[test]
fn une_mort_ne_laisse_butin_equipement_et_points_qu_avec_la_regle() {
    for allowed in [true, false] {
        let mut life = bare("cow", "stone", ruled(Rule::MobDrops, allowed.into()));
        let sword = Piece {
            chance: 2.0,
            ..Piece::usual(ItemSlot::new(item("iron_sword"), 1))
        };
        life.creature.wear(MAIN_HAND, Some(sword));
        let slain = Hit {
            by: Some(Quarry::Player(0)),
            ..Hit::of(GENERIC, 1000.0)
        };
        assert!(life.on_scene(|cow, scene| scene.hurt(cow, &slain)));
        assert!(!life.creature.is_alive());
        let left = (drops(&life.notes) >= 2, orbs(&life.notes) > 0);
        assert_eq!(left, (allowed, allowed));
        assert_eq!(drops(&life.notes) == 0, !allowed);
        assert!(life.notes.contains(&Note::Status(3)));
    }
}

#[test]
fn une_naissance_ne_donne_des_points_qu_avec_la_regle_du_butin() {
    for allowed in [true, false] {
        let mut life = bare("cow", "stone", ruled(Rule::MobDrops, allowed.into()));
        life.creature.love = 600;
        let mut partner = Creature::new(anyone("cow"), [2.5, 64.0, 0.5], 0.0, Random::seeded(1));
        partner.love = 600;
        life.herd.add(partner);
        for _ in 0..200 {
            life.pass();
        }
        assert_eq!(life.herd.len(), 2);
        assert_eq!(orbs(&life.notes), usize::from(allowed));
    }
}

#[test]
fn un_joueur_agresseur_est_oublie_quand_la_colere_vise_tout_le_monde() {
    for shared in [false, true] {
        let record = at_noon();
        let mut life = Life::<Stage>::staged(&record);
        life.moment.rules = ruled(Rule::UniversalAnger, shared.into());
        for now in 1..=170 {
            life.advance(&record, now);
        }
        assert_eq!(life.creature.hunt.foe, Some(Quarry::Player(0)));
        let hunted = life.creature.hunt.quarry == Some(Quarry::Player(0));
        assert_eq!(hunted, !shared);
    }
}
