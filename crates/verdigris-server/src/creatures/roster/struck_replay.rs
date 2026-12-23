use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use verdigris_protocol::combat_tables::{CombatTraits, WornSlot, combat_traits, is_sword};
use verdigris_protocol::{default_state_of_name, item_id_of_name};

use super::super::creature::Creature;
use super::super::random::Random;
use crate::assault::{Assault, Manner, Reply, Verdict};
use crate::attributes::{Attribute, Attributes};
use crate::eating::Hand;
use crate::enchants::Enchants;
use crate::enchants::tests::enchanted;
use crate::melee::{Arms, CHARGE_LEAD, Grip, HALF_TICK, Span, brushed, deliver, heave};
use crate::motion::Motion;
use crate::player::{EYE_HEIGHT, ItemSlot};
use crate::presence::scene::scene;
use crate::registry::{ControlMsg, Outbound, PlayerRegistry};
use crate::smash::REBOUND;
use crate::spear::{Jab, gaze, pierced};
use crate::strike::{Attack, Stroke, charge};

use crate::target::{Prey, Target};
use crate::vitals::{Attacker, DamageSource};

const HITS: &str = include_str!("../../../../../tests-data/creature-hits.json");
const AUTHOR: u128 = 1;
const FLOOR: i32 = 63;

fn number(value: &Value) -> f64 {
    match value {
        Value::String(text) => text.parse().unwrap(),
        other => other.as_f64().unwrap(),
    }
}

fn vector(value: &Value) -> [f64; 3] {
    [0, 1, 2].map(|axis| number(&value[axis]))
}

fn whole(value: &Value) -> i32 {
    value.as_i64().unwrap() as i32
}

fn weapon(case: &Value) -> Option<ItemSlot> {
    let name = format!("minecraft:{}", case[0].as_str().unwrap());
    let levels = case[1].as_object().unwrap().iter();
    let levels: Vec<(&str, i32)> = levels
        .map(|(name, level)| (name.as_str(), whole(level)))
        .collect();
    Some(enchanted(item_id_of_name(&name)?, &levels))
}

struct Beast {
    id: i32,
    calm: Box<Creature>,
}

struct Fight {
    registry: PlayerRegistry,
    answers: UnboundedReceiver<Outbound>,
    reply: Reply,
    beasts: Vec<Beast>,
    arms: Arms,
    traits: CombatTraits,
    attributes: Attributes,
    from: [f64; 3],
    yaw: f32,
    charge: f32,
    motion: Motion,
    sprinting: bool,
    wear: i32,
}

fn raise(registry: &PlayerRegistry, slot: usize, beast: &Value) -> Beast {
    let name = format!("minecraft:{}", beast[0].as_str().unwrap());
    let id = registry.spawn_creature(&name, vector(&beast[2])).unwrap();
    let mut store = registry.creatures.lock();
    let mut creature = store.herd.take(slot).unwrap();
    creature.age = -24_000 * whole(&beast[1]);
    creature.velocity = vector(&beast[3]);
    creature.on_ground = whole(&beast[4]) == 1;
    creature.health = number(&beast[5]) as f32;
    creature.burning = whole(&beast[6]);
    creature.guard = whole(&beast[7]);
    creature.last_blow = number(&beast[8]) as f32;
    creature.dice = Random::seeded(beast[9].as_i64().unwrap());
    let calm = creature.clone();
    store.herd.put_back(slot, creature);
    Beast { id, calm }
}

impl Fight {
    fn of(case: &Value) -> Self {
        let (registry, _, _) = scene(0);
        let held = weapon(case);
        let traits = held
            .as_ref()
            .map(|item| combat_traits(item.item, &item.components))
            .unwrap_or_default();
        let mut attributes = Attributes::new();
        attributes.equip(WornSlot::MainHand, held.as_ref());
        let charge = charge(
            whole(&case[2]),
            HALF_TICK,
            attributes.value(Attribute::AttackSpeed),
        );
        assert_eq!(charge, number(&case[3]) as f32);
        let attacker = Attacker {
            entity_id: 1,
            is_player: true,
        };
        let arms = Arms {
            source: DamageSource {
                kind: traits.damage_type.unwrap_or_default(),
                cause: Some(attacker),
                direct: Some(1),
                position: None,
            },
            enchants: Enchants::of(held.as_ref()),
            disables_shield: 0.0,
            grip: held.map(|item| Grip {
                hand: Hand::Main,
                index: 0,
                item,
            }),
        };
        let beasts = case[11].as_array().unwrap().iter().enumerate();
        let beasts = beasts
            .map(|(slot, beast)| raise(&registry, slot, beast))
            .collect();
        let (sender, answers) = unbounded_channel();
        let mut motion = Motion::default();
        motion.velocity = vector(&case[10]);
        Fight {
            registry,
            answers,
            reply: Reply { sender, ticket: 7 },
            beasts,
            arms,
            traits,
            attributes,
            from: vector(&case[4]),
            yaw: number(&case[5]) as f32,
            charge,
            motion,
            sprinting: whole(&case[7]) == 1,
            wear: 0,
        }
    }

    fn deal(&mut self, target: Prey, amount: f32, manner: Manner) -> Verdict {
        let assault = Assault {
            author: Prey::Player(AUTHOR),
            origin: self.from,
            yaw: self.yaw,
            manner,
            breach: 0.0,
            disables_shield: 0.0,
            ignition: self.arms.enchants.ignition_ticks(),
            reply: Some(Reply {
                sender: self.reply.sender.clone(),
                ticket: self.reply.ticket,
            }),
            answered: Default::default(),
        };
        deliver(&self.registry, &self.arms, target, amount, assault);
        let Ok(Outbound::Control(ControlMsg::Outcome { ticket, verdict })) =
            self.answers.try_recv()
        else {
            panic!("coup sans verdict");
        };
        assert_eq!(ticket, 7);
        assert!(self.answers.try_recv().is_err());
        verdict
    }

    fn tire(&mut self) {
        self.wear += self.traits.weapon.map_or(0, |weapon| weapon.wear);
    }

    fn halt(&mut self) {
        self.motion.brake();
        self.sprinting = false;
    }

    fn knockback(&self) -> f32 {
        self.attributes.value(Attribute::AttackKnockback) as f32 + self.arms.enchants.knockback()
    }

    fn stroke(&self, case: &Value, target: &Target) -> Option<Stroke> {
        let held = self.arms.grip.as_ref().map(|grip| grip.item.item);
        Attack {
            damage: self.attributes.value(Attribute::AttackDamage) as f32,
            charge: self.charge,
            kind: self.traits.damage_type,
            enchants: &self.arms.enchants,
            target: target.entity_type,
            sprinting: self.sprinting,
            on_ground: whole(&case[8]) == 1,
            hindered: false,
            fall: number(&case[9]),
            movement: [0.0; 3],
            movement_speed: self.attributes.value(Attribute::MovementSpeed),
            sweeps: held.is_some_and(is_sword),
            smashes: case[0] == "mace",
        }
        .stroke()
    }

    fn strike(&mut self, case: &Value) {
        let struck = self.registry.creatures.target(self.beasts[0].id).unwrap();
        let Some(stroke) = self.stroke(case, &struck) else {
            return;
        };
        self.arms.source.kind = stroke.kind;
        let shove = stroke.shove(self.knockback());
        let manner = Manner::Strike { shove };
        if !self.deal(struck.prey, stroke.total(), manner).accepted {
            return;
        }
        if shove > 0.0 {
            self.halt();
        }
        if stroke.sweeping {
            let ratio = self.attributes.value(Attribute::SweepingRatio);
            for other in brushed(&self.registry, AUTHOR, self.from, &struck) {
                let amount = stroke.swept(ratio, &self.arms.enchants, other.entity_type);
                self.deal(other.prey, amount, Manner::Sweep);
            }
        }
        if let Some(fall) = stroke.smash {
            self.motion.velocity[1] = REBOUND;
            heave(&self.registry, AUTHOR, &struck, fall);
        }
        self.tire();
    }

    fn thrust(&mut self, case: &Value) {
        let speed = self.attributes.value(Attribute::AttackSpeed);
        if charge(whole(&case[2]), CHARGE_LEAD, speed) < self.traits.min_charge {
            return;
        }
        let range = self.traits.range.unwrap();
        let [x, y, z] = self.from;
        let eye = [x, y + EYE_HEIGHT, z];
        let gaze = gaze(self.yaw, number(&case[6]) as f32);
        let span = Span {
            min: f64::from(range.min),
            max: f64::from(range.max),
            margin: f64::from(range.margin),
        };
        let stone = default_state_of_name("minecraft:stone").unwrap();
        let floor = |[_, y, _]: [i32; 3]| if y == FLOOR { stone } else { 0 };
        let damage = self.attributes.value(Attribute::AttackDamage) as f32;
        let lifts = self.traits.piercing.as_ref().unwrap().knocks_back;
        for target in pierced(&self.registry, (AUTHOR, eye), gaze, &span, &floor) {
            let prey = target.prey;
            let jab = Jab::thrust(target, damage, self.charge, &self.arms.enchants, lifts);
            let jab = jab.pushing(self.knockback());
            self.deal(prey, jab.amount(), jab.manner());
            jab.recoil(&mut self.motion);
            self.sprinting &= !lifts;
            self.tire();
        }
    }

    fn check(&self, case: &Value, label: usize) -> usize {
        let end = &case[12];
        assert_eq!(self.motion.velocity, vector(&end[0]), "{label} élan");
        assert_eq!(i32::from(self.sprinting), whole(&end[1]), "{label} sprint");
        assert_eq!(self.wear, whole(&end[2]), "{label} usure");
        let store = self.registry.creatures.lock();
        let mut touched = 0;
        for (slot, beast) in self.beasts.iter().enumerate() {
            let label = format!("{label} bête {slot}");
            let mut now = store.herd.get(slot).unwrap().clone();
            let after = &case[11][slot][10];
            if after.is_null() {
                assert_eq!(now.health, beast.calm.health, "{label}");
                assert_eq!(now.velocity, beast.calm.velocity, "{label}");
                assert_eq!(now.dice.state(), beast.calm.dice.state(), "{label}");
                assert_eq!(now.credit, None, "{label}");
                continue;
            }
            touched += 1;
            assert_eq!(now.health, number(&after[0]) as f32, "{label} santé");
            assert_eq!(now.velocity, vector(&after[1]), "{label} vitesse");
            assert_eq!(now.burning, whole(&after[2]), "{label} feu");
            assert_eq!(now.guard, whole(&after[3]), "{label} délai");
            assert_eq!(now.flinch, whole(&after[4]), "{label} sursaut");
            let credit = now.credit.map_or(0, |credit| credit.left);
            assert_eq!(credit, whole(&after[5]), "{label} crédit");
            now.dice.skip(1);
            let drawn = (now.dice.state() >> 16) as i32;
            assert_eq!(drawn, whole(&after[6]), "{label} tirages");
        }
        touched
    }
}

#[test]
fn coups_portes_par_un_joueur_au_serveur_officiel() {
    let cases: Value = serde_json::from_str(HITS).unwrap();
    let cases = cases.as_array().unwrap();
    let mut touched = 0;
    for (label, case) in cases.iter().enumerate() {
        let mut fight = Fight::of(case);
        if fight.traits.piercing.is_some() {
            fight.thrust(case);
        } else {
            fight.strike(case);
        }
        touched += fight.check(case, label);
    }
    assert_eq!((cases.len(), touched), (240, 247));
}
