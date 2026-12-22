use std::sync::Arc;

use verdigris_protocol::survival::{SoundAt, packet_ids, sound_payload};
use verdigris_protocol::{BlockPos, SOUND_EVENT_REGISTRY, static_registry_id};

use crate::teleport::next_rand;
use crate::{Session, frame_arc, push_frame};

pub(crate) const SOUND_RANGE: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Noise {
    pub(crate) name: &'static str,
    pub(crate) source: i32,
    pub(crate) at: [f64; 3],
    pub(crate) pitch: f32,
}

pub(crate) fn middle(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|block| f64::from(block) + 0.5)
}

pub(crate) fn frame(noise: &Noise, seed: i64) -> Option<Arc<[u8]>> {
    let sound = SoundAt {
        event_id: static_registry_id(SOUND_EVENT_REGISTRY, noise.name)?,
        source: noise.source,
        pos: noise.at,
        volume: 1.0,
        pitch: noise.pitch,
        seed,
    };
    frame_arc(packet_ids::clientbound::SOUND, &sound_payload(&sound))
}

pub(crate) fn play_to_others(session: &mut Session<'_>, noise: &Noise) {
    let seed = next_rand(&mut session.rng) as i64;
    let [x, y, z] = noise.at;
    let near = session
        .registry
        .players_within((x, y, z), SOUND_RANGE, session.uuid);
    if let Some(frame) = frame(noise, seed) {
        push_frame(&near, &frame);
    }
}
