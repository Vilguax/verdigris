use std::collections::HashMap;
use std::sync::Arc;

use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    EntityAppearance, EntitySnapshot, TrackedState, World, chunk_coord, frame_entity_pass,
    remove_entities_payload, set_entity_motion_payload,
};

use crate::item_physics::{Body, cell};
use crate::registry::{OutboundSender, Watcher, allocate_entity_id};
use crate::teleport::next_rand;
use crate::{compression, frame_arc, push_frame};

const TRACK_RANGE: f64 = 96.0;
const SHOT_TRACK_RANGE: f64 = 64.0;
const WIDE_TRACK_RANGE: f64 = 160.0;
const UPDATE_INTERVAL: i32 = 20;
const LIVELY_INTERVAL: i32 = 3;
const MOTION_EPSILON_SQUARED: f64 = 1.0e-7;

struct Viewer {
    sender: OutboundSender,
    since: u64,
}

pub struct Presence {
    id: i32,
    uuid: u128,
    entity_type: i32,
    data: i32,
    range: f64,
    interval: i32,
    look: Look,
    tracked: TrackedState,
    sent_pos: [f64; 3],
    sent_velocity: [f64; 3],
    viewers: HashMap<i32, Viewer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub yaw: f32,
    pub pitch: f32,
    pub head: f32,
}

pub fn unit(rng: &mut u64) -> f64 {
    (next_rand(rng) >> 11) as f64 / (1u64 << 53) as f64
}

pub fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum()
}

pub fn surroundings_loaded(body: &Body, world: &World) -> bool {
    let reach = body
        .bounds()
        .expand_towards(body.velocity)
        .inflate([2.0, 0.0, 2.0]);
    (cell(reach.min[0]) >> 4..=cell(reach.max[0]) >> 4).all(|x| {
        (cell(reach.min[2]) >> 4..=cell(reach.max[2]) >> 4).all(|z| world.is_chunk_loaded(x, z))
    })
}

fn snapshot(body: &Body, look: Look) -> EntitySnapshot {
    let [x, y, z] = body.pos;
    EntitySnapshot {
        x,
        y,
        z,
        yaw: look.yaw,
        pitch: look.pitch,
        head_yaw: look.head,
        on_ground: body.on_ground,
    }
}

fn random_uuid(rng: &mut u64) -> u128 {
    let uuid = (u128::from(next_rand(rng)) << 64) | u128::from(next_rand(rng));
    uuid & !(0xF << 76) & !(0x3 << 62) | (0x4 << 76) | (0x2 << 62)
}

impl Presence {
    pub fn new(entity_type: i32, body: &Body, rng: &mut u64) -> Self {
        let uuid = random_uuid(rng);
        let look = Look {
            yaw: (unit(rng) * 360.0) as f32,
            ..Look::default()
        };
        Presence::facing(entity_type, uuid, look, body)
    }

    pub fn upright(entity_type: i32, data: i32, interval: i32, body: &Body, rng: &mut u64) -> Self {
        Presence {
            data,
            interval,
            range: WIDE_TRACK_RANGE,
            ..Presence::facing(entity_type, random_uuid(rng), Look::default(), body)
        }
    }

    pub fn lively(entity_type: i32, range: f64, look: Look, body: &Body, rng: &mut u64) -> Self {
        Presence {
            range,
            interval: LIVELY_INTERVAL,
            ..Presence::facing(entity_type, random_uuid(rng), look, body)
        }
    }

    pub fn shot(entity_type: i32, owner: i32, look: Look, body: &Body, rng: &mut u64) -> Self {
        let shot = Presence::facing(entity_type, random_uuid(rng), look, body);
        Presence {
            data: owner,
            range: SHOT_TRACK_RANGE,
            tracked: shot.tracked.insistent(),
            ..shot
        }
    }

    fn facing(entity_type: i32, uuid: u128, look: Look, body: &Body) -> Self {
        let id = allocate_entity_id();
        Presence {
            id,
            uuid,
            entity_type,
            data: 0,
            range: TRACK_RANGE,
            interval: UPDATE_INTERVAL,
            look,
            tracked: TrackedState::new(id, &snapshot(body, look)),
            sent_pos: body.pos,
            sent_velocity: body.velocity,
            viewers: HashMap::new(),
        }
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    pub fn uuid(&self) -> u128 {
        self.uuid
    }

    pub fn identify(&mut self, uuid: u128) {
        self.uuid = uuid;
    }

    pub fn turn(&mut self, look: Look) {
        self.look = look;
    }

    pub fn removal_frame(&self) -> Option<Arc<[u8]>> {
        frame_arc(
            play_cb::REMOVE_ENTITIES,
            &remove_entities_payload(&[self.id]),
        )
    }

    pub fn broadcast(&self, frame: Option<Arc<[u8]>>) {
        self.broadcast_except(None, frame);
    }

    pub fn broadcast_except(&self, excluded: Option<i32>, frame: Option<Arc<[u8]>>) {
        let Some(frame) = frame else {
            return;
        };
        for (&viewer, link) in &self.viewers {
            if Some(viewer) != excluded {
                push_frame(std::slice::from_ref(&link.sender), &frame);
            }
        }
    }

    pub fn demand_exact(&mut self) {
        self.tracked.demand_exact();
    }

    pub fn is_shown_to(&self, viewer: i32, now: u64) -> bool {
        self.viewers
            .get(&viewer)
            .is_some_and(|link| link.since < now)
    }

    fn arrival(&self, data: Option<Arc<[u8]>>) -> Arc<[u8]> {
        let appearance = EntityAppearance {
            entity_id: self.id,
            uuid: self.uuid,
            entity_type: self.entity_type,
            pos: self.sent_pos,
            velocity: self.sent_velocity,
            pitch: self.tracked.base_pitch_byte(),
            yaw: self.tracked.base_yaw_byte(),
            head_yaw: self.tracked.base_head_byte(),
            data: self.data,
        };
        [
            frame_arc(play_cb::BUNDLE_DELIMITER, &[]),
            frame_arc(play_cb::ADD_ENTITY, &appearance.payload()),
            data,
            frame_arc(play_cb::BUNDLE_DELIMITER, &[]),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .concat()
        .into()
    }

    pub fn update_viewers(
        &mut self,
        body: &Body,
        watchers: &[Watcher<'_>],
        tick: u64,
        data: impl Fn(i32) -> Option<Arc<[u8]>>,
    ) -> bool {
        let [x, _, z] = body.pos;
        let chunk = (chunk_coord(x), chunk_coord(z));
        let mut simulated = false;
        let mut spawn = None;
        self.viewers
            .retain(|viewer, _| watchers.iter().any(|w| w.entity_id == *viewer));
        for watcher in watchers {
            let loaded = watcher.sent_chunks.contains(&chunk);
            simulated |= watcher.simulates(chunk);
            let (dx, dz) = (watcher.x - x, watcher.z - z);
            let sees = loaded && dx * dx + dz * dz <= self.range * self.range;
            if sees && !self.viewers.contains_key(&watcher.entity_id) {
                let arrival = spawn.get_or_insert_with(|| self.arrival(data(self.id)));
                push_frame(std::slice::from_ref(watcher.sender), arrival);
                self.viewers.insert(
                    watcher.entity_id,
                    Viewer {
                        sender: watcher.sender.clone(),
                        since: tick,
                    },
                );
            } else if !sees
                && self.viewers.remove(&watcher.entity_id).is_some()
                && let Some(frame) = self.removal_frame()
            {
                push_frame(std::slice::from_ref(watcher.sender), &frame);
            }
        }
        simulated
    }

    pub fn synchronize(&mut self, body: &Body, forced: bool) {
        let due = forced || self.tracked.is_due(self.interval);
        let mut raw = Vec::new();
        if due {
            let velocity = body.velocity;
            let drift = distance_squared(velocity, self.sent_velocity);
            if drift > MOTION_EPSILON_SQUARED || (drift > 0.0 && velocity == [0.0; 3]) {
                self.sent_velocity = velocity;
                self.tell_motion(velocity);
            }
        }
        self.tracked
            .advance(due, &snapshot(body, self.look), &mut raw);
        if !raw.is_empty() {
            self.sent_pos = body.pos;
        }
        self.pass_on(&raw);
    }

    pub fn tell_motion(&self, velocity: [f64; 3]) {
        self.broadcast(frame_arc(
            play_cb::SET_ENTITY_MOTION,
            &set_entity_motion_payload(self.id, velocity),
        ));
    }

    pub fn synchronize_seated(&mut self, body: &Body, forced: bool) {
        let due = forced || self.tracked.is_due(self.interval);
        let mut raw = Vec::new();
        let seen = snapshot(body, self.look);
        self.tracked.advance_seated(due, &seen, &mut raw);
        if due {
            self.sent_pos = body.pos;
        }
        self.pass_on(&raw);
    }

    fn pass_on(&self, raw: &[u8]) {
        if !raw.is_empty() {
            let framed = frame_entity_pass(raw, compression::threshold());
            self.broadcast(Some(Arc::from(framed.into_boxed_slice())));
        }
    }
}

#[cfg(test)]
pub mod scene {
    use std::collections::HashSet;

    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use verdigris_protocol::{World, decode_compressed_frame, read_var_int};

    use crate::compression;
    use crate::registry::{Outbound, PlayerRegistry};

    pub fn scene(viewers: i32) -> (PlayerRegistry, World, Vec<UnboundedReceiver<Outbound>>) {
        let registry = PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 0);
        let world = World::flat().unwrap();
        let mut sent = HashSet::new();
        for x in -2..=2 {
            for z in -2..=2 {
                world.chunk(x, z);
                sent.insert((x, z));
            }
        }
        let mut channels = Vec::new();
        for index in 1..=viewers {
            let uuid = index as u128;
            let (sender, receiver) = unbounded_channel();
            registry.register(
                uuid,
                index,
                (0.5, -60.0, 0.5),
                format!("Joueur{index}"),
                1,
                0,
                sender,
            );
            registry.update_sent_chunks(uuid, &sent);
            registry.activate(uuid);
            channels.push(receiver);
        }
        (registry, world, channels)
    }

    pub fn packets(channel: &mut UnboundedReceiver<Outbound>) -> Vec<(i32, Vec<u8>)> {
        let mut found = Vec::new();
        while let Ok(outbound) = channel.try_recv() {
            let Outbound::Frame(bytes) = outbound else {
                continue;
            };
            let mut rest = &bytes[..];
            while let Some((body, used)) =
                decode_compressed_frame(rest, compression::threshold()).unwrap()
            {
                rest = &rest[used..];
                let (id, read) = read_var_int(&body).unwrap().unwrap();
                found.push((id, body[read..].to_vec()));
            }
        }
        found
    }

    pub fn ids(found: &[(i32, Vec<u8>)]) -> Vec<i32> {
        found.iter().map(|(id, _)| *id).collect()
    }
}
