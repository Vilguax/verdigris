use tokio::net::TcpStream;
use tokio::time::{Duration, Instant};

use verdigris_protocol::damage::{DamageEffects, damage_type};
use verdigris_protocol::survival::{
    DATA_INDEX_HEALTH, DeathLocation, ENTITY_EVENT_DROWN_PARTICLES, LIVING_FLAG_USING_ITEM,
    SOUND_SOURCE_PLAYERS, SoundAt, damage_event_payload, entity_event_payload, packet_ids,
    set_experience_payload, set_health_payload, sound_payload,
};
use verdigris_protocol::{
    EntityDataValue, GameMode, SOUND_EVENT_REGISTRY, Serverbound, set_entity_data_payload,
    static_registry_id,
};

use crate::death;
use crate::eating::{self, Meal};
use crate::fall::{Fall, FallPlace, HARD_LANDING, Landing};
use crate::registry::{OutboundSender, PublicVitals};
use crate::surroundings::{self, Posture, Stance, Surroundings};
use crate::teleport::next_rand;
use crate::vitals::{
    BLOCK_COST, Blow, DamageSource, Env, Event, Gauges, Immersion, Movement, Rules, Vitals,
};
use crate::{
    Framing, PlayerView, Session, State, frame_arc, on_ground_flag, play_cb, push_frame,
    write_packet,
};

const TICK: Duration = Duration::from_millis(50);
const MAX_CATCH_UP_TICKS: u32 = 20;
const SOUND_RANGE: f64 = 16.0;
const DEATH_SOUND: &str = "minecraft:entity.player.death";

pub(crate) struct Survival {
    pub(crate) vitals: Vitals,
    pub(crate) fall: Fall,
    pub(crate) meal: Option<Meal>,
    pub(crate) using_item: u8,
    posture: Posture,
    pub(crate) sprinting: bool,
    pub(crate) last_death: Option<DeathLocation>,
    respawned: bool,
    next_tick: Instant,
    announced: bool,
    public: PublicVitals,
}

impl Survival {
    pub(crate) fn new() -> Self {
        Survival {
            vitals: Vitals::new(),
            fall: Fall::default(),
            meal: None,
            using_item: 0,
            posture: Posture::default(),
            sprinting: false,
            last_death: None,
            respawned: false,
            next_tick: Instant::now() + TICK,
            announced: false,
            public: PublicVitals::healthy(),
        }
    }

    pub(crate) fn renew(&mut self) {
        self.vitals = Vitals::new();
        self.fall = Fall::default();
        self.meal = None;
        self.using_item = 0;
        self.posture = Posture::default();
        self.sprinting = false;
        self.respawned = true;
        self.announced = true;
        self.public = PublicVitals::healthy();
    }

    pub(crate) fn drop_meal(&mut self) {
        self.meal = None;
        self.using_item &= !LIVING_FLAG_USING_ITEM;
    }

    fn is_waiting(&self) -> bool {
        self.vitals.is_dead() || (self.respawned && self.vitals.is_loading())
    }

    fn due_ticks(&mut self, now: Instant) -> u32 {
        let mut due = 0;
        while self.next_tick <= now {
            if due == MAX_CATCH_UP_TICKS {
                self.next_tick = now + TICK;
                break;
            }
            self.next_tick += TICK;
            due += 1;
        }
        due
    }
}

pub(crate) fn ignores(session: &Session<'_>, packet: &Serverbound) -> bool {
    session.survival.is_waiting()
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
                | Serverbound::ContainerClick(_)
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
    let Some(mut movement) = step.to_view(&session.view, session.survival.sprinting) else {
        return false;
    };
    let stance = stance(session);
    if !(surroundings::is_reachable(step.from) && stance.is_reachable()) {
        session.survival.fall.stop();
        return false;
    }
    if movement.delta != [0.0; 3] {
        let states = surroundings::loaded_states(session.world);
        movement.water = surroundings::immersion(&stance, &states);
    }
    let rules = rules(session);
    session.survival.vitals.moved(&movement, rules);
    match fallen(session, &stance, step.from, &movement) {
        Some((distance, ground)) => land(stream, framing, session, distance, ground).await,
        None => false,
    }
}

fn stance(session: &Session<'_>) -> Stance {
    let (x, y, z) = session.player.pos;
    Stance {
        feet: [x, y, z],
        posture: session.survival.posture,
    }
}

fn fallen(
    session: &mut Session<'_>,
    stance: &Stance,
    from: [f64; 3],
    movement: &Movement,
) -> Option<(f64, Landing)> {
    let fall = &mut session.survival.fall;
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
    let ground = surroundings::ground(stance, &states);
    Some((distance, Landing::on(ground)))
}

async fn land(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    distance: f64,
    ground: Landing,
) -> bool {
    session.survival.fall.land(distance);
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
        session.survival.vitals.exhaust(BLOCK_COST, rules);
    }
}

pub(crate) struct Noise {
    pub(crate) event: &'static str,
    pub(crate) source: i32,
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

impl Noise {
    pub(crate) fn of_player(event: &'static str) -> Self {
        Noise {
            event,
            source: SOUND_SOURCE_PLAYERS,
            volume: 1.0,
            pitch: 1.0,
        }
    }
}

fn hurt_noise(effects: DamageEffects, died: bool) -> Noise {
    Noise::of_player(if died {
        DEATH_SOUND
    } else {
        effects.hurt_sound()
    })
}

fn landing_noise(amount: f64) -> Noise {
    Noise::of_player(if amount > HARD_LANDING {
        "minecraft:entity.player.big_fall"
    } else {
        "minecraft:entity.player.small_fall"
    })
}

fn rules(session: &Session<'_>) -> Rules {
    Rules {
        mode: session.player.mode,
        difficulty: session.registry.difficulty().value,
    }
}

pub(crate) fn random_unit(rng: &mut u64) -> f32 {
    (next_rand(rng) >> 40) as f32 / (1u32 << 24) as f32
}

pub(crate) fn play_sound_to_others(session: &mut Session<'_>, noise: Noise) {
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
    noise: Noise,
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

fn sound_of(session: &mut Session<'_>, noise: Noise) -> Option<Vec<u8>> {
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

fn neighbours(session: &Session<'_>) -> Vec<OutboundSender> {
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
    let observers = session.registry.observers_of(session.uuid);
    if !observers.is_empty()
        && let Some(frame) = frame_arc(id, payload)
    {
        push_frame(&observers, &frame);
    }
    send(stream, framing, id, payload).await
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

pub(crate) async fn advance(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    tire_from_mining(session);
    for _ in 0..session.survival.due_ticks(Instant::now()) {
        if tick(stream, framing, session).await {
            return true;
        }
    }
    false
}

async fn tick(stream: &mut TcpStream, framing: &Framing, session: &mut Session<'_>) -> bool {
    if !session.survival.announced {
        session.survival.announced = true;
        if announce(stream, framing, session).await {
            return true;
        }
    }
    if eating::advance(stream, framing, session).await {
        return true;
    }
    let stance = stance(session);
    let sneaking = session.player.sneaking;
    let careless = on_ground_flag(session.view.flags) && !sneaking && stance.is_reachable();
    let (around, hot_floor) = {
        let states = surroundings::loaded_states(session.world);
        session.survival.posture = stance.settle(sneaking, &states);
        let below = careless.then(|| surroundings::ground(&stance, &states));
        (
            surroundings::survey(&stance, &states),
            below.is_some_and(surroundings::is_hot_floor),
        )
    };
    settle(&mut session.survival.fall, &around, session.player.flying);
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
    session.survival.vitals.tick(&env, rules, &mut events);
    for event in events {
        let closed = match event {
            Event::Struck { source, blow } => {
                show_blow(stream, framing, session, &source, blow).await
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
    match session.survival.vitals.hurt(source, amount, rules) {
        Some(blow) => show_blow(stream, framing, session, source, blow).await,
        None => false,
    }
}

async fn show_blow(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    blow: Blow,
) -> bool {
    if blow.full && show_full_blow(stream, framing, session, source, blow.died).await {
        return true;
    }
    blow.died && death::die(stream, framing, session, source).await
}

async fn show_full_blow(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    died: bool,
) -> bool {
    let payload = damage_event_payload(
        session.entity_id,
        source.kind,
        source.cause.map(|attacker| attacker.entity_id),
        source.direct,
        source.position,
    );
    let id = packet_ids::clientbound::DAMAGE_EVENT;
    if send_and_show(stream, framing, session, id, &payload).await {
        return true;
    }
    let effects = damage_type(source.kind).map_or(DamageEffects::Hurt, |kind| kind.effects);
    play_sound_to_others(session, hurt_noise(effects, died));
    false
}

async fn announce(stream: &mut TcpStream, framing: &Framing, session: &mut Session<'_>) -> bool {
    let health = session.survival.vitals.health();
    let data = set_entity_data_payload(
        session.entity_id,
        &[(DATA_INDEX_HEALTH, EntityDataValue::Float(health))],
    );
    send(stream, framing, play_cb::SET_ENTITY_DATA, &data).await
        || send_gauges(stream, framing, session).await
        || send(
            stream,
            framing,
            packet_ids::clientbound::SET_EXPERIENCE,
            &set_experience_payload(0.0, 0, 0),
        )
        .await
}

pub(crate) async fn send_gauges(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let Some(gauges) = session.survival.vitals.take_gauges() else {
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
    let public = PublicVitals {
        health: session.survival.vitals.health(),
        air: session.survival.vitals.air(),
        burning: session.survival.vitals.is_burning(),
        using_item: session.survival.using_item,
    };
    if session.survival.public == public {
        return false;
    }
    session.survival.public = public;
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

    #[test]
    fn horloge_rattrape_et_plafonne() {
        let mut survival = Survival::new();
        let start = survival.next_tick;
        assert_eq!(survival.due_ticks(start - Duration::from_millis(1)), 0);
        assert_eq!(survival.due_ticks(start), 1);
        assert_eq!(survival.due_ticks(start + Duration::from_millis(49)), 0);
        assert_eq!(survival.due_ticks(start + Duration::from_millis(162)), 3);
        let late = start + Duration::from_secs(30);
        assert_eq!(survival.due_ticks(late), MAX_CATCH_UP_TICKS);
        assert_eq!(survival.due_ticks(late), 0);
        assert_eq!(survival.due_ticks(late + TICK), 1);
    }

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
