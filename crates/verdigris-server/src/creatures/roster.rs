mod aim;
mod blasted;
#[cfg(test)]
pub(super) mod blasted_replay;
#[cfg(test)]
mod cavalry_tests;
pub(crate) mod census;
pub(crate) mod egg;
pub(crate) mod gestures;
pub(crate) mod lodging;
#[cfg(test)]
mod mounted_tests;
pub(crate) mod renown;
mod shot;
mod struck;
#[cfg(test)]
mod struck_replay;
mod wild;

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tracing::debug;
use verdigris_protocol::combat::{
    AttributeSnapshot, ParticleBurst, level_particles_payload, packet_ids as combat_ids,
    update_attributes_payload,
};
use verdigris_protocol::play::block_destruction_payload;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::{
    SOUND_SOURCE_BLOCKS, SoundAt, damage_event_payload, entity_event_payload, packet_ids,
    sound_payload,
};
use verdigris_protocol::{
    BlockPos, ENTITY_TYPE_REGISTRY, SOUND_EVENT_REGISTRY, World, set_entity_data_payload,
    set_equipment_payload, set_passengers_payload, static_registry_id, swing_animation_payload,
};

use self::lodging::{ChunkPos, Lodging};
use super::arrival::Moment;
use super::blow::Strife;
use super::carried::{Gait, turn};
use super::creature::{Creature, Note};
use super::guise::Guise;
use super::herd::Herd;
use super::mind::reroute;
use super::random::Random;
use super::record::FARTHEST;
use super::saddle::Partner;
use super::scene::{Passerby, Scene, Scratch};
use super::species::species_of_name;
use super::step::Fate;
use super::terrain::Ground;
use crate::feud::Foe;
use crate::item_entity::ItemEntities;
use crate::melee;
use crate::presence::{Look, Presence, distance_squared, surroundings_loaded};
use crate::registry::{OutboundSender, PlayerRegistry, Watcher};
use crate::sequences::Sequences;
use crate::simulation::explosion::Blast;
use crate::simulation::level::Level;
use crate::simulation::light::Reading;
use crate::simulation::{Effect, TickingSections, deliver, probe_with};
use crate::teleport::{next_rand, seed_rng};
use crate::{frame_arc, push_frame};

const EARSHOT: f64 = 16.0;
const EYESHOT: f64 = 32.0;
const EGG_CRACK: &str = "minecraft:entity.turtle.egg_break";
const EGG_CRACK_VOLUME: f32 = 0.7;

struct Listener {
    pos: [f64; 3],
    sender: OutboundSender,
}

struct Link {
    presence: Presence,
    guise: Guise,
    source: i32,
    active: bool,
    gone: bool,
    aboard: Option<i32>,
    lodging: Lodging,
}

struct Pulse<'a> {
    ground: Ground<'a>,
    moment: Moment,
    now: i64,
    sequences: &'a Sequences,
    litter: &'a ItemEntities,
}

struct Store {
    herd: Herd,
    links: Vec<Link>,
    dice: Random,
    rng: u64,
    tick: u64,
    listeners: Vec<Listener>,
    players: Vec<Passerby>,
    notes: Vec<Note>,
    gifts: Vec<Note>,
    strife: Strife,
    reshaped: Vec<[i32; 3]>,
    scratch: Scratch,
    emptied: HashSet<ChunkPos>,
    departed: Vec<Foe>,
    blasts: Vec<Blast>,
    wild: bool,
}

pub(crate) struct Creatures {
    store: Mutex<Store>,
}

fn look_of(creature: &Creature) -> Look {
    Look {
        yaw: creature.yaw,
        pitch: creature.pitch,
        head: creature.head,
    }
}

fn guise_frame(
    id: i32,
    guise: &Guise,
    before: &Guise,
    attributes: &[AttributeSnapshot],
) -> Option<Arc<[u8]>> {
    let mut frames = Vec::new();
    let changes = guise.changes(before);
    if !changes.is_empty() {
        let payload = set_entity_data_payload(id, &changes);
        frames.extend(frame_arc(play_cb::SET_ENTITY_DATA, &payload));
    }
    if !attributes.is_empty() {
        let payload = update_attributes_payload(id, attributes);
        frames.extend(frame_arc(
            combat_ids::clientbound::UPDATE_ATTRIBUTES,
            &payload,
        ));
    }
    let worn = guise.gear.changes(&before.gear);
    if !worn.is_empty() {
        let payload = set_equipment_payload(id, &worn);
        frames.extend(frame_arc(play_cb::SET_EQUIPMENT, &payload));
    }
    (!frames.is_empty()).then(|| frames.concat().into())
}

fn seating(mount: i32, rider: Option<i32>) -> Option<Arc<[u8]>> {
    let payload = set_passengers_payload(mount, rider.as_slice());
    frame_arc(play_cb::SET_PASSENGERS, &payload)
}

fn expose(listeners: &[Listener], at: [f64; 3], frame: Option<Arc<[u8]>>) {
    let Some(frame) = frame else {
        return;
    };
    for listener in listeners {
        if distance_squared(listener.pos, at) < EYESHOT * EYESHOT {
            push_frame(std::slice::from_ref(&listener.sender), &frame);
        }
    }
}

fn resound(
    listeners: &[Listener],
    rng: &mut u64,
    pos: [f64; 3],
    (name, source, volume, pitch): (&str, i32, f32, f32),
) {
    let near = listeners.iter();
    let mut near = near
        .filter(|listener| distance_squared(listener.pos, pos) < EARSHOT * EARSHOT)
        .peekable();
    let Some(event_id) = static_registry_id(SOUND_EVENT_REGISTRY, name) else {
        return;
    };
    if near.peek().is_none() {
        return;
    }
    let sound = SoundAt {
        event_id,
        source,
        pos,
        volume,
        pitch,
        seed: next_rand(rng) as i64,
    };
    if let Some(frame) = frame_arc(packet_ids::clientbound::SOUND, &sound_payload(&sound)) {
        for listener in near {
            push_frame(std::slice::from_ref(&listener.sender), &frame);
        }
    }
}

fn hand_over(registry: &PlayerRegistry, gift: Note) {
    match gift {
        Note::Orb { at, value, lane } => registry.orbs.leave(at, value, lane),
        Note::Drop { at, stack } => registry.items.pop(at, stack),
        Note::Fling { at, push, stack } => registry.items.fling(at, push, stack),
        Note::Event {
            kind,
            at: [x, y, z],
            data,
        } => {
            let pos = BlockPos { x, y, z };
            deliver(registry, Effect::Event { kind, pos, data });
        }
        Note::Sound { .. }
        | Note::Clad(_)
        | Note::EggCrack { .. }
        | Note::Status(_)
        | Note::Swing(_)
        | Note::Hurt(_)
        | Note::Crack { .. }
        | Note::Spark { .. } => {}
    }
}

impl Store {
    fn enter(&mut self, creature: Creature, partner: Option<Partner>) -> Option<usize> {
        static_registry_id(ENTITY_TYPE_REGISTRY, creature.species.name)?;
        let slot = self.herd.enter(creature, partner);
        self.welcome();
        Some(slot)
    }

    fn add(&mut self, creature: Creature) -> Option<i32> {
        let slot = self.enter(creature, None)?;
        Some(self.links[slot].presence.id())
    }

    fn welcome(&mut self) {
        for slot in self.links.len()..self.herd.len() {
            let Some(creature) = self.herd.get_mut(slot) else {
                continue;
            };
            let kind = creature.species.name;
            let entity_type = static_registry_id(ENTITY_TYPE_REGISTRY, kind).unwrap_or_default();
            let body = creature.shown();
            let nature = creature.species.nature;
            let (range, look) = (nature.seen_from(), look_of(creature));
            let presence = Presence::lively(entity_type, range, look, &body, &mut self.rng);
            creature.id = presence.id();
            creature.attributes.take_changes();
            debug!(entity = creature.id, kind, "creature");
            self.links.push(Link {
                presence,
                guise: Guise::of(creature),
                source: nature.source(),
                active: false,
                gone: false,
                aboard: None,
                lodging: Lodging::default(),
            });
        }
    }

    fn meet(&mut self, watchers: &[Watcher<'_>]) {
        self.tick += 1;
        self.listeners.clear();
        self.players.clear();
        for watcher in watchers {
            let pos = [watcher.x, watcher.y, watcher.z];
            self.listeners.push(Listener {
                pos,
                sender: watcher.sender.clone(),
            });
            if watcher.attracts_orbs {
                self.players.push(Passerby {
                    id: watcher.entity_id,
                    who: watcher.uuid,
                    pos,
                    posture: watcher.posture,
                    hands: watcher.hands,
                    alive: watcher.alive,
                    solid: watcher.alive,
                    hunted: watcher.hunted,
                    discreet: watcher.sneaking,
                    drift: watcher.drift,
                });
            }
        }
        for (slot, link) in self.links.iter_mut().enumerate() {
            let Some(creature) = self.herd.get(slot) else {
                continue;
            };
            let guise = &link.guise;
            link.active =
                link.presence
                    .update_viewers(&creature.shown(), watchers, self.tick, |id| {
                        let plain = Guise::plain(creature.species);
                        let public = creature.attributes.public();
                        let bond = self.herd.bond(creature);
                        let bond = bond.and_then(|(mount, rider)| seating(mount, Some(rider)));
                        let frames = guise_frame(id, guise, &plain, &public).into_iter();
                        let frames: Vec<_> = frames.chain(bond).collect();
                        (!frames.is_empty()).then(|| frames.concat().into())
                    });
        }
    }

    fn show(&mut self, slot: usize) {
        let creature = self.herd.get(slot);
        let rider = creature.and_then(|creature| self.herd.get(creature.saddle.rider?));
        let rider = rider.map(|rider| rider.id);
        let Some(creature) = self.herd.get_mut(slot) else {
            return;
        };
        let link = &mut self.links[slot];
        if std::mem::replace(&mut link.aboard, rider) != rider {
            link.presence.broadcast(seating(creature.id, rider));
        }
        let guise = Guise::of(creature);
        let attributes = creature.attributes.take_changes();
        let changed = guise != link.guise || !attributes.is_empty();
        let forced = std::mem::take(&mut creature.shoved) || changed;
        let jolted = std::mem::take(&mut creature.jolted);
        let seated = creature.saddle.mount.is_some();
        link.presence.turn(look_of(creature));
        if seated {
            link.presence.synchronize_seated(&creature.shown(), forced);
        } else {
            link.presence.synchronize(&creature.shown(), forced);
        }
        if changed {
            let id = link.presence.id();
            link.presence
                .broadcast(guise_frame(id, &guise, &link.guise, &attributes));
            link.guise = guise;
        }
        if seated && jolted {
            link.presence.tell_motion(creature.velocity);
        }
    }

    fn tell(&mut self, slot: usize, pos: [f64; 3]) {
        let Link {
            presence, source, ..
        } = &self.links[slot];
        for note in self.notes.drain(..) {
            match note {
                Note::Sound {
                    name,
                    volume,
                    pitch,
                } => {
                    let sound = (name, *source, volume, pitch);
                    resound(&self.listeners, &mut self.rng, pos, sound);
                }
                Note::Clad(name) => {
                    let sound = (name.as_str(), *source, 1.0, 1.0);
                    resound(&self.listeners, &mut self.rng, pos, sound);
                }
                Note::EggCrack { at, pitch } => {
                    let sound = (EGG_CRACK, SOUND_SOURCE_BLOCKS, EGG_CRACK_VOLUME, pitch);
                    let middle = at.map(|side| f64::from(side) + 0.5);
                    resound(&self.listeners, &mut self.rng, middle, sound);
                }
                Note::Spark { particle, at } => {
                    let burst = ParticleBurst {
                        particle,
                        pos: at,
                        spread: [0.0; 3],
                        speed: 0.0,
                        count: 1,
                    };
                    let payload = level_particles_payload(&burst);
                    let frame = frame_arc(combat_ids::clientbound::LEVEL_PARTICLES, &payload);
                    expose(&self.listeners, at, frame);
                }
                Note::Crack { at, stage } => {
                    let [x, y, z] = at;
                    let pos = BlockPos { x, y, z };
                    let payload = block_destruction_payload(presence.id(), pos, stage);
                    let frame = frame_arc(play_cb::BLOCK_DESTRUCTION, &payload);
                    expose(&self.listeners, at.map(f64::from), frame);
                }
                Note::Status(event) => presence.broadcast(frame_arc(
                    packet_ids::clientbound::ENTITY_EVENT,
                    &entity_event_payload(presence.id(), event),
                )),
                Note::Swing(style) => presence.broadcast(frame_arc(
                    play_cb::SWING_ANIMATION,
                    &swing_animation_payload(presence.id(), 0, style.kind, style.duration),
                )),
                Note::Hurt(source) => presence.broadcast(frame_arc(
                    packet_ids::clientbound::DAMAGE_EVENT,
                    &damage_event_payload(
                        presence.id(),
                        source.kind,
                        source.culprit(),
                        source.direct,
                        source.position,
                    ),
                )),
                gift => self.gifts.push(gift),
            }
        }
    }

    fn reroute(&mut self, ground: &Ground<'_>, now: i64) {
        let reshaped = std::mem::take(&mut self.reshaped);
        for slot in 0..self.herd.len() {
            if let Some(creature) = self.herd.get_mut(slot).filter(|_| !reshaped.is_empty()) {
                reroute(creature, ground, &reshaped, now);
            }
        }
    }

    fn echo(&mut self) {
        for (slot, note) in std::mem::take(&mut self.strife.echoes) {
            if let Some(victim) = self.herd.get(slot) {
                let at = victim.pos;
                self.notes.push(note);
                self.tell(slot, at);
            }
        }
    }

    fn live(
        &mut self,
        level: &mut Level<'_>,
        moment: Moment,
        now: i64,
        sequences: &Sequences,
        litter: &ItemEntities,
    ) {
        let world = level.world();
        let level = RefCell::new(level);
        let lamp = |[x, y, z]: [i32; 3], least| {
            let mut level = level.borrow_mut();
            level.light(BlockPos { x, y, z }, Reading::Local, least)
        };
        let pulse = Pulse {
            ground: Ground::new(world, &lamp),
            moment,
            now,
            sequences,
            litter,
        };
        self.reroute(&pulse.ground, now);
        let present = self.herd.len();
        (0..present).for_each(|slot| self.show(slot));
        for slot in 0..present {
            let mut next = Some((slot, self.herd.gait(slot)));
            while let Some((slot, gait)) =
                next.filter(|(slot, gait)| self.is_up(*slot, *gait, world))
            {
                self.pass(slot, gait, &pulse);
                next = self.herd.after(slot, gait);
            }
        }
        if self.links.iter().any(|link| link.gone) {
            self.sweep();
        }
    }

    fn is_up(&self, slot: usize, gait: Gait, world: &World) -> bool {
        let link = &self.links[slot];
        let active = || {
            let creature = self.herd.get(slot);
            link.active && creature.is_some_and(|one| surroundings_loaded(&one.shown(), world))
        };
        !link.gone && (gait == Gait::Rides || active())
    }

    fn pass(&mut self, slot: usize, gait: Gait, pulse: &Pulse<'_>) {
        let Some(mut creature) = self.herd.take(slot) else {
            return;
        };
        let mut scene = Scene {
            terrain: &pulse.ground,
            dice: &mut self.dice,
            players: &self.players,
            herd: &mut self.herd,
            notes: &mut self.notes,
            strife: &mut self.strife,
            scratch: &mut self.scratch,
            seeds: &mut self.rng,
            sequences: pulse.sequences,
            difficulty: pulse.moment.difficulty,
            now: pulse.now,
            moment: &pulse.moment,
            litter: pulse.litter,
        };
        let fate = turn(&mut creature, gait, &mut scene);
        self.tell(slot, creature.pos);
        self.echo();
        self.herd.put_back(slot, creature);
        self.welcome();
        if fate == Fate::Bursts {
            let blast = self.burst(slot);
            self.blasts.extend(blast);
        }
        if fate != Fate::Stays {
            self.herd.unseat(slot);
            let link = &mut self.links[slot];
            link.presence.broadcast(link.presence.removal_frame());
            link.gone = true;
        }
    }

    fn sweep(&mut self) {
        self.part_with_the_gone();
        let links = &self.links;
        self.herd.retain(|slot| !links[slot].gone);
        self.links.retain(|link| !link.gone);
    }
}

impl Creatures {
    pub(crate) fn new() -> Self {
        let mut rng = seed_rng();
        Creatures {
            store: Mutex::new(Store {
                herd: Herd::default(),
                links: Vec::new(),
                dice: Random::seeded(next_rand(&mut rng) as i64),
                rng,
                tick: 0,
                listeners: Vec::new(),
                players: Vec::new(),
                notes: Vec::new(),
                gifts: Vec::new(),
                strife: Strife::default(),
                reshaped: Vec::new(),
                scratch: Scratch::default(),
                emptied: HashSet::new(),
                departed: Vec::new(),
                blasts: Vec::new(),
                wild: false,
            }),
        }
    }

    pub(crate) fn go_wild(&mut self) {
        self.lock().wild = true;
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn spawn(&self, name: &str, pos: [f64; 3]) -> Option<i32> {
        let species = species_of_name(name)?;
        if !pos.iter().all(|side| side.abs() <= FARTHEST) {
            return None;
        }
        let mut store = self.lock();
        let dice = Random::seeded(next_rand(&mut store.rng) as i64);
        store.add(Creature::new(species, pos, 0.0, dice))
    }

    pub(crate) fn disturb(&self, reshaped: Vec<[i32; 3]>) {
        if !reshaped.is_empty() {
            self.lock().reshaped.extend(reshaped);
        }
    }

    pub(crate) fn tick(
        &self,
        registry: &PlayerRegistry,
        world: &World,
        sections: &mut TickingSections,
    ) {
        let strays = self.lock().adopt(world);
        registry.arrows.adopt(strays);
        let moment = Moment::now(registry);
        let (gifts, strife, blasts) = probe_with(world, sections, |level| {
            level.sky = moment.sky;
            self.populate(registry, level, moment);
            let mut store = registry.with_watchers(|watchers| {
                let mut store = self.lock();
                store.meet(watchers);
                store
            });
            let now = registry.time_snapshot().0;
            store.live(level, moment, now, &registry.sequences, &registry.items);
            let strife = std::mem::take(&mut store.strife);
            let blasts = std::mem::take(&mut store.blasts);
            (std::mem::take(&mut store.gifts), strife, blasts)
        });
        registry.blasts.lock().unwrap().extend(blasts);
        for raid in strife.raids {
            melee::deliver(registry, &raid.arms, raid.victim, raid.amount, raid.assault);
        }
        for shot in strife.shots {
            registry.arrows.launch(registry, shot);
        }
        for gift in gifts {
            hand_over(registry, gift);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use verdigris_protocol::survival::packet_ids::clientbound as survival_cb;
    use verdigris_protocol::{
        ATTRIBUTE_REGISTRY, ENTITY_POSITION_SYNC_ID, ItemStack, MOVE_ENTITY_POS_ID, ROTATE_HEAD_ID,
        damage, item_id_of_name, read_var_int,
    };

    use super::super::creature::Credit;
    use super::super::gear::{MAIN_HAND, Piece, SADDLE};
    use super::super::health::{Hit, hurt};
    use super::super::outfit::piece;
    use super::super::quarry::Quarry;
    use super::super::species::SKELETON;
    use super::super::spoils::{Toll, perish};
    use super::super::terrain::unlit;
    use super::*;
    use crate::difficulty::Difficulty;
    use crate::player::ItemSlot;
    use crate::presence::scene::{ids, packets, scene};
    use crate::registry::Outbound;
    use crate::rules::Rule;

    type Packets = Vec<(i32, Vec<u8>)>;

    const SIX_UP: [f64; 3] = [4.5, -54.0, 0.5];
    const GROUND: [f64; 3] = [4.5, -60.0, 0.5];
    const NIGHT: i64 = 14_000;
    const HALTED: [u8; 2] = [17, 8];

    fn run(registry: &PlayerRegistry, world: &World, ticks: usize) {
        for _ in 0..ticks {
            registry.tick_time();
            let sections = &mut TickingSections::default();
            registry.creatures.tick(registry, world, sections);
        }
    }

    fn change(registry: &PlayerRegistry, act: impl FnOnce(&mut Creature)) {
        act(registry.creatures.lock().herd.get_mut(0).unwrap());
    }

    fn dull(registry: &PlayerRegistry) {
        let mut store = registry.creatures.lock();
        for slot in 0..store.herd.len() {
            store.herd.get_mut(slot).unwrap().mind = Some(Box::default());
        }
    }

    fn quiet(registry: &PlayerRegistry) {
        dull(registry);
        change(registry, |creature| creature.silence = -100_000);
    }

    fn seen(channels: &mut [UnboundedReceiver<Outbound>]) -> Packets {
        let first = packets(&mut channels[0]);
        for other in &mut channels[1..] {
            assert_eq!(packets(other), first);
        }
        first
    }

    fn data_of(found: &Packets) -> Vec<Vec<u8>> {
        found
            .iter()
            .filter(|(id, _)| *id == play_cb::SET_ENTITY_DATA)
            .map(|(_, payload)| payload[read_var_int(payload).unwrap().unwrap().1..].to_vec())
            .collect()
    }

    #[test]
    fn deux_joueurs_voient_le_meme_lot_d_apparition() {
        let (registry, world, mut channels) = scene(2);
        let id = registry.spawn_creature("minecraft:cow", GROUND).unwrap();
        run(&registry, &world, 1);
        let found = seen(&mut channels);
        assert_eq!(
            ids(&found)[..4],
            [
                play_cb::BUNDLE_DELIMITER,
                play_cb::ADD_ENTITY,
                play_cb::SET_ENTITY_DATA,
                play_cb::BUNDLE_DELIMITER
            ]
        );
        let (shown, read) = read_var_int(&found[1].1).unwrap().unwrap();
        assert_eq!(shown, id);
        let rest = &found[1].1[read + 16..];
        assert_eq!(rest[0], 0x1e);
        assert_eq!(rest[1..9], 4.5f64.to_be_bytes());
        assert_eq!(rest[9..17], (-60.0f64).to_be_bytes());
        assert_eq!(data_of(&found), [[9, 3, 0x41, 0x20, 0, 0, 0xFF]]);
    }

    #[test]
    fn rien_ne_se_glisse_dans_un_lot_d_apparition() {
        let (registry, world, mut channels) = scene(2);
        let registry = std::sync::Arc::new(registry);
        registry.spawn_creature("minecraft:cow", GROUND).unwrap();
        run(&registry, &world, 1);
        crate::run_entity_tick(&registry, crate::compression::threshold());
        let mut lots = 0;
        while let Ok(outbound) = channels[0].try_recv() {
            let (sender, mut alone) = unbounded_channel();
            sender.send(outbound).unwrap();
            let found = ids(&packets(&mut alone));
            if found.contains(&play_cb::BUNDLE_DELIMITER) {
                assert_eq!(found[..2], [play_cb::BUNDLE_DELIMITER, play_cb::ADD_ENTITY]);
                assert_eq!(found.last(), Some(&play_cb::BUNDLE_DELIMITER));
                lots += 1;
            }
        }
        assert_eq!(lots, 2, "la vache et l'autre joueur");
    }

    #[test]
    fn une_espece_inconnue_ou_un_point_impossible_ne_donnent_rien() {
        let (registry, _world, _) = scene(0);
        assert_eq!(registry.spawn_creature("minecraft:dragon", GROUND), None);
        for wrong in [f64::NAN, f64::INFINITY, 1.0e9] {
            let pos = [0.5, wrong, 0.5];
            assert_eq!(registry.spawn_creature("minecraft:cow", pos), None);
        }
        assert_eq!(registry.creatures.lock().herd.len(), 0);
    }

    #[test]
    fn une_chute_est_suivie_tous_les_trois_ticks_puis_blesse() {
        let (registry, world, mut channels) = scene(2);
        registry.spawn_creature("minecraft:pig", SIX_UP).unwrap();
        quiet(&registry);
        run(&registry, &world, 1);
        seen(&mut channels);
        let mut moves = Vec::new();
        let mut hurt = Packets::new();
        for now in 1..40 {
            run(&registry, &world, 1);
            let found = seen(&mut channels);
            if ids(&found).contains(&MOVE_ENTITY_POS_ID) {
                moves.push(now);
            }
            if ids(&found).contains(&survival_cb::DAMAGE_EVENT) {
                assert_eq!(
                    ids(&found)[..2],
                    [survival_cb::DAMAGE_EVENT, survival_cb::SOUND]
                );
                run(&registry, &world, 1);
                hurt = seen(&mut channels);
                break;
            }
        }
        assert_eq!(moves[..3], [3, 6, 9]);
        assert_eq!(
            ids(&hurt),
            [
                play_cb::SET_ENTITY_MOTION,
                ENTITY_POSITION_SYNC_ID,
                play_cb::SET_ENTITY_DATA
            ]
        );
        assert_eq!(data_of(&hurt), [[9, 3, 0x40, 0xE0, 0, 0, 0xFF]]);
        let store = registry.creatures.lock();
        assert_eq!(store.herd.get(0).unwrap().pos, GROUND);
    }

    #[test]
    fn la_tete_revient_vers_le_corps_et_le_feu_se_voit() {
        let (registry, world, mut channels) = scene(2);
        registry.spawn_creature("minecraft:sheep", GROUND).unwrap();
        quiet(&registry);
        change(&registry, |creature| creature.head = 14.0);
        run(&registry, &world, 10);
        let found = seen(&mut channels);
        assert!(ids(&found).contains(&ROTATE_HEAD_ID));
        change(&registry, |creature| {
            assert_eq!(creature.head, 0.0);
            creature.burning = 2;
        });
        let mut changes = Vec::new();
        for _ in 0..3 {
            run(&registry, &world, 1);
            changes.extend(data_of(&seen(&mut channels)));
        }
        assert_eq!(changes, [[0, 0, 1, 0xFF], [0, 0, 0, 0xFF]]);
    }

    #[test]
    fn deux_voisins_se_repoussent_a_egalite() {
        let (registry, world, _channels) = scene(1);
        for x in [6.3, 6.7] {
            let pos = [x, -60.0, 6.5];
            registry.spawn_creature("minecraft:cow", pos).unwrap();
        }
        dull(&registry);
        run(&registry, &world, 60);
        let store = registry.creatures.lock();
        let [left, right] = [0, 1].map(|slot| store.herd.get(slot).unwrap().pos);
        assert!(right[0] - left[0] >= 0.9, "{left:?} {right:?}");
        assert!((right[0] + left[0] - 13.0).abs() < 0.2);
        assert_eq!([left[2], right[2]], [6.5; 2]);
    }

    #[test]
    fn un_joueur_pousse_une_creature_mais_pas_un_spectateur() {
        for (mode, moved) in [(0, true), (3, false)] {
            let (registry, world, _channels) = scene(1);
            registry.set_gamemode(1, mode);
            let near = [0.9, -60.0, 0.5];
            registry.spawn_creature("minecraft:cow", near).unwrap();
            dull(&registry);
            run(&registry, &world, 30);
            let store = registry.creatures.lock();
            assert_eq!(store.herd.get(0).unwrap().pos[0] > 0.9, moved);
        }
    }

    #[test]
    fn une_creature_morte_part_au_vingtieme_tick() {
        let (registry, world, mut channels) = scene(2);
        registry.spawn_creature("minecraft:cow", GROUND).unwrap();
        let kept = registry
            .spawn_creature("minecraft:chicken", [9.5, -60.0, 9.5])
            .unwrap();
        dull(&registry);
        run(&registry, &world, 2);
        change(&registry, |creature| {
            let mut toll = Toll {
                notes: &mut Vec::new(),
                dice: &mut Random::seeded(1),
                sequences: &registry.sequences,
                yields: true,
            };
            assert!(hurt(creature, &Hit::of(damage::GENERIC, 50.0), &mut toll));
            assert_eq!(toll.notes.last(), Some(&Note::Status(3)));
        });
        seen(&mut channels);
        run(&registry, &world, 1);
        let fallen = data_of(&seen(&mut channels));
        assert_eq!(fallen, [[6, 20, 7, 9, 3, 0, 0, 0, 0, 0xFF]]);
        run(&registry, &world, 18);
        assert!(!ids(&seen(&mut channels)).contains(&play_cb::REMOVE_ENTITIES));
        run(&registry, &world, 1);
        let gone = seen(&mut channels);
        let end = ids(&gone);
        let event = end
            .iter()
            .position(|id| *id == survival_cb::ENTITY_EVENT)
            .unwrap();
        assert_eq!(gone[event].1.last(), Some(&60));
        assert_eq!(end[event + 1], play_cb::REMOVE_ENTITIES);
        let store = registry.creatures.lock();
        assert_eq!((store.herd.len(), store.links.len()), (1, 1));
        assert_eq!(store.links[0].presence.id(), kept);
        assert_eq!(store.herd.get(0).unwrap().species.name, "minecraft:chicken");
    }

    #[test]
    fn la_selle_se_voit_a_la_pose_a_l_arrivee_et_a_la_mort() {
        let (registry, world, mut channels) = scene(2);
        let id = registry.spawn_creature("minecraft:pig", GROUND).unwrap();
        dull(&registry);
        run(&registry, &world, 1);
        assert!(!ids(&seen(&mut channels)).contains(&play_cb::SET_EQUIPMENT));
        let worn = |found: &Packets| {
            let gear = found.iter().find(|(id, _)| *id == play_cb::SET_EQUIPMENT);
            let (_, payload) = gear.expect("pas d'équipement");
            let (shown, used) = read_var_int(payload).unwrap().unwrap();
            assert_eq!(shown, id);
            payload[used..].to_vec()
        };
        let saddle = item_id_of_name(SADDLE).unwrap();
        assert!(
            registry
                .creatures
                .touch(&registry, &world, id, saddle)
                .is_some()
        );
        assert!(seen(&mut channels).is_empty());
        run(&registry, &world, 1);
        assert_eq!(worn(&seen(&mut channels)), [7, 1, 0xB5, 0x07, 0, 0]);
        registry.set_position(1, 500.0, -60.0, 0.5, true);
        registry.set_position(2, 500.0, -60.0, 0.5, true);
        run(&registry, &world, 1);
        seen(&mut channels);
        for uuid in [1, 2] {
            registry.set_position(uuid, 0.5, -60.0, 0.5, true);
        }
        run(&registry, &world, 1);
        let back = seen(&mut channels);
        assert_eq!(worn(&back), [7, 1, 0xB5, 0x07, 0, 0]);
        let order = [
            play_cb::ADD_ENTITY,
            play_cb::SET_ENTITY_DATA,
            play_cb::SET_EQUIPMENT,
            play_cb::BUNDLE_DELIMITER,
        ];
        let start = ids(&back).iter().position(|id| *id == order[0]).unwrap();
        assert_eq!(ids(&back)[start..start + 4], order);
        change(&registry, |creature| {
            let mut toll = Toll {
                notes: &mut Vec::new(),
                dice: &mut Random::seeded(1),
                sequences: &registry.sequences,
                yields: true,
            };
            hurt(creature, &Hit::of(damage::GENERIC, 50.0), &mut toll);
            let shed = ItemStack::new(saddle, 1);
            let left = toll.notes.iter();
            let left =
                left.filter(|note| matches!(note, Note::Drop { stack, .. } if *stack == shed));
            assert_eq!(left.count(), 1);
        });
        run(&registry, &world, 1);
        assert_eq!(worn(&seen(&mut channels)), [7, 0]);
    }

    #[test]
    fn un_petit_zombie_casque_arrive_avec_ses_attributs_et_son_equipement() {
        const HEAD: usize = 5;
        let (registry, world, mut channels) = scene(2);
        registry.set_overworld_time(NIGHT);
        registry.spawn_creature("minecraft:zombie", GROUND).unwrap();
        quiet(&registry);
        let helmet = item_id_of_name("minecraft:iron_helmet").unwrap();
        change(&registry, |zombie| {
            zombie.set_small(true);
            zombie.care.kept = true;
            zombie.wear(HEAD, Some(Piece::given(ItemSlot::new(helmet, 1))));
        });
        for x in [500.0, 0.5] {
            for uuid in [1, 2] {
                registry.set_position(uuid, x, -60.0, 0.5, true);
            }
            run(&registry, &world, 1);
        }
        let mut found = seen(&mut channels);
        let arrival = found.iter().rposition(|(id, _)| *id == play_cb::ADD_ENTITY);
        found.drain(..arrival.unwrap() - 1);
        let attributes = combat_ids::clientbound::UPDATE_ATTRIBUTES;
        assert_eq!(
            ids(&found)[..6],
            [
                play_cb::BUNDLE_DELIMITER,
                play_cb::ADD_ENTITY,
                play_cb::SET_ENTITY_DATA,
                attributes,
                play_cb::SET_EQUIPMENT,
                play_cb::BUNDLE_DELIMITER
            ]
        );
        assert_eq!(data_of(&found), [[9, 3, 0x41, 0xA0, 0, 0, 16, 8, 1, 0xFF]]);
        let speed = static_registry_id(ATTRIBUTE_REGISTRY, "minecraft:movement_speed").unwrap();
        let mut haste = vec![speed as u8];
        haste.extend(f64::from(0.23_f32).to_be_bytes());
        haste.extend([1, 14]);
        haste.extend(b"minecraft:baby");
        haste.extend(0.5f64.to_be_bytes());
        haste.push(1);
        let sent = &found[3].1;
        assert!(sent.windows(haste.len()).any(|part| part == haste));
        run(&registry, &world, 5);
        seen(&mut channels);
        change(&registry, |zombie| zombie.wear(HEAD, None));
        run(&registry, &world, 1);
        let bare = seen(&mut channels);
        assert_eq!(ids(&bare), [attributes, play_cb::SET_EQUIPMENT]);
        assert_eq!(bare[1].1.last_chunk(), Some(&[5, 0]));
        change(&registry, |zombie| zombie.silence = 1000);
        run(&registry, &world, 1);
        let heard = seen(&mut channels);
        assert_eq!(ids(&heard), [survival_cb::SOUND]);
        let (_, used) = read_var_int(&heard[0].1).unwrap().unwrap();
        assert_eq!(heard[0].1[used], 5);
    }

    #[test]
    fn un_monstre_se_voit_a_128_blocs_et_un_animal_a_160() {
        for (name, away, shown) in [
            ("minecraft:zombie", 127.0, true),
            ("minecraft:zombie", 129.0, false),
            ("minecraft:cow", 159.0, true),
            ("minecraft:cow", 161.0, false),
        ] {
            let (registry, world, mut channels) = scene(1);
            registry.spawn_creature(name, GROUND).unwrap();
            change(&registry, |creature| creature.lasting = true);
            registry.set_position(1, GROUND[0] + away, -60.0, 0.5, true);
            run(&registry, &world, 1);
            let arrived = ids(&seen(&mut channels)).contains(&play_cb::ADD_ENTITY);
            assert_eq!(arrived, shown, "{name} {away}");
        }
    }

    #[test]
    fn les_particules_d_un_petit_portent_a_32_blocs() {
        let (registry, world, mut channels) = scene(2);
        let id = registry.spawn_creature("minecraft:cow", GROUND).unwrap();
        dull(&registry);
        change(&registry, |creature| creature.age = -7000);
        registry.set_position(2, 38.5, -60.0, 0.5, true);
        let gold = "minecraft:golden_dandelion";
        for (name, particle, count, halted) in [
            ("minecraft:wheat", 53, 10, None),
            (gold, 60, 20, Some(1)),
            (gold, 61, 20, Some(0)),
        ] {
            let item = item_id_of_name(name).unwrap();
            assert!(
                registry
                    .creatures
                    .touch(&registry, &world, id, item)
                    .is_some()
            );
            run(&registry, &world, 41);
            let [near, far] = [0, 1].map(|viewer| {
                let mut found = packets(&mut channels[viewer]);
                let looks = found
                    .iter()
                    .filter(|(id, _)| *id == play_cb::SET_ENTITY_DATA);
                let mut parts = looks.flat_map(|(_, payload)| payload.windows(3));
                let shown = parts.find(|part| part[..2] == HALTED).map(|part| part[2]);
                assert_eq!(shown, halted, "{name}");
                found.retain(|(id, _)| *id == combat_ids::clientbound::LEVEL_PARTICLES);
                found
            });
            assert_eq!((near.len(), far.len()), (count, 0), "{name}");
            for (_, payload) in near {
                assert_eq!(payload[0], particle);
            }
        }
    }

    #[test]
    fn au_dela_de_128_blocs_seule_une_creature_passagere_disparait() {
        for (lasting, left) in [(true, 1), (false, 0)] {
            let (registry, world, mut channels) = scene(1);
            registry.spawn_creature("minecraft:cow", GROUND).unwrap();
            change(&registry, |creature| creature.lasting = lasting);
            run(&registry, &world, 5);
            assert_eq!(registry.creatures.lock().herd.len(), 1);
            seen(&mut channels);
            registry.set_position(1, 140.0, -60.0, 0.5, true);
            run(&registry, &world, 1);
            assert_eq!(registry.creatures.lock().herd.len(), left);
            let removed = ids(&seen(&mut channels)).contains(&play_cb::REMOVE_ENTITIES);
            assert_eq!(removed, !lasting);
        }
    }

    #[test]
    fn a_plus_de_32_blocs_une_creature_passagere_finit_par_etre_oubliee() {
        const LONG: usize = 6000;
        for (lasting, away, left) in [(false, 40.0, 0), (true, 40.0, 1), (false, 30.0, 1)] {
            let (registry, world, _channels) = scene(1);
            registry.spawn_creature("minecraft:cow", GROUND).unwrap();
            change(&registry, |creature| {
                creature.lasting = lasting;
                creature.idle = 601;
                creature.dice = Random::seeded(3);
            });
            dull(&registry);
            registry.set_position(1, GROUND[0] + away, -60.0, 0.5, true);
            run(&registry, &world, LONG);
            let store = registry.creatures.lock();
            assert_eq!(store.herd.len(), left, "{lasting} {away}");
            if let Some(creature) = store.herd.get(0) {
                let idle = if away < 32.0 { 1 } else { 601 + LONG as i32 };
                assert_eq!(creature.idle, idle);
            }
        }
    }

    #[test]
    fn un_zombie_non_retenu_s_efface_au_loin_ou_apres_une_longue_attente() {
        let there = |kept: bool, idle: i32, away: f64, ticks: usize| {
            let (registry, world, _channels) = scene(1);
            registry.set_overworld_time(NIGHT);
            registry.spawn_creature("minecraft:zombie", GROUND).unwrap();
            quiet(&registry);
            change(&registry, |zombie| {
                zombie.care.kept = kept;
                zombie.idle = idle;
                zombie.dice = Random::seeded(3);
            });
            registry.set_position(1, GROUND[0] + away, -60.0, 0.5, true);
            run(&registry, &world, ticks);
            registry.creatures.lock().herd.len() == 1
        };
        for (kept, idle, away, ticks, stays) in [
            (false, 0, 127.5, 1, true),
            (false, 0, 128.5, 1, false),
            (true, 0, 128.5, 200, true),
            (false, 601, 33.0, 6000, false),
            (true, 601, 33.0, 6000, true),
            (false, 601, 31.0, 6000, true),
        ] {
            let found = there(kept, idle, away, ticks);
            assert_eq!(found, stays, "{kept} {idle} {away}");
        }
    }

    #[test]
    fn en_paisible_les_zombies_partent_aussitot_sans_rien_laisser() {
        let (registry, world, mut channels) = scene(1);
        for (kept, x) in [(false, 2.5), (true, 6.5)] {
            let pos = [x, GROUND[1], GROUND[2]];
            registry.spawn_creature("minecraft:zombie", pos).unwrap();
            let mut store = registry.creatures.lock();
            let slot = store.herd.len() - 1;
            let zombie = store.herd.get_mut(slot).unwrap();
            zombie.care.kept = kept;
            zombie.wear(5, Some(Piece::given(ItemSlot::new(1, 1))));
        }
        let cow = [10.5, GROUND[1], GROUND[2]];
        registry.spawn_creature("minecraft:cow", cow).unwrap();
        run(&registry, &world, 2);
        assert_eq!(registry.creatures.lock().herd.len(), 3);
        seen(&mut channels);
        registry.update_difficulty(|state| {
            state.value = Difficulty::Peaceful;
            true
        });
        run(&registry, &world, 1);
        let store = registry.creatures.lock();
        let left = store.herd.get(0).unwrap().species.name;
        assert_eq!((store.herd.len(), left), (1, "minecraft:cow"));
        let found = ids(&seen(&mut channels));
        let count = |wanted: i32| found.iter().filter(|id| **id == wanted).count();
        assert_eq!(count(play_cb::REMOVE_ENTITIES), 2);
        assert_eq!(count(survival_cb::ENTITY_EVENT), 0);
        assert!(registry.items.stacks().is_empty());
    }

    #[test]
    fn un_animal_inactif_tire_l_oubli_dans_son_propre_alea() {
        let after = |idle: i32| {
            let (registry, world, _channels) = scene(1);
            registry.spawn_creature("minecraft:cow", GROUND).unwrap();
            change(&registry, |creature| {
                creature.idle = idle;
                creature.dice = Random::seeded(3);
            });
            registry.set_position(1, 44.5, -60.0, 0.5, true);
            run(&registry, &world, 1);
            let store = registry.creatures.lock();
            store.herd.get(0).unwrap().dice.clone()
        };
        let mut attentive = after(600);
        attentive.skip(1);
        assert_eq!(attentive.state(), after(601).state());
    }

    #[test]
    fn une_creature_hors_de_la_distance_de_simulation_attend() {
        let (registry, world, mut channels) = scene(1);
        registry.spawn_creature("minecraft:cow", SIX_UP).unwrap();
        registry.set_position(1, 400.0, -60.0, 0.5, true);
        run(&registry, &world, 20);
        assert!(seen(&mut channels).is_empty());
        let store = registry.creatures.lock();
        assert_eq!(store.herd.get(0).unwrap().pos, SIX_UP);
    }

    #[test]
    fn une_creature_dans_un_chunk_pas_encore_envoye_vit_sans_se_montrer() {
        let (registry, world, mut channels) = scene(1);
        registry.spawn_creature("minecraft:cow", SIX_UP).unwrap();
        dull(&registry);
        registry.update_sent_chunks(1, &HashSet::new());
        run(&registry, &world, 20);
        let heard = ids(&seen(&mut channels));
        assert!(
            heard.iter().all(|&id| id == survival_cb::SOUND),
            "{heard:?}"
        );
        let store = registry.creatures.lock();
        assert_eq!(store.herd.get(0).unwrap().pos, GROUND);
    }

    fn settle_grid(registry: &PlayerRegistry, name: &str) -> Vec<[f64; 3]> {
        let grid = (0..16).map(|rank| [f64::from(rank % 4), f64::from(rank / 4)]);
        let places = grid.map(|[x, z]| [x * 4.0 - 7.5, -60.0, z * 4.0 - 7.5]);
        let places: Vec<[f64; 3]> = places.collect();
        for &pos in &places {
            registry.spawn_creature(name, pos).unwrap();
        }
        places
    }

    #[test]
    fn des_vaches_laissees_seules_se_promenent() {
        let (registry, world, _channels) = scene(1);
        let places = settle_grid(&registry, "minecraft:cow");
        run(&registry, &world, 300);
        let store = registry.creatures.lock();
        let gone = |(slot, from): &(usize, &[f64; 3])| {
            distance_squared(store.herd.get(*slot).unwrap().pos, **from) > 4.0
        };
        assert!(places.iter().enumerate().filter(gone).count() > 4);
    }

    #[test]
    fn un_agneau_broute_l_herbe_et_grandit() {
        let (registry, world, mut channels) = scene(1);
        settle_grid(&registry, "minecraft:sheep");
        for slot in 0..16 {
            let mut store = registry.creatures.lock();
            store.herd.get_mut(slot).unwrap().age = -24_000;
        }
        run(&registry, &world, 400);
        let broken = ids(&seen(&mut channels));
        assert!(broken.contains(&verdigris_protocol::level_packets::LEVEL_EVENT_ID));
        let store = registry.creatures.lock();
        let grew = |slot| store.herd.get(slot).unwrap().age > -24_000 + 400;
        assert!((0..16).any(grew));
        let dirt = verdigris_protocol::default_state_of_name("minecraft:dirt");
        let ground = Ground::new(&world, &unlit);
        let bare = |rank: i32| [rank % 48 - 24, -61, rank / 48 - 24];
        let state = |rank| crate::creatures::terrain::Terrain::state(&ground, bare(rank));
        assert!((0..48 * 48).any(|rank| Some(state(rank)) == dirt));
    }

    #[tokio::test]
    async fn un_bloc_pose_sur_le_chemin_fait_changer_de_route() {
        let (registry, world, _channels) = scene(1);
        registry.spawn_creature("minecraft:cow", GROUND).unwrap();
        dull(&registry);
        run(&registry, &world, 30);
        let ground = Ground::new(&world, &unlit);
        let now = registry.time_snapshot().0;
        change(&registry, |creature| {
            let mut mind = creature.mind.take().unwrap();
            let navigator = &mut mind.limbs.navigator;
            let route = navigator.plot(creature, &ground, [12, -60, 0], 1);
            navigator.set_out(creature, &ground, route, 1.0);
            creature.mind = Some(mind);
        });
        let crosses = |x: i32| {
            let store = registry.creatures.lock();
            let mind = store.herd.get(0).unwrap().mind.as_ref().unwrap();
            let route = mind.limbs.navigator.route().unwrap();
            route.steps.iter().any(|step| step.at == [x, -60, 0])
        };
        assert!(crosses(8) && now > 20);
        let stone = verdigris_protocol::default_state_of_name("minecraft:stone").unwrap();
        let pos = BlockPos { x: 8, y: -60, z: 0 };
        world.place_state(pos, stone as u16, 1);
        crate::simulation::Simulation::new(4).tick(&registry, &world);
        run(&registry, &world, 1);
        assert!(!crosses(8));
    }

    #[test]
    fn les_renforts_suivent_les_regles_d_apparition() {
        for (rule, come) in [
            (None, true),
            (Some(Rule::SpawnMobs), false),
            (Some(Rule::SpawnMonsters), false),
        ] {
            let (registry, world, _channels) = scene(1);
            registry.set_overworld_time(18_000);
            registry.update_difficulty(|state| {
                state.value = Difficulty::Hard;
                true
            });
            if let Some(rule) = rule {
                registry.rules.set(rule, 0);
            }
            let pos = [40.5, -60.0, 8.5];
            registry.spawn_creature("minecraft:zombie", pos).unwrap();
            for _ in 0..40 {
                change(&registry, |zombie| {
                    zombie.hunt.call = Some(Quarry::Player(1));
                });
                run(&registry, &world, 1);
            }
            assert_eq!(registry.creatures.lock().herd.len() > 1, come, "{rule:?}");
        }
    }

    #[test]
    fn deux_vaches_en_amour_donnent_un_petit_visible_et_des_points() {
        let (registry, world, mut channels) = scene(2);
        for x in [4.5, 7.5] {
            let pos = [x, -60.0, 4.5];
            registry.spawn_creature("minecraft:cow", pos).unwrap();
        }
        for slot in 0..2 {
            let mut store = registry.creatures.lock();
            let cow = store.herd.get_mut(slot).unwrap();
            cow.love = 600;
            (cow.marks.coat.skin, cow.marks.coat.tone) = (2, 1);
        }
        let born = (0..300).any(|_| {
            run(&registry, &world, 1);
            registry.creatures.lock().herd.len() == 3
        });
        assert!(born);
        let coat = registry.creatures.lock().herd.get(2).unwrap().marks.coat;
        assert_eq!((coat.skin, coat.tone), (2, 0));
        seen(&mut channels);
        run(&registry, &world, 1);
        let shown = seen(&mut channels);
        assert!(ids(&shown).contains(&play_cb::ADD_ENTITY));
        assert!((1..=7).contains(&registry.orbs.points()));
        let store = registry.creatures.lock();
        let of = |slot| store.herd.get(slot).unwrap();
        assert!(
            [0, 1]
                .iter()
                .all(|&slot| of(slot).age > 5_990 && of(slot).love == 0)
        );
        assert_eq!(of(2).age, -23_999);
        for (slot, link) in store.links.iter().enumerate() {
            assert_eq!(of(slot).id, link.presence.id());
        }
    }

    #[test]
    fn la_poule_d_un_petit_zombie_ne_pond_pas_et_vaut_dix_points() {
        let (registry, world, _channels) = scene(1);
        registry
            .spawn_creature("minecraft:chicken", GROUND)
            .unwrap();
        change(&registry, |creature| {
            creature.egg = 3;
            creature.lasting = false;
        });
        run(&registry, &world, 10);
        assert_eq!(registry.items.stacks(), []);
        change(&registry, |creature| {
            creature.credit = Some(Credit { player: 1, left: 9 });
            creature.health = 0.0;
            let mut toll = Toll {
                notes: &mut Vec::new(),
                dice: &mut Random::seeded(1),
                sequences: &registry.sequences,
                yields: true,
            };
            perish(creature, &Hit::of(damage::GENERIC, 0.0), &mut toll);
            let orbs = toll.notes.iter().filter_map(|note| match note {
                Note::Orb { value, .. } => Some(*value),
                _ => None,
            });
            assert_eq!(orbs.sum::<i32>(), 10);
        });
    }

    #[test]
    fn un_creeper_part_au_tick_ou_il_explose_et_son_souffle_attend_le_suivant() {
        for (charged, power) in [(false, 3.0), (true, 6.0)] {
            let (registry, world, mut channels) = scene(1);
            let creeper = registry.spawn_creature("minecraft:creeper", GROUND);
            let creeper = creeper.unwrap();
            change(&registry, |creature| {
                creature.fuse.lit = true;
                creature.fuse.charged = charged;
            });
            run(&registry, &world, 29);
            assert!(registry.blasts.lock().unwrap().is_empty());
            assert_eq!(registry.creatures.lock().herd.len(), 1);
            packets(&mut channels[0]);
            run(&registry, &world, 1);
            let last = ids(&packets(&mut channels[0]));
            assert_eq!(last, [play_cb::REMOVE_ENTITIES], "il part sans mourir");
            assert_eq!(registry.creatures.lock().herd.len(), 0);
            assert!(registry.creatures.foe(creeper).is_some());
            let [blast] = std::mem::take(&mut *registry.blasts.lock().unwrap())
                .try_into()
                .ok()
                .unwrap();
            assert_eq!((blast.center, blast.power), (GROUND, power));
            assert_eq!((blast.by, blast.beheads), (Some(creeper), charged));
            run(&registry, &world, 1);
            assert!(registry.blasts.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn une_poule_pond_un_oeuf_a_l_heure_dite() {
        let (registry, world, _channels) = scene(1);
        registry
            .spawn_creature("minecraft:chicken", GROUND)
            .unwrap();
        change(&registry, |creature| creature.egg = 3);
        run(&registry, &world, 2);
        assert_eq!(registry.items.stacks(), []);
        run(&registry, &world, 1);
        let egg = item_id_of_name("minecraft:egg").unwrap();
        assert_eq!(registry.items.stacks(), [ItemStack::new(egg, 1)]);
        let store = registry.creatures.lock();
        assert!((6_000..12_000).contains(&store.herd.get(0).unwrap().egg));
    }

    #[test]
    #[ignore = "mesure de cout, a lancer en release avec --ignored --nocapture"]
    fn cout_d_une_poursuite() {
        const TICKS: usize = 1200;
        for (label, name, mode, turning) in [
            ("vaches", "minecraft:cow", 0, true),
            ("zombies sans cible", "minecraft:zombie", 1, true),
            ("zombies et joueur qui tourne", "minecraft:zombie", 0, true),
            ("zombies et joueur immobile", "minecraft:zombie", 0, false),
            ("araignees sans cible", "minecraft:spider", 1, true),
            (
                "araignees et joueur qui tourne",
                "minecraft:spider",
                0,
                true,
            ),
            ("araignees et joueur immobile", "minecraft:spider", 0, false),
            ("creepers sans cible", "minecraft:creeper", 1, true),
            (
                "creepers et joueur qui tourne",
                "minecraft:creeper",
                0,
                true,
            ),
            ("creepers et joueur immobile", "minecraft:creeper", 0, false),
            ("squelettes sans cible", "minecraft:skeleton", 1, true),
            (
                "squelettes et joueur qui tourne",
                "minecraft:skeleton",
                0,
                true,
            ),
            (
                "squelettes et joueur immobile",
                "minecraft:skeleton",
                0,
                false,
            ),
            ("cavalieres sans cible", "minecraft:spider", 1, true),
            (
                "cavalieres et joueur qui tourne",
                "minecraft:spider",
                0,
                true,
            ),
            (
                "cavalieres et joueur immobile",
                "minecraft:spider",
                0,
                false,
            ),
        ] {
            let (registry, world, mut channels) = scene(1);
            registry.set_overworld_time(NIGHT);
            registry.set_gamemode(1, mode);
            let mut dice = Random::seeded(7);
            let ridden = label.starts_with("cavalieres");
            let (spread, radius) = if ridden || name == "minecraft:skeleton" {
                (24.0, 4.0)
            } else {
                (72.0, 16.0)
            };
            for _ in 0..if ridden { 100 } else { 200 } {
                let mut side = || dice.double() * spread - spread / 2.0 + 5.0;
                let pos = [side(), -60.0, side()];
                registry.spawn_creature(name, pos).unwrap();
            }
            for mount in 0..if ridden { 100 } else { 0 } {
                let own = Random::seeded(mount as i64);
                let store = &mut *registry.creatures.lock();
                let pos = store.herd.get(mount).unwrap().pos;
                let rider = Creature::new(&SKELETON, pos, 0.0, own);
                let rider = store.enter(rider, None).unwrap();
                store.herd.seat(rider, mount);
            }
            for slot in 0..200 {
                let mut store = registry.creatures.lock();
                let one = store.herd.get_mut(slot).unwrap();
                one.fuse.length = i32::MAX;
                if one.species.habits.archer {
                    one.wear(MAIN_HAND, piece("bow"));
                }
            }
            let mut costs = Vec::new();
            let mut chasing = 0;
            for now in 0..TICKS {
                let angle = if turning { now as f64 / 80.0 } else { 0.0 };
                let (x, z) = (4.5 + radius * angle.cos(), 4.5 + radius * angle.sin());
                registry.set_position(1, x, -60.0, z, true);
                let start = std::time::Instant::now();
                registry.arrows.tick(&registry, &world);
                run(&registry, &world, 1);
                costs.push(start.elapsed().as_secs_f64() * 1000.0);
                packets(&mut channels[0]);
                let mut store = registry.creatures.lock();
                for slot in 0..store.herd.len() {
                    let one = store.herd.get_mut(slot).unwrap();
                    one.health = one.most_health();
                    chasing += usize::from(now >= 200 && one.hunt.quarry.is_some());
                }
            }
            let costs = &mut costs[200..];
            let (count, chasing) = (registry.creatures.lock().herd.len(), chasing / costs.len());
            costs.sort_by(f64::total_cmp);
            let mean = costs.iter().sum::<f64>() / costs.len() as f64;
            println!(
                "{count} {label}, {chasing} en chasse : moyenne {mean:.2} ms, mediane {:.2} ms, 99e centile {:.2} ms, pire {:.2} ms",
                costs[costs.len() / 2],
                costs[costs.len() * 99 / 100],
                costs[costs.len() - 1]
            );
        }
    }

    #[test]
    #[ignore = "mesure de cout, a lancer en release avec --ignored --nocapture"]
    fn cout_d_un_tick() {
        const TICKS: usize = 400;
        for count in [100, 500, 2000] {
            for push in [0.0, 0.12] {
                let (registry, world, _channels) = scene(2);
                let mut dice = Random::seeded(7);
                for index in 0..count {
                    let kind = ["cow", "pig", "sheep", "chicken"][index % 4];
                    let mut side = || dice.double() * 72.0 - 31.0;
                    let pos = [side(), -60.0, side()];
                    let name = format!("minecraft:{kind}");
                    registry.spawn_creature(&name, pos).unwrap();
                }
                run(&registry, &world, 100);
                let mut costs = Vec::new();
                for now in 0..TICKS {
                    for slot in 0..count {
                        let mut store = registry.creatures.lock();
                        if let Some(creature) = store.herd.get_mut(slot) {
                            let heading = slot as f64 * 2.4 + now as f64 / 20.0;
                            creature.velocity[0] += push * heading.sin();
                            creature.velocity[2] += push * heading.cos();
                        }
                    }
                    let start = std::time::Instant::now();
                    run(&registry, &world, 1);
                    costs.push(start.elapsed().as_secs_f64() * 1000.0);
                }
                costs.sort_by(f64::total_cmp);
                let mean = costs.iter().sum::<f64>() / TICKS as f64;
                let left = registry.creatures.lock().herd.len();
                println!(
                    "{count} creatures ({left} a la fin), poussee {push} : moyenne {mean:.2} ms, mediane {:.2} ms, 99e centile {:.2} ms",
                    costs[TICKS / 2],
                    costs[TICKS * 99 / 100]
                );
            }
        }
    }
}
