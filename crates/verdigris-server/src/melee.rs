use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use tracing::debug;

use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat::{
    ANIMATE_CRITICAL, ANIMATE_MAGIC_CRITICAL, LEVEL_EVENT_SMASH, PARTICLE_DAMAGE_INDICATOR,
    PARTICLE_SWEEP_ATTACK, ParticleBurst, animate_payload, level_event_payload,
    level_particles_payload, packet_ids::clientbound as ids,
};
use verdigris_protocol::combat_tables::{CombatTraits, combat_traits, is_sword};
use verdigris_protocol::damage::PLAYER_ATTACK;
use verdigris_protocol::survival::{entity_event_payload, packet_ids};
use verdigris_protocol::{Component, GameMode, item_id_of_name, set_entity_motion_payload};

use crate::assault::{Assault, Manner, Reply, Verdict};
use crate::attributes::Attribute;
use crate::death::block_of;
use crate::dice::Luck;
use crate::eating::{Hand, OFFHAND_CASE};
use crate::enchants::Enchants;
use crate::knockback::{cosine, sine};
use crate::player::{ItemSlot, PlayerState, index_to_menu_slot};
use crate::presence::distance_squared;
use crate::registry::PlayerRegistry;
use crate::smash::{self, REBOUND, Wave};
use crate::spear::{self, Lunge};
use crate::strike::{Attack, Stroke, charge};
use crate::surroundings;
use crate::survival::{self, Noise, play_sound_to_all, rules, send, send_and_show};
use crate::target::{Prey, Target};
use crate::transport::ClientStream as TcpStream;
use crate::vitals::{Attacker, DamageSource, Immersion};
use crate::wear::{Worn, wear};
use crate::{Framing, Session, frame_arc, kick, on_ground_flag, play_cb, push_frame};

const INVALID_TARGET: &str = "multiplayer.disconnect.invalid_entity_attacked";
const REFUSED: &str = "minecraft:entity.player.attack.nodamage";
const SPRINT_HIT: &str = "minecraft:entity.player.attack.knockback";
const SWEEP: &str = "minecraft:entity.player.attack.sweep";
const REACH_SLACK: f64 = 3.0;
pub(crate) const HALF_TICK: f32 = 0.5;
pub(crate) const CHARGE_LEAD: f32 = 5.0;
pub(crate) const PATIENCE: i32 = 5;
const PARTICLE_RANGE: f64 = 32.0;
const SWEEP_AREA: [f64; 3] = [1.0, 0.25, 1.0];
const SWEEP_RANGE: f64 = 9.0;
const EVENT_RANGE: f64 = 64.0;
const SMASH_DUST: i32 = 750;
const SMASH_AREA: [f64; 3] = [3.5; 3];
const UNDERFOOT: f64 = 1.0e-5;
const FELT_DAMAGE: f32 = 2.0;
pub(crate) const ATTACK_COST: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) margin: f64,
}

impl Span {
    pub(crate) fn of(player: &PlayerState, traits: &CombatTraits) -> Self {
        let (min, max, margin) = match traits.range {
            None => {
                let max = player.fighter.attributes.value(Attribute::EntityRange);
                (0.0, max as f32, 0.0)
            }
            Some(range) if player.mode == GameMode::Creative => {
                (range.creative_min, range.creative_max, range.margin)
            }
            Some(range) => (range.min, range.max, range.margin),
        };
        Span {
            min: f64::from(min),
            max: f64::from(max),
            margin: f64::from(margin),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Reach {
    min: f64,
    max: f64,
}

impl Reach {
    pub(crate) fn of(player: &PlayerState, traits: &CombatTraits) -> Self {
        let span = Span::of(player, traits);
        let slack = span.margin + REACH_SLACK;
        Reach {
            min: span.min - slack,
            max: span.max + slack,
        }
    }

    pub(crate) fn covers(&self, eye: [f64; 3], body: &Aabb) -> bool {
        let gaps = (0..3).map(|axis| {
            let gap = (body.min[axis] - eye[axis]).max(eye[axis] - body.max[axis]);
            gap.max(0.0).powi(2)
        });
        let squared: f64 = gaps.sum();
        let near = self.min <= 0.0 || squared >= self.min * self.min;
        near && squared <= self.max * self.max
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Grip {
    pub(crate) hand: Hand,
    pub(crate) index: usize,
    pub(crate) item: ItemSlot,
}

impl Grip {
    pub(crate) fn of(player: &PlayerState, hand: Hand) -> Option<Self> {
        Some(Grip {
            hand,
            index: player.inventory.selected,
            item: hand.held(player)?,
        })
    }
}

#[derive(Debug)]
pub(crate) struct Arms {
    pub(crate) source: DamageSource,
    pub(crate) enchants: Enchants,
    pub(crate) disables_shield: f32,
    pub(crate) grip: Option<Grip>,
}

impl Arms {
    pub(crate) fn of(session: &Session<'_>, grip: Option<Grip>, traits: &CombatTraits) -> Self {
        Arms {
            source: DamageSource {
                kind: traits.damage_type.unwrap_or(PLAYER_ATTACK),
                cause: Some(Attacker {
                    entity_id: session.entity_id,
                    is_player: true,
                }),
                direct: Some(session.entity_id),
                position: None,
            },
            enchants: Enchants::of(grip.as_ref().map(|grip| &grip.item)),
            disables_shield: traits.weapon.map_or(0.0, |weapon| weapon.disables_shield),
            grip,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Engagement {
    awaited: Vec<u64>,
    patience: i32,
    begun: bool,
    stroke: Stroke,
    arms: Arms,
    knocked_back: bool,
    sweep_ratio: f64,
    target: Target,
    lost: f32,
}

#[derive(Debug, Default)]
pub(crate) struct Engagements {
    current: Vec<Engagement>,
    pub(crate) lunges: Vec<Lunge>,
    pub(crate) contacts: Vec<(Prey, i32)>,
    last_ticket: u64,
}

impl Engagements {
    pub(crate) fn is_waiting(&self) -> bool {
        self.current.iter().any(|entry| entry.patience > 0)
            || self.lunges.iter().any(|lunge| lunge.patience > 0)
    }

    pub(crate) fn tick(&mut self) {
        for entry in &mut self.current {
            entry.patience -= 1;
        }
        for lunge in &mut self.lunges {
            lunge.patience -= 1;
        }
    }

    fn take_lunge(&mut self, ticket: u64) -> Option<Lunge> {
        let index = self
            .lunges
            .iter()
            .position(|lunge| lunge.ticket == ticket)?;
        Some(self.lunges.swap_remove(index))
    }

    fn ticket(&mut self) -> u64 {
        self.last_ticket += 1;
        self.last_ticket
    }

    fn take(&mut self, ticket: u64) -> Option<Engagement> {
        let index = self
            .current
            .iter()
            .position(|entry| entry.awaited.contains(&ticket))?;
        let mut entry = self.current.swap_remove(index);
        entry.awaited.retain(|&awaited| awaited != ticket);
        Some(entry)
    }
}

fn is_mace(item: i32) -> bool {
    item_id_of_name("minecraft:mace") == Some(item)
}

pub(crate) async fn attack(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    entity_id: i32,
) -> bool {
    let player = &session.player;
    if player.mode == GameMode::Spectator || player.survival.vitals.is_loading() {
        return false;
    }
    let grip = Grip::of(player, Hand::Main);
    let traits = grip
        .as_ref()
        .map(|grip| combat_traits(grip.item.item, &grip.item.components))
        .unwrap_or_default();
    let target = session.registry.target(entity_id);
    let dropped = session.registry.items.bounds_of(entity_id);
    let creature = session.registry.creatures.bounds_of(entity_id);
    let known = target.as_ref().map(Target::bounds).or(dropped).or(creature);
    let Some(bounds) = known else {
        debug!(entity_id, "attaque d'une cible inconnue ignorée");
        return false;
    };
    let eye = survival::stance(session).eye();
    if !Reach::of(player, &traits).covers(eye, &bounds) {
        debug!(entity_id, "attaque hors de portée ignorée");
        return false;
    }
    if traits.piercing.is_some() {
        return false;
    }
    let target = target.or_else(|| session.registry.creatures.target(entity_id));
    if creature.is_some() && target.is_none() {
        return false;
    }
    let myself = Prey::Player(session.uuid);
    let Some(target) = target.filter(|target| target.prey != myself) else {
        kick(stream, framing, &Component::translate(INVALID_TARGET)).await;
        return true;
    };
    let speed = player.fighter.attributes.value(Attribute::AttackSpeed);
    let ticks = player.fighter.strength;
    if traits.min_charge > 0.0 && charge(ticks, CHARGE_LEAD, speed) < traits.min_charge {
        return false;
    }
    let mut arms = Arms::of(session, grip, &traits);
    let stroke = aim(session, &traits, &arms, target.entity_type).stroke();
    session.player.fighter.strength = 0;
    let Some(stroke) = stroke else {
        return false;
    };
    if stroke.sprint
        && play_sound_to_all(stream, framing, session, Noise::of_player(SPRINT_HIT)).await
    {
        return true;
    }
    arms.source.kind = stroke.kind;
    engage(session, target, stroke, arms);
    false
}

fn aim<'a>(
    session: &Session<'_>,
    traits: &CombatTraits,
    arms: &'a Arms,
    target: i32,
) -> Attack<'a> {
    let player = &session.player;
    let attributes = &player.fighter.attributes;
    let stance = survival::stance(session);
    let states = surroundings::loaded_states(session.world);
    let around = surroundings::survey(&stance, &states);
    let held = arms.grip.as_ref().map(|grip| grip.item.item);
    Attack {
        damage: attributes.value(Attribute::AttackDamage) as f32,
        charge: charge(
            player.fighter.strength,
            HALF_TICK,
            attributes.value(Attribute::AttackSpeed),
        ),
        kind: traits.damage_type,
        enchants: &arms.enchants,
        target,
        sprinting: player.survival.sprinting,
        on_ground: on_ground_flag(session.view.flags),
        hindered: around.climbing.is_some()
            || around.water != Immersion::Dry
            || player.fighter.effects.blindness,
        fall: player.survival.fall.distance(),
        movement: player.fighter.motion.known(),
        movement_speed: f64::from(attributes.value(Attribute::MovementSpeed) as f32),
        sweeps: held.is_some_and(is_sword),
        smashes: held.is_some_and(is_mace),
    }
}

fn engage(session: &mut Session<'_>, target: Target, stroke: Stroke, arms: Arms) {
    let attributes = &session.player.fighter.attributes;
    let knockback = attributes.value(Attribute::AttackKnockback) as f32 + arms.enchants.knockback();
    let shove = stroke.shove(knockback);
    let sweep_ratio = attributes.value(Attribute::SweepingRatio);
    let mut engagement = Engagement {
        awaited: Vec::new(),
        patience: PATIENCE,
        begun: false,
        stroke,
        arms,
        knocked_back: shove > 0.0,
        sweep_ratio,
        target,
        lost: 0.0,
    };
    let manner = Manner::Strike { shove };
    let ticket = launch(
        session,
        &engagement.arms,
        engagement.target.prey,
        stroke.total(),
        manner,
    );
    engagement.awaited.extend(ticket);
    session.player.fighter.engagements.current.push(engagement);
}

pub(crate) fn launch(
    session: &mut Session<'_>,
    arms: &Arms,
    target: Prey,
    amount: f32,
    manner: Manner,
) -> Option<u64> {
    let (_, sender) = session.registry.session_of(session.uuid)?;
    let ticket = session.player.fighter.engagements.ticket();
    let (x, y, z) = session.player.pos;
    let assault = Assault {
        author: Prey::Player(session.uuid),
        origin: [x, y, z],
        yaw: session.player.yaw,
        manner,
        breach: arms.enchants.breach(),
        disables_shield: arms.disables_shield,
        ignition: arms.enchants.ignition_ticks(),
        reply: Some(Reply { sender, ticket }),
        answered: AtomicBool::new(false),
    };
    deliver(&session.registry, arms, target, amount, assault);
    Some(ticket)
}

pub(crate) fn deliver(
    registry: &PlayerRegistry,
    arms: &Arms,
    target: Prey,
    amount: f32,
    assault: Assault,
) {
    match target {
        Prey::Player(uuid) => registry.assault(uuid, arms.source, amount, Arc::new(assault)),
        Prey::Creature(id) => registry
            .creatures
            .assault(registry, id, arms, amount, &assault),
    }
}

pub(crate) async fn settle(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    ticket: u64,
    verdict: Verdict,
) -> bool {
    let engagements = &mut session.player.fighter.engagements;
    if let Some(lunge) = engagements.take_lunge(ticket) {
        return spear::settle(stream, framing, session, lunge, verdict).await;
    }
    let Some(mut engagement) = engagements.take(ticket) else {
        return false;
    };
    if !engagement.begun {
        engagement.begun = true;
        engagement.lost = verdict.lost;
        if !verdict.accepted {
            return play_sound_to_all(stream, framing, session, Noise::of_player(REFUSED)).await;
        }
        if engagement.knocked_back {
            session.player.fighter.motion.brake();
            set_sprinting(session, false);
        }
        if engagement.stroke.sweeping {
            if play_sound_to_all(stream, framing, session, Noise::of_player(SWEEP)).await {
                return true;
            }
            sweep(session, &mut engagement);
        }
    }
    if engagement.awaited.is_empty() {
        return finish(stream, framing, session, engagement).await;
    }
    session.player.fighter.engagements.current.push(engagement);
    false
}

pub(crate) fn set_sprinting(session: &mut Session<'_>, sprinting: bool) {
    session.player.survival.sprinting = sprinting;
    session.player.fighter.attributes.sprint(sprinting);
    session.registry.apply_sprint(session.uuid, sprinting);
}

fn sweep(session: &mut Session<'_>, engagement: &mut Engagement) {
    let stroke = engagement.stroke;
    let (x, y, z) = session.player.pos;
    let struck = &engagement.target;
    let (ratio, arms) = (engagement.sweep_ratio, &engagement.arms);
    for target in brushed(&session.registry, session.uuid, [x, y, z], struck) {
        let amount = stroke.swept(ratio, &arms.enchants, target.entity_type);
        let ticket = launch(session, arms, target.prey, amount, Manner::Sweep);
        engagement.awaited.extend(ticket);
    }
}

pub(crate) fn brushed(
    registry: &PlayerRegistry,
    author: u128,
    from: [f64; 3],
    struck: &Target,
) -> Vec<Target> {
    let spared = [Prey::Player(author), struck.prey];
    let near = |target: &Target| distance_squared(target.feet, from) < SWEEP_RANGE;
    let mut others = registry.targets_within(&struck.bounds().inflate(SWEEP_AREA));
    others.retain(|target| !spared.contains(&target.prey) && !target.spectator && near(target));
    others
}

async fn finish(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    engagement: Engagement,
) -> bool {
    let stroke = engagement.stroke;
    if stroke.sweeping && burst(stream, framing, session, &sweep_arc(&session.player)).await {
        return true;
    }
    if let Some(sound) = stroke.sound()
        && play_sound_to_all(stream, framing, session, Noise::of_player(sound)).await
    {
        return true;
    }
    if stroke.critical && animate(stream, framing, session, ANIMATE_CRITICAL).await
        || stroke.bonus > 0.0 && animate(stream, framing, session, ANIMATE_MAGIC_CRITICAL).await
        || smash(stream, framing, session, &engagement).await
        || wear_weapon(stream, framing, session, engagement.arms.grip.as_ref()).await
    {
        return true;
    }
    let rules = rules(session);
    session.player.survival.vitals.exhaust(ATTACK_COST, rules);
    show_hearts(
        stream,
        framing,
        session,
        &engagement.target,
        engagement.lost,
    )
    .await
}

pub(crate) async fn show_hearts(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    target: &Target,
    lost: f32,
) -> bool {
    if lost <= FELT_DAMAGE {
        return false;
    }
    let count = (lost * 0.5) as i32;
    let hearts = ParticleBurst {
        particle: PARTICLE_DAMAGE_INDICATOR,
        pos: target.middle(),
        spread: [0.1, 0.0, 0.1],
        speed: 0.2,
        count,
    };
    burst(stream, framing, session, &hearts).await
}

async fn smash(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    engagement: &Engagement,
) -> bool {
    let Some(fall) = engagement.stroke.smash else {
        return false;
    };
    let target = &engagement.target;
    let motion = &mut session.player.fighter.motion;
    motion.velocity[1] = REBOUND;
    let rebound = set_entity_motion_payload(session.entity_id, motion.velocity);
    let boom = Noise::of_player(smash::sound(target.on_ground, fall));
    if send(stream, framing, play_cb::SET_ENTITY_MOTION, &rebound).await
        || play_sound_to_all(stream, framing, session, boom).await
    {
        return true;
    }
    session.player.survival.fall.stop();
    let [x, y, z] = target.feet;
    let struck = block_of((x, y - UNDERFOOT, z));
    let dust = level_event_payload(LEVEL_EVENT_SMASH, struck, SMASH_DUST, false);
    let watchers = session
        .registry
        .players_within((x, y, z), EVENT_RANGE, session.uuid);
    if !watchers.is_empty()
        && let Some(frame) = frame_arc(ids::LEVEL_EVENT, &dust)
    {
        push_frame(&watchers, &frame);
    }
    if send(stream, framing, ids::LEVEL_EVENT, &dust).await {
        return true;
    }
    heave(&session.registry, session.uuid, target, fall);
    false
}

pub(crate) fn heave(registry: &PlayerRegistry, author: u128, struck: &Target, fall: f64) {
    let wave = Wave::of(struck.feet, fall);
    let spared = [Prey::Player(author), struck.prey];
    for other in registry.targets_within(&struck.bounds().inflate(SMASH_AREA)) {
        if !spared.contains(&other.prey) && wave.push(other.feet, 0.0).is_some() {
            registry.shove(other.prey, wave);
        }
    }
}

pub(crate) async fn shoved(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    wave: Wave,
) -> bool {
    let player = &mut session.player;
    let hovers = player.mode == GameMode::Creative && player.flying;
    if hovers || player.mode == GameMode::Spectator || player.survival.vitals.is_dead() {
        return false;
    }
    let (x, y, z) = player.pos;
    let resistance = player
        .fighter
        .attributes
        .value(Attribute::KnockbackResistance);
    let Some(push) = wave.push([x, y, z], resistance) else {
        return false;
    };
    let motion = &mut player.fighter.motion;
    for (speed, extra) in motion.velocity.iter_mut().zip(push) {
        *speed += extra;
    }
    motion.pushed = true;
    let payload = set_entity_motion_payload(session.entity_id, motion.velocity);
    send(stream, framing, play_cb::SET_ENTITY_MOTION, &payload).await
}

fn sweep_arc(player: &PlayerState) -> ParticleBurst {
    let (x, y, z) = player.pos;
    let (dx, dz) = (-sine(player.yaw), cosine(player.yaw));
    ParticleBurst {
        particle: PARTICLE_SWEEP_ATTACK,
        pos: [x + dx, y + player.height() * 0.5, z + dz],
        spread: [dx as f32, 0.0, dz as f32],
        speed: 0.0,
        count: 0,
    }
}

pub(crate) async fn animate(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    action: u8,
) -> bool {
    let payload = animate_payload(session.entity_id, action);
    send_and_show(stream, framing, session, ids::ANIMATE, &payload).await
}

async fn burst(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    particles: &ParticleBurst,
) -> bool {
    let payload = level_particles_payload(particles);
    let [x, y, z] = particles.pos;
    let watchers = session
        .registry
        .players_within((x, y, z), PARTICLE_RANGE, session.uuid);
    if !watchers.is_empty()
        && let Some(frame) = frame_arc(ids::LEVEL_PARTICLES, &payload)
    {
        push_frame(&watchers, &frame);
    }
    send(stream, framing, ids::LEVEL_PARTICLES, &payload).await
}

pub(crate) async fn wear_weapon(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    grip: Option<&Grip>,
) -> bool {
    let Some(Grip { hand, index, item }) = grip else {
        return false;
    };
    let player = &mut session.player;
    let traits = combat_traits(item.item, &item.components);
    let (slot, case) = match hand {
        Hand::Main => (
            &mut player.inventory.slots[*index],
            index_to_menu_slot(*index),
        ),
        Hand::Off => (&mut player.menu.offhand, OFFHAND_CASE),
    };
    let kept = slot.as_ref().is_some_and(|now| now.item == item.item);
    let Some(weapon) = traits
        .weapon
        .filter(|_| kept && player.mode != GameMode::Creative)
    else {
        return false;
    };
    let worn = wear(slot, weapon.wear, &mut Luck(&mut session.rng));
    if worn == Worn::Untouched {
        return false;
    }
    player.fighter.scuff(case);
    if worn != Worn::Broken {
        return false;
    }
    let worn = hand.worn();
    if *hand == Hand::Off || *index == player.inventory.selected {
        player.fighter.attributes.strip(worn);
    }
    let snap = entity_event_payload(session.entity_id, worn.break_event());
    let id = packet_ids::clientbound::ENTITY_EVENT;
    send_and_show(stream, framing, session, id, &snap).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(z: f64) -> Aabb {
        Aabb {
            min: [-0.3, 0.0, z - 0.3],
            max: [0.3, 1.8, z + 0.3],
        }
    }

    #[test]
    fn portee_de_six_blocs() {
        let player = PlayerState::with_mode("Alice", GameMode::Survival);
        let reach = Reach::of(&player, &CombatTraits::default());
        let eye = [0.0, 1.62, 0.0];
        assert!(reach.covers(eye, &body(5.99 + 0.3)));
        assert!(!reach.covers(eye, &body(6.01 + 0.3)));
        assert!(reach.covers(eye, &body(0.0)));
    }

    #[test]
    fn portee_propre_a_l_objet() {
        let spear = item_id_of_name("minecraft:iron_spear").unwrap();
        let traits = combat_traits(spear, &verdigris_protocol::ItemComponents::EMPTY);
        let range = traits.range.unwrap();
        let player = PlayerState::with_mode("Alice", GameMode::Survival);
        let reach = Reach::of(&player, &traits);
        assert_eq!(reach.max, f64::from(range.max + range.margin) + 3.0);
        let creator = PlayerState::with_mode("Alice", GameMode::Creative);
        assert!(Reach::of(&creator, &traits).max > reach.max);
    }

    #[test]
    fn attente_bornee() {
        let mut engagements = Engagements::default();
        assert!(!engagements.is_waiting());
        assert_eq!((engagements.ticket(), engagements.ticket()), (1, 2));
        assert!(engagements.take(1).is_none());
        engagements.tick();
    }
}
