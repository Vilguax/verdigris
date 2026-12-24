use std::sync::atomic::AtomicBool;

use serde_json::Value;

use verdigris_protocol::combat_tables::{WornSlot, combat_traits, is_sword};
use verdigris_protocol::damage::damage_type_id;
use verdigris_protocol::{
    ENTITY_TYPE_REGISTRY, GameMode, ItemComponents, item_id_of_name, static_registry_id,
};

use crate::assault::{Assault, Body, Manner, Reception, receive};
use crate::attributes::tests::raise;
use crate::attributes::{Attribute, Attributes};
use crate::dice::tests::{Draw, Script};
use crate::difficulty::Difficulty;
use crate::enchants::Enchants;
use crate::enchants::tests::enchanted;
use crate::guard::{Effects, Gear, Report, Shield};
use crate::motion::Motion;
use crate::player::ItemSlot;
use crate::rules::RuleSet;
use crate::smash::{REBOUND, Wave};
use crate::strike::{Attack, Stroke, charge, delay};
use crate::target::Prey;
use crate::vitals::tests::{primed, readings};
use crate::vitals::{Attacker, DamageSource, Rules, Vitals};
use crate::wear::wear;

const CASES: &str = include_str!("../../../tests-data/coups.json");
const PLACES: [WornSlot; 4] = WornSlot::ARMOR;

fn number(value: &Value) -> f64 {
    match value {
        Value::String(text) => text.parse().unwrap(),
        other => other.as_f64().unwrap(),
    }
}

fn single(value: &Value) -> f32 {
    match value {
        Value::String(text) => text.parse().unwrap(),
        other => other.as_f64().unwrap() as f32,
    }
}

fn whole(value: &Value) -> i32 {
    value.as_i64().unwrap() as i32
}

fn flag(value: &Value) -> bool {
    value.as_bool().unwrap()
}

fn vector(value: &Value) -> [f64; 3] {
    [0, 1, 2].map(|axis| number(&value[axis]))
}

fn item(name: &Value, damage: &Value, levels: &Value) -> Option<ItemSlot> {
    let name = name.as_str().unwrap();
    if name.is_empty() {
        return None;
    }
    let levels: Vec<(&str, i32)> = levels
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, level)| (name.as_str(), whole(level)))
        .collect();
    let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
    let mut item = enchanted(id, &levels);
    if !damage.is_null() {
        item.components = item.components.with_damage(whole(damage));
    }
    Some(item)
}

fn draws(value: &Value) -> Script {
    let lines = value.as_array().into_iter().flatten();
    Script::of(lines.map(|line| {
        let line = line.as_str().unwrap();
        match line.split_once("()=").unwrap() {
            ("float", drawn) => Draw::Float(drawn.parse().unwrap()),
            (_, drawn) => Draw::Double(drawn.parse().unwrap()),
        }
    }))
}

fn damage_of(item: &Option<ItemSlot>) -> Option<i32> {
    Some(item.as_ref()?.components.damage())
}

fn expected(value: &Value) -> Option<i32> {
    (!value.is_null()).then(|| whole(value))
}

struct Victim {
    vitals: Vitals,
    pieces: [Option<ItemSlot>; 4],
    attributes: Attributes,
    velocity: [f64; 3],
    shield: Option<(ItemSlot, i32)>,
    is_player: bool,
    disabled: Option<i32>,
}

struct Shot<'a> {
    source: &'a DamageSource,
    amount: f32,
    assault: &'a Assault,
    difficulty: Difficulty,
}

impl Victim {
    fn of(case: &Value) -> Self {
        let is_player = case["victime"] == "player";
        let mut attributes = Attributes::new();
        if !is_player {
            raise(&mut attributes, Attribute::Armor, 2.0);
        }
        let mut pieces = [const { None }; 4];
        for (index, worn) in PLACES.into_iter().enumerate() {
            let piece = item(
                &case["armure"][index],
                &case["armure_usure0"][index],
                &case["armure_ench"][index],
            );
            attributes.equip(worn, piece.as_ref());
            pieces[3 - index] = piece;
        }
        Victim {
            vitals: primed(
                single(&case["sante0"]),
                single(&case["absorption0"]),
                whole(&case["invul0"]),
                single(&case["dernier0"]),
            ),
            pieces,
            attributes,
            velocity: vector(&case["vitesse_v"]),
            shield: item(
                &Value::from("shield"),
                &case["bouclier_usure0"],
                &Value::from(serde_json::Map::new()),
            )
            .zip(Some(whole(&case["bouclier_ticks"])))
            .filter(|&(_, ticks)| ticks >= 0),
            is_player,
            disabled: None,
        }
    }

    fn animal(health: f32) -> Self {
        Victim {
            vitals: primed(health, 0.0, 0, 0.0),
            pieces: [const { None }; 4],
            attributes: Attributes::new(),
            velocity: [0.0; 3],
            shield: None,
            is_player: false,
            disabled: None,
        }
    }

    fn take(
        &mut self,
        shot: &Shot<'_>,
        body: (&Value, f32, bool),
        effects: Effects,
        level: &mut Script,
        own: &mut Script,
    ) -> Reception {
        let ticks = self.shield.as_ref().map(|&(_, ticks)| ticks);
        let mut offhand = self.shield.take().map(|(item, _)| item);
        let mut gear = Gear {
            pieces: &mut self.pieces,
            attributes: &mut self.attributes,
            effects,
            shield: ticks.map(|ticks| Shield {
                item: &mut offhand,
                place: WornSlot::OffHand,
                ticks,
            }),
            threat: shot.assault.threat(),
            feet: vector(body.0),
            facing: body.1,
            blocked_with: None,
            wears_out: self.is_player,
            dice: level,
            report: Report::default(),
        };
        let mut body = Body {
            velocity: &mut self.velocity,
            on_ground: body.2,
            keeps_push: !self.is_player,
            dice: own,
        };
        let reception = receive(
            &mut self.vitals,
            &mut gear,
            &mut body,
            shot.source,
            shot.amount,
            shot.assault,
            rules(shot.difficulty),
        );
        self.disabled = gear.report.disabled.map(|(ticks, _)| ticks);
        self.shield = offhand.zip(ticks);
        reception
    }
}

fn rules(difficulty: Difficulty) -> Rules {
    Rules {
        mode: GameMode::Survival,
        difficulty,
        set: RuleSet::default(),
    }
}

fn stroke_of(case: &Value, weapon: Option<&ItemSlot>, enchants: &Enchants) -> Option<Stroke> {
    let name = case["victime"].as_str().unwrap();
    let traits = weapon
        .map(|item| combat_traits(item.item, &item.components))
        .unwrap_or_default();
    Attack {
        damage: number(&case["attr_degats"]) as f32,
        charge: charge(whole(&case["compteur"]), 0.5, number(&case["attr_vitesse"])),
        kind: traits.damage_type,
        enchants,
        target: static_registry_id(ENTITY_TYPE_REGISTRY, &format!("minecraft:{name}")).unwrap(),
        sprinting: flag(&case["sprint"]),
        on_ground: flag(&case["sol"]),
        hindered: flag(&case["cecite"]),
        fall: number(&case["chute"]),
        movement: vector(&case["mouvement"]),
        movement_speed: f64::from(single(&case["speed"])),
        sweeps: weapon.is_some_and(|item| is_sword(item.item)),
        smashes: case["arme"] == "mace",
    }
    .stroke()
}

fn check_attributes(case: &Value, weapon: Option<&ItemSlot>, victim: &Victim) {
    let mut striker = Attributes::new();
    striker.equip(WornSlot::MainHand, weapon);
    let bonus = |name: &str, step: i32| f64::from(step * (whole(&case[name]) + 1));
    let power = bonus("force", 3) - bonus("faiblesse", 4);
    raise(&mut striker, Attribute::AttackDamage, power);
    for (attributes, attribute, name) in [
        (&striker, Attribute::AttackDamage, "attr_degats"),
        (&striker, Attribute::AttackSpeed, "attr_vitesse"),
        (&striker, Attribute::SweepingRatio, "attr_balayage"),
        (&victim.attributes, Attribute::Armor, "attr_armure"),
        (
            &victim.attributes,
            Attribute::ArmorToughness,
            "attr_robustesse",
        ),
        (
            &victim.attributes,
            Attribute::KnockbackResistance,
            "attr_recul",
        ),
    ] {
        assert_eq!(
            attributes.value(attribute),
            number(&case[name]),
            "{} {name}",
            case["cas"]
        );
    }
}

fn play(case: &Value) {
    let label = &case["cas"];
    let result = &case["res"];
    let died = flag(&result["mort"]);
    let difficulty = Difficulty::parse(case["difficulte"].as_str().unwrap()).unwrap();
    let mut weapon = item(&case["arme"], &case["usure0"], &case["ench"]);
    let mut victim = Victim::of(case);
    check_attributes(case, weapon.as_ref(), &victim);
    let mut level = draws(&result["R"]);
    let mut own = draws(&result["Rv"]);
    let enchants = Enchants::of(weapon.as_ref());
    let stroke = stroke_of(case, weapon.as_ref(), &enchants);
    let used = weapon
        .as_ref()
        .and_then(|item| combat_traits(item.item, &item.components).weapon);
    let mut motion = Motion::default();
    motion.velocity = vector(&case["vitesse_a"]);
    let mut sprinting = flag(&case["sprint"]);
    let mut tired = 0.0;
    let mut fall = number(&case["chute"]);
    let mut animals: Vec<Victim> = case["temoins0"]
        .as_array()
        .unwrap()
        .iter()
        .map(|animal| Victim::animal(single(&animal["sante"])))
        .collect();
    if let Some(stroke) = stroke {
        let shove = stroke.shove(enchants.knockback());
        let source = DamageSource {
            kind: stroke.kind,
            cause: Some(Attacker {
                entity_id: 1,
                is_player: true,
            }),
            direct: Some(1),
            position: None,
        };
        let assault = |manner: Manner| Assault {
            author: Prey::Player(1),
            origin: vector(&case["pos_a"]),
            yaw: single(&case["yaw"]),
            manner,
            breach: enchants.breach(),
            disables_shield: used.map_or(0.0, |used| used.disables_shield),
            ignition: 0,
            reply: None,
            answered: Default::default(),
        };
        let strike = Shot {
            source: &source,
            amount: stroke.total(),
            assault: &assault(Manner::Strike { shove }),
            difficulty,
        };
        let effects = Effects {
            resistance: whole(&case["resistance"]) + 1,
            ..Effects::default()
        };
        let body = (&case["pos_v"], single(&case["tete"]), flag(&case["sol_v"]));
        let reception = victim.take(&strike, body, effects, &mut level, &mut own);
        if !victim.is_player
            && let Some(blow) = reception.blow
        {
            let cries = if blow.full { 2 } else { 0 };
            let calls = usize::from(difficulty == Difficulty::Hard);
            assert_eq!(own.0.len(), cries + calls, "{label} cris");
            own.0.clear();
        }
        if reception.verdict.accepted {
            if shove > 0.0 {
                motion.brake();
                sprinting = false;
            }
            if stroke.sweeping {
                sweep(
                    case,
                    &stroke,
                    &enchants,
                    &assault(Manner::Sweep),
                    &mut animals,
                );
            }
            if let Some(height) = stroke.smash {
                motion.velocity[1] = REBOUND;
                fall = 0.0;
                let wave = Wave::of(vector(&case["pos_v"]), height);
                for (animal, shown) in animals.iter_mut().zip(case["temoins0"].as_array().unwrap())
                {
                    let push = wave.push(vector(&shown["pos"]), 0.0).unwrap_or_default();
                    animal.velocity = [0, 1, 2].map(|axis| animal.velocity[axis] + push[axis]);
                }
            }
            if let Some(used) = used {
                wear(&mut weapon, used.wear, &mut level);
            }
            tired = 0.1f32;
        }
    }
    assert!(level.0.is_empty() && own.0.is_empty(), "{label} tirages");
    let (absorption, tiredness, cooldown, last) = readings(&victim.vitals);
    let wanted = |name: &str| single(&result[name]);
    assert_eq!(victim.vitals.health(), wanted("sante"), "{label} sante");
    assert_eq!(victim.vitals.is_dead(), died, "{label} mort");
    assert_eq!(last, wanted("dernier"), "{label} dernier");
    assert_eq!(cooldown, whole(&result["invul"]), "{label} invul");
    assert_eq!(sprinting, flag(&result["sprint"]), "{label} sprint");
    assert_eq!(motion.velocity, vector(&result["vitesse_a"]), "{label}");
    assert_eq!(fall, number(&result["chute"]), "{label} chute");
    assert_eq!(tired, wanted("epuisement"), "{label} epuisement");
    if died {
        return;
    }
    assert_eq!(victim.velocity, vector(&result["vitesse_v"]), "{label}");
    assert_eq!(absorption, wanted("absorption"), "{label} absorption");
    if victim.is_player {
        assert_eq!(tiredness, wanted("epuisement_v"), "{label} fatigue");
    }
    let shield = victim.shield.map(|(item, _)| item);
    let wanted = expected(&result["bouclier_usure"]);
    assert_eq!(damage_of(&shield), wanted, "{label} bouclier");
    let wanted = flag(&result["bouclier_recharge"]).then_some(100);
    assert_eq!(victim.disabled, wanted, "{label} recharge");
    assert_eq!(damage_of(&weapon), expected(&result["usure"]), "{label}");
    for index in 0..4 {
        let worn = damage_of(&victim.pieces[3 - index]);
        let wanted = expected(&result["armure_usure"][index]);
        assert_eq!(worn, wanted, "{label} piece {index}");
    }
    for (animal, wanted) in animals.iter().zip(result["temoins"].as_array().unwrap()) {
        assert_eq!(animal.vitals.health(), single(&wanted["sante"]), "{label}");
        assert_eq!(animal.velocity, vector(&wanted["vitesse"]), "{label}");
    }
}

fn sweep(
    case: &Value,
    stroke: &Stroke,
    enchants: &Enchants,
    assault: &Assault,
    animals: &mut [Victim],
) {
    let pig = static_registry_id(ENTITY_TYPE_REGISTRY, "minecraft:pig").unwrap();
    let ratio = number(&case["attr_balayage"]);
    let source = DamageSource {
        kind: stroke.kind,
        cause: None,
        direct: None,
        position: None,
    };
    for (index, animal) in animals.iter_mut().enumerate() {
        let shown = &case["temoins0"][index];
        let feet = vector(&shown["pos"]);
        let reach = (0.6 + number(&shown["larg"])) / 2.0;
        let victim = vector(&case["pos_v"]);
        let gap = |axis: usize| (feet[axis] - victim[axis]).abs() - reach;
        let squared: f64 = (0..3)
            .map(|axis| (feet[axis] - assault.origin[axis]).powi(2))
            .sum();
        if gap(0) >= 1.0 || gap(2) >= 1.0 || squared >= 9.0 {
            continue;
        }
        let shot = Shot {
            source: &source,
            amount: stroke.swept(ratio, enchants, pig),
            assault,
            difficulty: Difficulty::Normal,
        };
        let mut none = Script::default();
        let body = (&shown["pos"], 0.0, true);
        animal.take(
            &shot,
            body,
            Effects::default(),
            &mut Script::default(),
            &mut none,
        );
    }
}

#[test]
fn coups_du_serveur_officiel() {
    let data: Value = serde_json::from_str(CASES).unwrap();
    let cases = data["coups"].as_array().unwrap();
    assert_eq!(cases.len(), 125);
    for case in cases {
        play(case);
    }
}

#[test]
fn recharge_de_chaque_objet() {
    let data: Value = serde_json::from_str(CASES).unwrap();
    let table = data["recharge"].as_object().unwrap();
    assert_eq!(table.len(), 44);
    for (name, row) in table {
        let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        let mut attributes = Attributes::new();
        attributes.equip(WornSlot::MainHand, Some(&enchanted(id, &[])));
        let speed = attributes.value(Attribute::AttackSpeed);
        assert_eq!(
            attributes.value(Attribute::AttackDamage),
            number(&row[0]),
            "{name}"
        );
        assert_eq!(speed, number(&row[1]), "{name}");
        assert_eq!(delay(speed), single(&row[2]), "{name}");
        let first = |reached: &dyn Fn(f32) -> bool| {
            (0..200).find(|&ticks| reached(charge(ticks, 0.5, speed)))
        };
        let full = first(&|charge| charge > 0.9);
        assert_eq!(full, Some(whole(&row[3])), "{name}");
        let whole_power = first(&|charge| charge >= 1.0);
        assert_eq!(whole_power, Some(whole(&row[4])), "{name}");
    }
    let empty = combat_traits(0, &ItemComponents::EMPTY);
    assert_eq!(empty.weapon.map(|weapon| weapon.wear), None);
}

#[test]
fn estoc_pousse_meme_refuse() {
    let rest = [0.0, -0.0784000015258789, 0.0];
    let feet = serde_json::json!([0.5, -60.0, 3.0]);
    let source = DamageSource {
        kind: damage_type_id("minecraft:spear").unwrap(),
        cause: None,
        direct: None,
        position: None,
    };
    let thrust = |health: f32, amount: f32, lifts: bool, shove: f32| {
        let assault = Assault {
            author: Prey::Player(0),
            origin: [0.5, -60.0, 0.5],
            yaw: 0.0,
            manner: Manner::Thrust { lifts, shove },
            breach: 0.0,
            disables_shield: 0.0,
            ignition: 0,
            reply: None,
            answered: AtomicBool::new(false),
        };
        let shot = Shot {
            source: &source,
            amount,
            assault: &assault,
            difficulty: Difficulty::Normal,
        };
        let mut victim = Victim {
            velocity: rest,
            is_player: true,
            ..Victim::animal(health)
        };
        let body = (&feet, 180.0, true);
        let (mut level, mut own) = (Script::default(), Script::default());
        let effects = Effects::default();
        let reception = victim.take(&shot, body, effects, &mut level, &mut own);
        (reception, victim.velocity)
    };
    let lifted = [0.0, 0.36080000519752503, 0.4000000059604645];
    let (hit, kept) = thrust(20.0, 3.0, true, 0.0);
    assert_eq!((hit.thrown, kept), (Some(lifted), rest));
    assert_eq!((hit.verdict.lost, hit.tilt), (3.0, None));
    let (hit, kept) = thrust(20.0, 3.0, true, 1.0);
    assert_eq!((hit.thrown, kept), (Some(lifted), [0.0, 0.4, 1.0]));
    let (refused, kept) = thrust(20.0, 0.0, true, 0.0);
    assert_eq!((refused.thrown, kept), (None, lifted));
    assert!(refused.pushed && !refused.verdict.accepted);
    let (hit, kept) = thrust(20.0, 3.0, false, 1.0);
    assert_eq!((hit.thrown, hit.bumped, kept), (None, true, rest));
    let (dead, kept) = thrust(0.0, 3.0, true, 1.0);
    assert_eq!((dead.verdict.accepted, kept), (false, rest));
}
