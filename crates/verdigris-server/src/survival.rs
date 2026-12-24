use std::sync::atomic::AtomicBool;

use verdigris_protocol::combat::{
    hurt_animation_payload, packet_ids::clientbound as combat_ids, player_combat_end_payload,
};
use verdigris_protocol::damage::{DamageEffects, TAG_IS_FALL, THORNS, damage_type, has_damage_tag};
use verdigris_protocol::survival::{
    DeathLocation, ENTITY_EVENT_DROWN_PARTICLES, LIVING_FLAG_USING_ITEM, SOUND_SOURCE_PLAYERS,
    SoundAt, damage_event_payload, entity_event_payload, packet_ids, set_health_payload,
    sound_payload,
};
use verdigris_protocol::{
    GameMode, SOUND_EVENT_REGISTRY, Serverbound, set_entity_data_payload,
    set_entity_motion_payload, static_registry_id,
};

use crate::assault::{Assault, Body, Manner, Reception, Verdict, receive};
use crate::attributes::Attribute;
use crate::brandish::{self, Raised};
use crate::condition::Condition;
use crate::death::{self, Losses};
use crate::dice::Luck;
use crate::eating::{self, Hand, Meal};
use crate::enchants::Enchants;
use crate::experience;
use crate::fall::{Fall, FallPlace, HARD_LANDING, Landing};
use crate::feud::Wound;
use crate::fighter::mark_worn;
use crate::guard::{Clang, Gear, Report, Shield, Threat};
use crate::melee::{Arms, deliver};
use crate::registry::{OutboundSender, PublicVitals};
use crate::surroundings::{self, Gait, Posture, Stance, Surroundings};
use crate::target::Prey;
use crate::teleport::next_rand;
use crate::tending;
use crate::transport::ClientStream as TcpStream;
use crate::vitals::{
    Attacker, BLOCK_COST, Blow, DamageSource, Env, Event, Gauges, Immersion, Movement, Rules,
    Vitals,
};
use crate::{
    Framing, PlayerView, Session, State, frame_arc, on_ground_flag, play_cb, push_frame,
    write_packet,
};

pub(crate) const SOUND_RANGE: f64 = 16.0;
const DEATH_SOUND: &str = "minecraft:entity.player.death";
const DISABLED_VOLUME: f32 = 0.8;
const THORNS_SOUND: &str = "minecraft:enchant.thorns.hit";

pub(crate) struct Survival {
    pub(crate) vitals: Vitals,
    pub(crate) fall: Fall,
    pub(crate) meal: Option<Meal>,
    pub(crate) raised: Option<Raised>,
    pub(crate) using_item: u8,
    posture: Posture,
    pub(crate) water: Immersion,
    swimming: bool,
    pub(crate) sprinting: bool,
    pub(crate) last_death: Option<DeathLocation>,
    respawned: bool,
    announced: bool,
    public: PublicVitals,
}

impl Survival {
    pub(crate) fn new() -> Self {
        Survival {
            vitals: Vitals::new(),
            fall: Fall::default(),
            meal: None,
            raised: None,
            using_item: 0,
            posture: Posture::default(),
            water: Immersion::Dry,
            swimming: false,
            sprinting: false,
            last_death: None,
            respawned: false,
            announced: false,
            public: PublicVitals::healthy(),
        }
    }

    pub(crate) fn resume(saved: &Condition) -> Self {
        Survival {
            vitals: Vitals::resume(saved),
            fall: Fall::resume(saved.fall_distance),
            last_death: saved.last_death.clone(),
            ..Survival::new()
        }
    }

    pub(crate) fn condition(&self) -> Condition {
        Condition {
            fall_distance: self.fall.distance(),
            last_death: self.last_death.clone(),
            ..self.vitals.condition()
        }
    }

    fn shown(&self) -> PublicVitals {
        PublicVitals {
            health: self.vitals.health(),
            air: self.vitals.air(),
            burning: self.vitals.is_burning(),
            using_item: self.using_item,
        }
    }

    pub(crate) fn introduce(&mut self) -> PublicVitals {
        self.public = self.shown();
        self.public
    }

    pub(crate) fn renew(&mut self) {
        self.vitals = Vitals::new();
        self.fall = Fall::default();
        self.meal = None;
        self.raised = None;
        self.using_item = 0;
        self.posture = Posture::default();
        self.swimming = false;
        self.sprinting = false;
        self.respawned = true;
        self.announced = true;
        self.public = PublicVitals::healthy();
    }

    pub(crate) fn is_using(&self) -> bool {
        self.meal.is_some() || self.raised.is_some()
    }

    pub(crate) fn let_go(&mut self) {
        self.meal = None;
        self.raised = None;
        self.using_item &= !LIVING_FLAG_USING_ITEM;
    }

    fn is_waiting(&self) -> bool {
        self.vitals.is_dead() || (self.respawned && self.vitals.is_loading())
    }
}

pub(crate) fn ignores(session: &Session<'_>, packet: &Serverbound) -> bool {
    session.player.survival.is_waiting()
        && matches!(
            packet,
            Serverbound::PlayMovePlayerPos(_)
                | Serverbound::PlayMovePlayerPosRot(_)
                | Serverbound::PlayMovePlayerRot(_)
                | Serverbound::PlayMovePlayerStatus(_)
                | Serverbound::PlayPlayerAbilities { .. }
                | Serverbound::PlayPlayerAction(_)
                | Serverbound::PlayPlayerCommand(_)
                | Serverbound::PlayPlayerInput(_)
                | Serverbound::PlayUseItemOn(_)
                | Serverbound::PlayUseItem(_)
                | Serverbound::PlaySetCreativeModeSlot(_)
                | Serverbound::PlayPickItemFromBlock(_)
                | Serverbound::PlayPunch
                | Serverbound::PlayAttack { .. }
                | Serverbound::ContainerClick(_)
                | Serverbound::PlaceRecipe(_)
        )
}

pub(crate) struct Step {
    from: [f64; 3],
    was_on_ground: bool,
}

impl Step {
    pub(crate) fn from_view(view: &PlayerView) -> Self {
        Step {
            from: [view.x, view.y, view.z],
            was_on_ground: on_ground_flag(view.flags),
        }
    }

    fn to_view(&self, view: &PlayerView, sprinting: bool) -> Option<Movement> {
        let delta = [
            view.x - self.from[0],
            view.y - self.from[1],
            view.z - self.from[2],
        ];
        delta
            .iter()
            .all(|value| value.is_finite())
            .then_some(Movement {
                delta,
                was_on_ground: self.was_on_ground,
                on_ground: on_ground_flag(view.flags),
                sprinting,
                water: Immersion::Dry,
            })
    }
}

pub(crate) async fn moved(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    step: &Step,
) -> bool {
    let Some(mut movement) = step.to_view(&session.view, session.player.survival.sprinting) else {
        return false;
    };
    let motion = &mut session.player.fighter.motion;
    motion.walk(movement.delta);
    session.registry.update_drift(session.uuid, motion.known());
    let stance = stance(session);
    if !(surroundings::is_reachable(step.from) && stance.is_reachable()) {
        session.player.survival.fall.stop();
        return false;
    }
    if movement.delta != [0.0; 3] {
        let states = surroundings::loaded_states(session.world);
        movement.water = surroundings::immersion(&stance, &states);
    }
    let rules = rules(session);
    session.player.survival.vitals.moved(&movement, rules);
    if movement.is_jump() {
        let yaw = session.player.yaw;
        session.player.fighter.motion.jump(yaw, movement.sprinting);
    }
    match fallen(session, &stance, step.from, &movement) {
        Some((distance, ground)) => land(stream, framing, session, distance, ground).await,
        None => false,
    }
}

pub(crate) fn stance(session: &Session<'_>) -> Stance {
    let (x, y, z) = session.player.pos;
    Stance {
        feet: [x, y, z],
        posture: session.player.survival.posture,
    }
}

fn fallen(
    session: &mut Session<'_>,
    stance: &Stance,
    from: [f64; 3],
    movement: &Movement,
) -> Option<(f64, Landing)> {
    let fall = &mut session.player.survival.fall;
    let dy = movement.delta[1];
    if dy >= 0.0 && fall.distance() == 0.0 {
        if movement.on_ground {
            fall.rest();
        }
        return None;
    }
    if movement.water != Immersion::Dry {
        fall.stop();
        return None;
    }
    let states = surroundings::loaded_states(session.world);
    if let Some(soft) = surroundings::crossed(from, stance.feet, &states) {
        match FallPlace::climbable(soft) {
            Some(place) => fall.hold(place),
            None => fall.stop(),
        }
    }
    let distance = fall.moved(dy, movement.on_ground)?;
    let (cell, ground) = surroundings::ground_cell(stance, &states);
    if stance.tramples() && !session.player.survival.vitals.is_dead() {
        tending::landed(&session.registry, cell, ground, distance);
    }
    Some((distance, Landing::on(ground)))
}

async fn land(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    distance: f64,
    ground: Landing,
) -> bool {
    session.player.survival.fall.land(distance);
    let amount = ground.damage(distance);
    let felt = amount > 0.0 && !rules(session).invulnerable();
    if !felt {
        return false;
    }
    play_sound_to_others(session, landing_noise(amount));
    let source = DamageSource::environment(ground.kind);
    hurt(stream, framing, session, &source, amount as f32).await
}

fn tire_from_mining(session: &mut Session<'_>) {
    let rules = rules(session);
    for _ in 0..session.player.digging.take_mined() {
        session.player.survival.vitals.exhaust(BLOCK_COST, rules);
    }
}

pub(crate) struct Noise<'a> {
    pub(crate) event: &'a str,
    pub(crate) source: i32,
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

impl<'a> Noise<'a> {
    pub(crate) fn of_player(event: &'a str) -> Self {
        Noise {
            event,
            source: SOUND_SOURCE_PLAYERS,
            volume: 1.0,
            pitch: 1.0,
        }
    }
}

fn hurt_noise(effects: DamageEffects, died: bool) -> Noise<'static> {
    Noise::of_player(if died {
        DEATH_SOUND
    } else {
        effects.hurt_sound()
    })
}

fn landing_noise(amount: f64) -> Noise<'static> {
    Noise::of_player(if amount > HARD_LANDING {
        "minecraft:entity.player.big_fall"
    } else {
        "minecraft:entity.player.small_fall"
    })
}

pub(crate) fn rules(session: &Session<'_>) -> Rules {
    Rules {
        mode: session.player.mode,
        difficulty: session.registry.difficulty().value,
        set: session.registry.rules.all(),
    }
}

pub(crate) fn random_unit(rng: &mut u64) -> f32 {
    (next_rand(rng) >> 40) as f32 / (1u32 << 24) as f32
}

pub(crate) fn play_sound_to_others(session: &mut Session<'_>, noise: Noise<'_>) {
    let listeners = neighbours(session);
    if listeners.is_empty() {
        return;
    }
    if let Some(sound) = sound_of(session, noise)
        && let Some(frame) = frame_arc(packet_ids::clientbound::SOUND, &sound)
    {
        push_frame(&listeners, &frame);
    }
}

pub(crate) async fn play_sound_to_all(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    noise: Noise<'_>,
) -> bool {
    let Some(sound) = sound_of(session, noise) else {
        return false;
    };
    let id = packet_ids::clientbound::SOUND;
    if let Some(frame) = frame_arc(id, &sound) {
        push_frame(&neighbours(session), &frame);
    }
    send(stream, framing, id, &sound).await
}

pub(crate) fn sound_of(session: &mut Session<'_>, noise: Noise<'_>) -> Option<Vec<u8>> {
    let event_id = static_registry_id(SOUND_EVENT_REGISTRY, noise.event)?;
    let (x, y, z) = session.player.pos;
    let sound = SoundAt {
        event_id,
        source: noise.source,
        pos: [x, y, z],
        volume: noise.volume,
        pitch: noise.pitch,
        seed: next_rand(&mut session.rng) as i64,
    };
    Some(sound_payload(&sound))
}

pub(crate) fn neighbours(session: &Session<'_>) -> Vec<OutboundSender> {
    session
        .registry
        .players_within(session.player.pos, SOUND_RANGE, session.uuid)
}

pub(crate) async fn send(
    stream: &mut TcpStream,
    framing: &Framing,
    id: i32,
    payload: &[u8],
) -> bool {
    write_packet(stream, framing, State::Play, id, payload)
        .await
        .is_err()
}

pub(crate) async fn send_and_show(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    id: i32,
    payload: &[u8],
) -> bool {
    show(session, id, payload);
    send(stream, framing, id, payload).await
}

pub(crate) fn show(session: &Session<'_>, id: i32, payload: &[u8]) {
    let observers = session.registry.observers_of(session.uuid);
    if !observers.is_empty()
        && let Some(frame) = frame_arc(id, payload)
    {
        push_frame(&observers, &frame);
    }
}

pub(crate) async fn send_to_all(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    id: i32,
    payload: &[u8],
) -> bool {
    if let Some(frame) = frame_arc(id, payload) {
        for handle in session.registry.players() {
            if handle.uuid != session.uuid {
                push_frame(&[handle.sender], &frame);
            }
        }
    }
    send(stream, framing, id, payload).await
}

pub(crate) async fn tick(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    tire_from_mining(session);
    if !session.player.survival.announced {
        session.player.survival.announced = true;
        if announce(stream, framing, session).await {
            return true;
        }
    }
    if eating::advance(stream, framing, session).await
        || brandish::advance(stream, framing, session).await
    {
        return true;
    }
    let stance = stance(session);
    let sneaking = session.player.sneaking;
    let careless = on_ground_flag(session.view.flags) && !sneaking && stance.is_reachable();
    let (around, hot_floor) = {
        let states = surroundings::loaded_states(session.world);
        let below = careless.then(|| surroundings::ground(&stance, &states));
        let around = surroundings::survey(&stance, &states);
        let survival = &mut session.player.survival;
        let mut gait = Gait {
            sneaking,
            flying: session.player.flying,
            swimming: survival.swimming,
        };
        gait.swimming = gait.swims(survival.sprinting, survival.water, around.water);
        survival.swimming = gait.swimming;
        survival.water = around.water;
        survival.posture = stance.settle(gait, &states);
        (around, below.is_some_and(surroundings::is_hot_floor))
    };
    let posture = session.player.survival.posture;
    if posture != stance.posture {
        session.registry.set_posture(session.uuid, posture);
    }
    settle(
        &mut session.player.survival.fall,
        &around,
        session.player.flying,
    );
    if let Some(duration) = session.player.fighter.feud.tick()
        && send_combat_end(stream, framing, duration).await
    {
        return true;
    }
    let env = Env {
        y: stance.feet[1],
        submerged: around.water == Immersion::Submerged,
        stifled: around.stifled && session.player.mode != GameMode::Spectator,
        wet: around.water != Immersion::Dry,
        lava: around.lava,
        flames: around.flames,
        embers: around.embers,
        hot_floor,
        flare: random_unit(&mut session.rng) < 0.5,
    };
    let rules = rules(session);
    let mut events = Vec::new();
    let ((), report) = guarded(session, Threat::default(), |vitals, gear, _| {
        vitals.advance(&env, rules, gear, &mut events);
    });
    let fatal = |event: &Event| matches!(event, Event::Struck { blow, .. } if blow.died);
    let after = Aftermath {
        losses: settle_if(session, events.iter().any(fatal)),
        ..Aftermath::default()
    };
    if show_wear(stream, framing, session, &report).await {
        return true;
    }
    for event in events {
        let closed = match event {
            Event::Struck { source, blow } => {
                show_blow(stream, framing, session, &source, blow, &after).await
            }
            Event::Sizzle => {
                let pitch = 2.0 + random_unit(&mut session.rng) * 0.4;
                let noise = Noise {
                    volume: 0.4,
                    pitch,
                    ..Noise::of_player("minecraft:entity.generic.burn")
                };
                play_sound_to_all(stream, framing, session, noise).await
            }
            Event::Extinguished => {
                let spread = random_unit(&mut session.rng) - random_unit(&mut session.rng);
                let noise = Noise {
                    volume: 0.7,
                    pitch: 1.6 + spread * 0.4,
                    ..Noise::of_player("minecraft:entity.generic.extinguish_fire")
                };
                play_sound_to_all(stream, framing, session, noise).await
            }
            Event::Bubbles => {
                let id = packet_ids::clientbound::ENTITY_EVENT;
                let bubbles = entity_event_payload(session.entity_id, ENTITY_EVENT_DROWN_PARTICLES);
                send_and_show(stream, framing, session, id, &bubbles).await
            }
            Event::Vanished => death::vanish(stream, framing, session).await,
        };
        if closed {
            return true;
        }
    }
    publish(stream, framing, session).await
}

pub(crate) async fn send_combat_end(
    stream: &mut TcpStream,
    framing: &Framing,
    duration: i32,
) -> bool {
    let payload = player_combat_end_payload(duration);
    send(stream, framing, combat_ids::PLAYER_COMBAT_END, &payload).await
}

fn settle(fall: &mut Fall, around: &Surroundings, flying: bool) {
    if let Some(place) = around.climbing {
        fall.hold(place);
    }
    if around.water != Immersion::Dry || around.slowed || flying {
        fall.stop();
    }
    if around.lava {
        fall.halve();
    }
}

pub(crate) async fn hurt(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    amount: f32,
) -> bool {
    let rules = rules(session);
    let threat = Threat {
        origin: source.position,
        ..Threat::default()
    };
    let (blow, report) = guarded(session, threat, |vitals, gear, _| {
        vitals.suffer(source, amount, rules, gear)
    });
    let after = Aftermath {
        tilt: None,
        clang: report.clang.clone(),
        losses: settle_if(session, blow.is_some_and(|blow| blow.died)),
    };
    if show_wear(stream, framing, session, &report).await {
        return true;
    }
    match blow {
        Some(blow) => show_blow(stream, framing, session, source, blow, &after).await,
        None => false,
    }
}

#[derive(Debug, Default)]
struct Aftermath {
    tilt: Option<f32>,
    clang: Option<Clang>,
    losses: Losses,
}

fn settle_if(session: &mut Session<'_>, died: bool) -> Losses {
    if died {
        death::settle(session)
    } else {
        Losses::new()
    }
}

pub(crate) async fn withstand(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    amount: f32,
    assault: &Assault,
) -> bool {
    let rules = rules(session);
    let by_player = source.cause.is_some_and(|attacker| attacker.is_player);
    if by_player && !session.registry.pvp() {
        assault.answer(Verdict::default());
        return false;
    }
    let (reception, report) = guarded(session, assault.threat(), |vitals, gear, body| {
        receive(vitals, gear, body, source, amount, assault, rules)
    });
    let after = Aftermath {
        tilt: reception.tilt,
        clang: report.clang.clone(),
        losses: settle_if(session, reception.blow.is_some_and(|blow| blow.died)),
    };
    if show_wear(stream, framing, session, &report).await
        || show_reception(stream, framing, session, source, &reception, &after).await
    {
        return true;
    }
    if assault.manner == Manner::Thorns {
        let felt = reception.blow.is_some_and(|blow| blow.full);
        let noise = Noise::of_player(THORNS_SOUND);
        return felt && play_sound_to_all(stream, framing, session, noise).await;
    }
    assault.answer(reception.verdict);
    if !reception.verdict.accepted {
        return false;
    }
    let burning = session
        .player
        .fighter
        .attributes
        .value(Attribute::BurningTime);
    let ticks = (f64::from(assault.ignition) * burning).ceil() as i32;
    session.player.survival.vitals.ignite(ticks);
    prick(stream, framing, session, assault).await
}

async fn show_reception(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    reception: &Reception,
    after: &Aftermath,
) -> bool {
    let motion = &mut session.player.fighter.motion;
    motion.bumped |= reception.bumped;
    motion.pushed |= reception.pushed;
    if let Some(blow) = reception.blow
        && show_blow(stream, framing, session, source, blow, after).await
    {
        return true;
    }
    let Some(velocity) = reception.thrown else {
        return false;
    };
    let payload = set_entity_motion_payload(session.entity_id, velocity);
    send(stream, framing, play_cb::SET_ENTITY_MOTION, &payload).await
}

async fn prick(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    assault: &Assault,
) -> bool {
    let (pains, report) = guarded(session, Threat::default(), |_, gear, _| gear.prick());
    let arms = Arms {
        source: DamageSource {
            kind: THORNS,
            cause: Some(Attacker {
                entity_id: session.entity_id,
                is_player: true,
            }),
            direct: Some(session.entity_id),
            position: None,
        },
        enchants: Enchants::default(),
        disables_shield: 0.0,
        grip: None,
    };
    for amount in pains {
        let (x, y, z) = session.player.pos;
        let thorns = Assault {
            author: Prey::Player(session.uuid),
            origin: [x, y, z],
            yaw: session.player.yaw,
            manner: Manner::Thorns,
            breach: 0.0,
            disables_shield: 0.0,
            ignition: 0,
            reply: None,
            answered: AtomicBool::new(false),
        };
        deliver(&session.registry, &arms, assault.author, amount, thorns);
    }
    show_wear(stream, framing, session, &report).await
}

fn guarded<R>(
    session: &mut Session<'_>,
    threat: Threat,
    act: impl FnOnce(&mut Vitals, &mut Gear<'_>, &mut Body<'_>) -> R,
) -> (R, Report) {
    let player = &mut session.player;
    let (x, y, z) = player.pos;
    let mut body = Body {
        velocity: &mut player.fighter.motion.velocity,
        on_ground: on_ground_flag(session.view.flags),
        keeps_push: false,
        dice: &mut Luck(&mut player.fighter.own_rng),
    };
    let shield = player.survival.raised.map(|raised| Shield {
        item: match raised.hand {
            Hand::Main => &mut player.inventory.slots[player.inventory.selected],
            Hand::Off => &mut player.menu.offhand,
        },
        place: raised.hand.worn(),
        ticks: raised.ticks,
    });
    let mut gear = Gear {
        pieces: &mut player.menu.armor,
        attributes: &mut player.fighter.attributes,
        effects: player.fighter.effects,
        shield,
        threat,
        feet: [x, y, z],
        facing: player.yaw,
        blocked_with: None,
        wears_out: player.mode != GameMode::Creative,
        dice: &mut Luck(&mut session.rng),
        report: Report::default(),
    };
    let outcome = act(&mut player.survival.vitals, &mut gear, &mut body);
    (outcome, gear.report)
}

async fn show_wear(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    report: &Report,
) -> bool {
    mark_worn(&mut session.player, &report.changed);
    for worn in &report.broken {
        let id = packet_ids::clientbound::ENTITY_EVENT;
        let snap = entity_event_payload(session.entity_id, worn.break_event());
        if send_and_show(stream, framing, session, id, &snap).await {
            return true;
        }
    }
    let Some((ticks, clang)) = &report.disabled else {
        return false;
    };
    brandish::disable(stream, framing, session, *ticks).await
        || ring(stream, framing, session, clang, DISABLED_VOLUME).await
}

async fn ring(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    clang: &Clang,
    volume: f32,
) -> bool {
    let Some(sound) = &clang.sound else {
        return false;
    };
    let noise = Noise {
        volume,
        pitch: clang.pitch,
        ..Noise::of_player(sound)
    };
    play_sound_to_all(stream, framing, session, noise).await
}

async fn show_blow(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    blow: Blow,
    after: &Aftermath,
) -> bool {
    if remember(session, source, blow)
        && send(stream, framing, combat_ids::PLAYER_COMBAT_ENTER, &[]).await
    {
        return true;
    }
    if blow.full {
        let closed = match &after.clang {
            Some(clang) => ring(stream, framing, session, clang, 1.0).await,
            None => show_wound(stream, framing, session, source, after.tilt).await,
        };
        if closed {
            return true;
        }
        let kind = damage_type(source.kind);
        let effects = kind.map_or(DamageEffects::Hurt, |kind| kind.effects);
        play_sound_to_others(session, hurt_noise(effects, blow.died));
    }
    blow.died && death::die(stream, framing, session, source, &after.losses).await
}

fn remember(session: &mut Session<'_>, source: &DamageSource, blow: Blow) -> bool {
    let registry = &session.registry;
    let foe = source.cause.and_then(|author| match author.is_player {
        true => registry.foe(author.entity_id),
        false => registry.creatures.foe(author.entity_id),
    });
    let player = &mut session.player;
    let feud = &mut player.fighter.feud;
    if let Some(foe) = &foe {
        feud.blame(foe.clone());
    }
    let missile = || registry.arrows.foe(source.culprit()?);
    let fallen = has_damage_tag(source.kind, TAG_IS_FALL);
    let fall = player.survival.fall.accident().filter(|_| fallen);
    let wound = Wound {
        kind: source.kind,
        foe: foe.or_else(missile),
        fall,
    };
    blow.wounded && feud.record(wound)
}

async fn show_wound(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    tilt: Option<f32>,
) -> bool {
    let payload = damage_event_payload(
        session.entity_id,
        source.kind,
        source.culprit(),
        source.direct,
        source.position,
    );
    let id = packet_ids::clientbound::DAMAGE_EVENT;
    if send_and_show(stream, framing, session, id, &payload).await {
        return true;
    }
    if let Some(yaw) = tilt {
        let shake = hurt_animation_payload(session.entity_id, yaw);
        if send(stream, framing, combat_ids::HURT_ANIMATION, &shake).await {
            return true;
        }
    }
    false
}

async fn announce(stream: &mut TcpStream, framing: &Framing, session: &mut Session<'_>) -> bool {
    let bar = experience::bar_payload(session);
    let entries = session.player.survival.public.entries();
    let data = set_entity_data_payload(session.entity_id, &entries);
    send(stream, framing, play_cb::SET_ENTITY_DATA, &data).await
        || send_gauges(stream, framing, session).await
        || send(
            stream,
            framing,
            packet_ids::clientbound::SET_EXPERIENCE,
            &bar,
        )
        .await
}

pub(crate) async fn send_gauges(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let Some(gauges) = session.player.survival.vitals.take_gauges() else {
        return false;
    };
    let Gauges {
        health,
        food,
        saturation,
    } = gauges;
    send(
        stream,
        framing,
        packet_ids::clientbound::SET_HEALTH,
        &set_health_payload(health, food, saturation),
    )
    .await
}

async fn publish(stream: &mut TcpStream, framing: &Framing, session: &mut Session<'_>) -> bool {
    send_gauges(stream, framing, session).await || publish_data(stream, framing, session).await
}

pub(crate) async fn publish_data(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let public = session.player.survival.shown();
    if session.player.survival.public == public {
        return false;
    }
    session.player.survival.public = public;
    let Some((payload, observers)) = session.registry.publish_vitals(session.uuid, public) else {
        return false;
    };
    if let Some(frame) = frame_arc(play_cb::SET_ENTITY_DATA, &payload) {
        push_frame(&observers, &frame);
    }
    send(stream, framing, play_cb::SET_ENTITY_DATA, &payload).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::RuleSet;

    #[test]
    fn attente_seulement_apres_la_mort_ou_la_reapparition() {
        let mut survival = Survival::new();
        assert!(survival.vitals.is_loading() && !survival.is_waiting());
        survival.renew();
        assert!(survival.is_waiting());
        survival.vitals.finish_loading();
        assert!(!survival.is_waiting());
    }

    #[test]
    fn etat_repris_puis_rendu_a_l_identique() {
        let saved = Condition {
            health: 9.5,
            food: 7,
            saturation: 0.0,
            exhaustion: 1.3,
            food_timer: 4,
            air: 120,
            fire: 60,
            fall_distance: 3.5,
            death_time: 0,
            last_death: Some(DeathLocation {
                dimension: "minecraft:overworld".to_owned(),
                pos: verdigris_protocol::BlockPos { x: 1, y: 2, z: 3 },
            }),
        };
        let mut survival = Survival::resume(&saved);
        assert_eq!(survival.condition(), saved);
        let shown = survival.introduce();
        assert_eq!((shown.health, shown.air, shown.burning), (9.5, 120, true));
        let indices: Vec<u8> = shown.entries().iter().map(|entry| entry.0).collect();
        assert_eq!(indices, [0, 1, 9]);
        assert_eq!(PublicVitals::healthy().entries().len(), 1);
    }

    #[test]
    fn mort_reprise_disparait_au_premier_tick() {
        let rules = Rules {
            mode: GameMode::Survival,
            difficulty: Default::default(),
            set: RuleSet::default(),
        };
        for (death_time, ticks) in [(5, 15), (22, 1), (32_000, 1)] {
            let mut survival = Survival::resume(&Condition {
                health: 0.0,
                death_time,
                ..Condition::default()
            });
            assert!(survival.is_waiting());
            assert_eq!(survival.introduce().health, 0.0);
            let mut events = Vec::new();
            for _ in 1..ticks {
                survival.vitals.tick(&Env::default(), rules, &mut events);
            }
            assert_eq!(events, []);
            survival.vitals.tick(&Env::default(), rules, &mut events);
            assert_eq!(events, [Event::Vanished], "{death_time}");
        }
        let alive = Condition {
            death_time: 22,
            ..Condition::default()
        };
        assert_eq!(Survival::resume(&alive).condition().death_time, 0);
    }

    #[test]
    fn bruit_de_chute_selon_les_degats() {
        assert_eq!(
            landing_noise(4.0).event,
            "minecraft:entity.player.small_fall"
        );
        assert_eq!(landing_noise(5.0).event, "minecraft:entity.player.big_fall");
    }

    #[test]
    fn chute_annulee_par_le_milieu() {
        let after = |around: Surroundings, flying: bool| {
            let mut fall = Fall::default();
            fall.moved(-8.0, false);
            settle(&mut fall, &around, flying);
            fall.distance()
        };
        let dry = Surroundings::default();
        assert_eq!(after(dry, false), 8.0);
        assert_eq!(after(dry, true), 0.0);
        let water = Surroundings {
            water: Immersion::Wading,
            ..dry
        };
        let web = Surroundings {
            slowed: true,
            ..dry
        };
        let ladder = Surroundings {
            climbing: Some(FallPlace::Ladder),
            ..dry
        };
        for around in [water, web, ladder] {
            assert_eq!(after(around, false), 0.0);
        }
        let lava = Surroundings { lava: true, ..dry };
        assert_eq!(after(lava, false), 4.0);
    }

    #[test]
    fn son_de_mort_au_dernier_coup() {
        let noise = hurt_noise(DamageEffects::Burning, false);
        assert_eq!(noise.event, "minecraft:entity.player.hurt_on_fire");
        let noise = hurt_noise(DamageEffects::Burning, true);
        assert_eq!(noise.event, DEATH_SOUND);
        assert_eq!((noise.volume, noise.pitch), (1.0, 1.0));
    }
}
