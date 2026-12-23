use std::collections::VecDeque;

use verdigris_protocol::GameMode;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat::ANIMATE_MAGIC_CRITICAL;
use verdigris_protocol::combat_tables::{ChargeCondition, CombatTraits, Kinetic, combat_traits};
use verdigris_protocol::survival::{entity_event_payload, packet_ids};

use crate::assault::{Manner, Verdict};
use crate::attributes::Attribute;
use crate::brandish::Raised;
use crate::eating::Hand;
use crate::enchants::Enchants;
use crate::knockback::{cosine, sine};
use crate::melee::{self, Arms, Grip, PATIENCE, Span};
use crate::motion::Motion;
use crate::presence::distance_squared;
use crate::ray::wall;
use crate::registry::PlayerRegistry;
use crate::strike::{charge, tempered};
use crate::surroundings;
use crate::survival::{self, Noise, play_sound_to_all, play_sound_to_others, rules, send_and_show};
use crate::target::{Prey, Target};
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, Session, broadcast_swing};

pub(crate) const STAB: i32 = 8;

pub(crate) const ENTITY_EVENT_LANCED: i8 = 2;
const TICKS_PER_SECOND: f64 = 20.0;
const SEARCH_SLACK: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Ray {
    from: [f64; 3],
    to: [f64; 3],
}

impl Ray {
    fn along(eye: [f64; 3], gaze: [f64; 3], near: f64, far: f64) -> Self {
        let at = |distance: f64| [0, 1, 2].map(|axis| eye[axis] + gaze[axis] * distance);
        Ray {
            from: at(near),
            to: at(far),
        }
    }

    fn bounds(&self) -> Aabb {
        let ends =
            |pick: fn(f64, f64) -> f64| [0, 1, 2].map(|axis| pick(self.from[axis], self.to[axis]));
        Aabb {
            min: ends(f64::min),
            max: ends(f64::max),
        }
    }

    fn entry(&self, body: &Aabb) -> Option<f64> {
        let (mut enter, mut leave) = (0.0f64, 1.0f64);
        for axis in 0..3 {
            let start = self.from[axis];
            let step = self.to[axis] - start;
            if step == 0.0 {
                if start < body.min[axis] || start > body.max[axis] {
                    return None;
                }
                continue;
            }
            let near = (body.min[axis] - start) / step;
            let far = (body.max[axis] - start) / step;
            enter = enter.max(near.min(far));
            leave = leave.min(near.max(far));
        }
        (enter <= leave).then_some(enter)
    }

    fn pierces(&self, body: &Aabb, margin: f64, state: &impl Fn([i32; 3]) -> i32) -> bool {
        if self.entry(body).is_some() {
            return true;
        }
        let brushed = self.entry(&body.inflate([margin; 3]));
        let Some(share) = brushed.filter(|share| *share > 0.0) else {
            return false;
        };
        let from =
            [0, 1, 2].map(|axis| self.from[axis] + share * (self.to[axis] - self.from[axis]));
        let middle = [0, 1, 2].map(|axis| (body.min[axis] + body.max[axis]) / 2.0);
        let to = wall(from, middle, state).map_or(middle, |wall| wall.point);
        Ray { from, to }.entry(body).is_some()
    }
}

pub(crate) fn gaze(yaw: f32, pitch: f32) -> [f64; 3] {
    let [sin_yaw, cos_yaw, sin_pitch, cos_pitch] =
        [sine(-yaw), cosine(-yaw), sine(pitch), cosine(pitch)].map(|value| value as f32);
    [sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch].map(f64::from)
}

pub(crate) fn along(movement: [f64; 3], gaze: [f64; 3]) -> f64 {
    (0..3).map(|axis| movement[axis] * gaze[axis]).sum()
}

fn open_length(eye: [f64; 3], gaze: [f64; 3], far: f64, state: &impl Fn([i32; 3]) -> i32) -> f64 {
    let end = Ray::along(eye, gaze, 0.0, far).to;
    wall(eye, end, state).map_or(far, |wall| distance_squared(eye, wall.point).sqrt())
}

fn crossed(
    ray: &Ray,
    margin: f64,
    mut targets: Vec<Target>,
    state: &impl Fn([i32; 3]) -> i32,
) -> Vec<Target> {
    let entry = |target: &Target| ray.entry(&target.bounds().inflate([margin; 3]));
    targets.retain(|target| ray.pierces(&target.bounds(), margin, state));
    targets.sort_by(|a, b| {
        entry(a)
            .unwrap_or_default()
            .total_cmp(&entry(b).unwrap_or_default())
    });
    targets
}

fn skewered(session: &Session<'_>, traits: &CombatTraits, gaze: [f64; 3]) -> Vec<Target> {
    let stance = survival::stance(session);
    if !stance.is_reachable() {
        return Vec::new();
    }
    let player = &session.player;
    let mut span = Span::of(player, traits);
    span.max += along(player.fighter.motion.known(), gaze).max(0.0);
    let states = surroundings::loaded_states(session.world);
    let author = (session.uuid, stance.eye());
    pierced(&session.registry, author, gaze, &span, &states)
}

pub(crate) fn pierced(
    registry: &PlayerRegistry,
    (author, eye): (u128, [f64; 3]),
    gaze: [f64; 3],
    span: &Span,
    state: &impl Fn([i32; 3]) -> i32,
) -> Vec<Target> {
    pierced_among(eye, gaze, span, state, |area| {
        let mut targets = registry.targets_within(area);
        let pvp = registry.pvp();
        targets.retain(|target| {
            let open = match target.prey {
                Prey::Player(uuid) => pvp && uuid != author,
                Prey::Creature(_) => true,
            };
            open && target.alive && !target.spectator
        });
        targets
    })
}

pub(crate) fn pierced_among(
    eye: [f64; 3],
    gaze: [f64; 3],
    span: &Span,
    state: &impl Fn([i32; 3]) -> i32,
    within: impl FnOnce(&Aabb) -> Vec<Target>,
) -> Vec<Target> {
    let far = open_length(eye, gaze, span.max, state);
    if far < span.min {
        return Vec::new();
    }
    let ray = Ray::along(eye, gaze, span.min, far);
    let area = ray.bounds().inflate([span.margin + SEARCH_SLACK; 3]);
    crossed(&ray, span.margin, within(&area), state)
}

#[derive(Debug, Clone)]
pub(crate) struct Jab {
    target: Target,
    base: f32,
    bonus: f32,
    lifts: bool,
    shove: f32,
}

impl Jab {
    pub(crate) fn thrust(
        target: Target,
        damage: f32,
        share: f32,
        enchants: &Enchants,
        lifts: bool,
    ) -> Self {
        Jab {
            base: damage * tempered(share),
            bonus: share * (enchants.sharpen(damage, target.entity_type) - damage),
            lifts,
            shove: 0.0,
            target,
        }
    }

    pub(crate) fn pushing(self, knockback: f32) -> Self {
        let shove = knockback / 2.0;
        Jab { shove, ..self }
    }

    pub(crate) fn prey(&self) -> Prey {
        self.target.prey
    }

    pub(crate) fn amount(&self) -> f32 {
        self.base + self.bonus
    }

    pub(crate) fn manner(&self) -> Manner {
        Manner::Thrust {
            lifts: self.lifts,
            shove: self.shove,
        }
    }

    pub(crate) fn lifts(&self) -> bool {
        self.lifts
    }

    pub(crate) fn recoil(&self, motion: &mut Motion) {
        for _ in 0..self.brakes() {
            motion.brake();
        }
    }

    pub(crate) fn brakes(&self) -> usize {
        usize::from(self.lifts) + usize::from(self.lifts && self.shove > 0.0)
    }
}

pub(crate) struct Charge<'a> {
    pub(crate) kinetic: &'a Kinetic,
    pub(crate) enchants: &'a Enchants,
    pub(crate) bare: f32,
    pub(crate) ease: f32,
    pub(crate) ticks: i32,
    pub(crate) movement: [f64; 3],
    pub(crate) gaze: [f64; 3],
}

fn meets(condition: Option<ChargeCondition>, ticks: i32, speed: f64, relative: f64) -> bool {
    condition.is_some_and(|wanted| {
        ticks <= wanted.max_ticks
            && speed >= f64::from(wanted.min_speed)
            && relative >= f64::from(wanted.min_relative_speed)
    })
}

impl Charge<'_> {
    pub(crate) fn touch(
        &self,
        contacts: &mut Vec<(Prey, i32)>,
        targets: Vec<Target>,
    ) -> VecDeque<Jab> {
        contacts.retain(|&(_, since)| self.ticks - since < self.kinetic.contact_cooldown);
        let mut jabs = VecDeque::new();
        for target in targets {
            let prey = target.prey;
            if contacts.iter().any(|&(known, _)| known == prey) {
                continue;
            }
            contacts.push((prey, self.ticks));
            jabs.extend(self.meet(target));
        }
        jabs
    }

    fn meets(&self, condition: Option<ChargeCondition>, speed: f64, relative: f64) -> bool {
        let eased = condition.map(|wanted| ChargeCondition {
            min_speed: wanted.min_speed * self.ease,
            min_relative_speed: wanted.min_relative_speed * self.ease,
            ..wanted
        });
        meets(eased, self.ticks, speed, relative)
    }

    fn meet(&self, target: Target) -> Option<Jab> {
        let pace = |movement| along(movement, self.gaze) * TICKS_PER_SECOND;
        let speed = pace(self.movement);
        let relative = (speed - pace(target.drift)).max(0.0);
        let lifts = self.meets(self.kinetic.knockback, speed, relative);
        let hurts = self.meets(self.kinetic.damage, speed, relative);
        if !lifts && !hurts {
            return None;
        }
        let (base, bonus) = if hurts {
            let base = self.bare + (relative * f64::from(self.kinetic.multiplier)).floor() as f32;
            let sharp = self.enchants.sharpen(base, target.entity_type);
            (base, sharp - base)
        } else {
            (0.0, 0.0)
        };
        Some(Jab {
            target,
            base,
            bonus,
            lifts,
            shove: 0.0,
        })
    }
}

#[derive(Debug)]
enum Style {
    Thrust {
        sound: Option<String>,
        hit_sound: Option<String>,
    },
    Charge,
}

#[derive(Debug)]
pub(crate) struct Lunge {
    pub(crate) ticket: u64,
    pub(crate) patience: i32,
    arms: Arms,
    style: Style,
    struck: Option<Jab>,
    queue: VecDeque<Jab>,
    touched: bool,
}

impl Lunge {
    fn new(arms: Arms, style: Style, queue: VecDeque<Jab>) -> Self {
        Lunge {
            ticket: 0,
            patience: 0,
            arms,
            style,
            struck: None,
            queue,
            touched: false,
        }
    }
}

pub(crate) async fn thrust(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let player = &session.player;
    if player.mode == GameMode::Spectator || player.survival.vitals.is_loading() {
        return false;
    }
    let Some(grip) = Grip::of(player, Hand::Main) else {
        return false;
    };
    let traits = combat_traits(grip.item.item, &grip.item.components);
    let Some(piercing) = &traits.piercing else {
        return false;
    };
    let attributes = &player.fighter.attributes;
    let speed = attributes.value(Attribute::AttackSpeed);
    let ticks = player.fighter.strength;
    if charge(ticks, melee::CHARGE_LEAD, speed) < traits.min_charge {
        return false;
    }
    let share = charge(ticks, melee::HALF_TICK, speed);
    let damage = attributes.value(Attribute::AttackDamage) as f32;
    let arms = Arms::of(session, Some(grip), &traits);
    let lifts = piercing.knocks_back;
    let jab = |target| Jab::thrust(target, damage, share, &arms.enchants, lifts);
    let gaze = gaze(player.yaw, player.pitch);
    let queue = skewered(session, &traits, gaze).into_iter().map(jab);
    let queue = queue.collect();
    let style = Style::Thrust {
        sound: piercing.sound.clone(),
        hit_sound: piercing.hit_sound.clone(),
    };
    session.player.fighter.strength = 0;
    press_on(stream, framing, session, Lunge::new(arms, style, queue)).await
}

pub(crate) async fn ram(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    raised: Raised,
) -> bool {
    let player = &session.player;
    let Some(grip) = Grip::of(player, raised.hand) else {
        return false;
    };
    let traits = combat_traits(grip.item.item, &grip.item.components);
    let Some(kinetic) = traits
        .kinetic
        .as_ref()
        .filter(|kinetic| raised.ticks >= kinetic.delay)
    else {
        return false;
    };
    let gaze = gaze(player.yaw, player.pitch);
    let movement = player.fighter.motion.known();
    let arms = Arms::of(session, Some(grip), &traits);
    let charge = Charge {
        kinetic,
        enchants: &arms.enchants,
        bare: Attribute::AttackDamage.base() as f32,
        ease: 1.0,
        ticks: raised.ticks - kinetic.delay,
        movement,
        gaze,
    };
    let targets = skewered(session, &traits, gaze);
    let contacts = &mut session.player.fighter.engagements.contacts;
    let queue = charge.touch(contacts, targets);
    if queue.is_empty() {
        return false;
    }
    press_on(
        stream,
        framing,
        session,
        Lunge::new(arms, Style::Charge, queue),
    )
    .await
}

async fn press_on(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    mut lunge: Lunge,
) -> bool {
    let Some(jab) = lunge.queue.pop_front() else {
        return conclude(stream, framing, session, &lunge).await;
    };
    let knockback = session
        .player
        .fighter
        .attributes
        .value(Attribute::AttackKnockback) as f32
        + lunge.arms.enchants.knockback();
    let jab = jab.pushing(knockback);
    let (amount, manner) = (jab.amount(), jab.manner());
    let Some(ticket) = melee::launch(session, &lunge.arms, jab.target.prey, amount, manner) else {
        return false;
    };
    lunge.ticket = ticket;
    lunge.patience = PATIENCE;
    lunge.struck = Some(jab);
    session.player.fighter.engagements.lunges.push(lunge);
    false
}

pub(crate) async fn settle(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    mut lunge: Lunge,
    verdict: Verdict,
) -> bool {
    let Some(jab) = lunge.struck.take() else {
        return false;
    };
    if jab.lifts {
        jab.recoil(&mut session.player.fighter.motion);
        melee::set_sprinting(session, false);
    }
    lunge.touched |= verdict.accepted || jab.lifts;
    if verdict.accepted
        && jab.bonus > 0.0
        && melee::animate(stream, framing, session, ANIMATE_MAGIC_CRITICAL).await
        || melee::show_hearts(stream, framing, session, &jab.target, verdict.lost).await
        || melee::wear_weapon(stream, framing, session, lunge.arms.grip.as_ref()).await
    {
        return true;
    }
    let rules = rules(session);
    let vitals = &mut session.player.survival.vitals;
    vitals.exhaust(melee::ATTACK_COST, rules);
    press_on(stream, framing, session, lunge).await
}

async fn conclude(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    lunge: &Lunge,
) -> bool {
    match &lunge.style {
        Style::Thrust { sound, hit_sound } => {
            if lunge.touched
                && let Some(event) = hit_sound
                && play_sound_to_all(stream, framing, session, Noise::of_player(event)).await
            {
                return true;
            }
            if let Some(event) = sound {
                play_sound_to_others(session, Noise::of_player(event));
            }
            broadcast_swing(session);
            false
        }
        Style::Charge => {
            let id = packet_ids::clientbound::ENTITY_EVENT;
            let event = entity_event_payload(session.entity_id, ENTITY_EVENT_LANCED);
            lunge.touched && send_and_show(stream, framing, session, id, &event).await
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use verdigris_protocol::{ItemComponents, item_id_of_name};

    use super::*;
    use crate::creatures::stage::{point, read};
    use crate::ray::tests::terrain;

    const CHARGES: &str = include_str!("../../../tests-data/spear-charges.json");
    const COW: Prey = Prey::Creature(1);

    const EYE: [f64; 3] = [0.5, 1.62, 0.5];

    fn body(feet: [f64; 3]) -> Aabb {
        let [x, y, z] = feet;
        Aabb {
            min: [x - 0.3, y, z - 0.3],
            max: [x + 0.3, y + 1.8, z + 0.3],
        }
    }

    #[test]
    fn regard_selon_les_angles() {
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|axis| (a[axis] - b[axis]).abs() < 1.0e-4);
        assert!(near(gaze(0.0, 0.0), [0.0, 0.0, 1.0]));
        assert!(near(gaze(90.0, 0.0), [-1.0, 0.0, 0.0]));
        assert!(near(gaze(0.0, 90.0), [0.0, -1.0, 0.0]));
    }

    #[test]
    fn segment_entre_deux_et_quatre_blocs_et_demi() {
        let ray = Ray::along(EYE, [0.0, 0.0, 1.0], 2.0, 4.5);
        let touches = |x: f64, z: f64| ray.pierces(&body([x, 0.0, z]), 0.125, &|_| 0);
        assert!(touches(0.5, 0.5 + 4.5 + 0.42) && !touches(0.5, 0.5 + 4.5 + 0.43));
        assert!(touches(0.5, 0.5 + 2.0 - 0.29) && !touches(0.5, 0.5 + 2.0 - 0.31));
        assert!(touches(0.5, 2.5), "départ dans la boîte");
        assert!(touches(0.92, 3.5) && !touches(0.93, 3.5), "à côté");
        assert!(!touches(0.92, 2.5), "départ dans la seule marge");
    }

    #[test]
    fn mur_et_barriere_arretent_le_segment() {
        let named = |name: &str| verdigris_protocol::default_state_of_name(name).unwrap();
        let (stone, fence) = (named("minecraft:stone"), named("minecraft:oak_fence"));
        let world =
            |state: i32, wall: [i32; 3]| move |at: [i32; 3]| if at == wall { state } else { 0 };
        let ahead = [0.0, 0.0, 1.0];
        let open = |state, wall| open_length(EYE, ahead, 4.5, &world(state, wall));
        assert_eq!(open(stone, [0, 1, 3]), 2.5);
        assert_eq!(open(stone, [1, 1, 3]), 4.5);
        assert_eq!(open(fence, [0, 1, 3]), 2.875);
        assert_eq!(open(fence, [0, 0, 3]), 4.5);
    }

    fn traits_of(name: &str) -> CombatTraits {
        let spear = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        combat_traits(spear, &ItemComponents::EMPTY)
    }

    fn cow(feet: [f64; 3]) -> Target {
        Target {
            prey: COW,
            entity_type: 0,
            feet,
            half: f64::from(0.9_f32) / 2.0,
            height: f64::from(1.4_f32),
            on_ground: true,
            drift: [0.0; 3],
            alive: true,
            spectator: false,
        }
    }

    #[test]
    fn un_contact_trop_lent_retient_la_cible_dix_ticks_comme_sur_le_jar() {
        let data: Value = serde_json::from_str(CHARGES).unwrap();
        let (mut touches, mut slow, mut blows) = (0, 0, 0);
        for record in data["charges"].as_array().unwrap() {
            let name = record["item"].as_str().unwrap();
            let kinetic = traits_of(name).kinetic.unwrap();
            let enchants = Enchants::default();
            let mut contacts = Vec::new();
            for (now, row) in record["ticks"].as_array().unwrap().iter().enumerate() {
                let words: Vec<&str> = row.as_str().unwrap().split(' ').collect();
                let [used, pace] = [words[0], words[1]].map(read::<f64>);
                let [near, _, _, pushed, known] = [2, 3, 4, 5, 6].map(|rank| words[rank] == "1");
                if used == 1.0 {
                    contacts.clear();
                }
                let charge = Charge {
                    kinetic: &kinetic,
                    enchants: &enchants,
                    bare: 1.0,
                    ease: 1.0,
                    ticks: used as i32 - 1 - kinetic.delay,
                    movement: [0.0, 0.0, pace],
                    gaze: [0.0, 0.0, 1.0],
                };
                let targets = if near && charge.ticks >= 0 {
                    vec![cow([0.5, 64.5, 3.5])]
                } else {
                    Vec::new()
                };
                let jabs = charge.touch(&mut contacts, targets);
                let touched = contacts.last() == Some(&(COW, charge.ticks));
                let told = jabs
                    .front()
                    .map_or((0.0, false), |jab| (jab.amount(), jab.lifts));
                assert_eq!(told, (read(words[4]), pushed), "{name} {now} {row}");
                assert_eq!(!contacts.is_empty(), known, "{name} {now} {row}");
                touches += usize::from(touched);
                slow += usize::from(touched && jabs.is_empty());
                blows += usize::from(told.0 > 0.0);
            }
        }
        assert_eq!((touches, slow, blows), (93, 37, 56));
    }

    #[test]
    fn la_lance_traverse_les_memes_cibles_que_sur_le_jar_au_ras_des_blocs() {
        let data: Value = serde_json::from_str(CHARGES).unwrap();
        let state = terrain(&data);
        let range = traits_of("iron_spear").range.unwrap();
        let mut met = 0;
        for case in data["thrusts"].as_array().unwrap() {
            let mut eye = point(&case[0]);
            eye[1] += f64::from(1.62_f32);
            let [yaw, pitch] = [1, 2].map(|rank| case[rank].as_f64().unwrap() as f32);
            let ahead = gaze(yaw, pitch);
            let movement = point(&case[3]);
            assert_eq!(movement, ahead.map(|side| side * 0.4), "{case}");
            let span = Span {
                min: f64::from(range.min),
                max: f64::from(range.max) + along(movement, ahead).max(0.0),
                margin: f64::from(range.margin),
            };
            let target = cow(point(&case[4]));
            let found = pierced_among(eye, ahead, &span, &state, |area| {
                let near = target.bounds().intersects(area);
                near.then(|| target.clone()).into_iter().collect()
            });
            assert_eq!(!found.is_empty(), case[5] == 1, "{case}");
            met += found.len();
        }
        assert_eq!(met, 1348);
    }

    #[test]
    fn conditions_de_charge() {
        let spear = verdigris_protocol::item_id_of_name("minecraft:iron_spear").unwrap();
        let traits = combat_traits(spear, &verdigris_protocol::ItemComponents::EMPTY);
        let kinetic = traits.kinetic.unwrap();
        assert!(meets(kinetic.knockback, 135, 5.2, 0.0));
        assert!(!meets(kinetic.knockback, 136, 5.2, 0.0));
        assert!(!meets(kinetic.knockback, 0, 5.0, 5.0));
        assert!(meets(kinetic.damage, 225, 4.7, 4.7));
        assert!(!meets(kinetic.damage, 226, 9.0, 9.0));
        assert!(!meets(kinetic.damage, 0, 9.0, 4.5));
        assert!(!meets(None, 0, 9.0, 9.0));
        assert!(!meets(kinetic.damage, 0, f64::NAN, f64::NAN));
    }
}
