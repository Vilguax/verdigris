use verdigris_protocol::survival::{
    SOUND_SOURCE_BLOCKS, SOUND_SOURCE_PLAYERS, SoundAt, packet_ids, sound_payload,
};
use verdigris_protocol::{BlockPos, SOUND_EVENT_REGISTRY, static_registry_id};

use crate::player::UseItemResult;
use crate::teleport::next_rand;
use crate::{Session, frame_arc, push_frame};

const SOUND_RANGE: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Splash {
    Filled { lava: bool },
    Emptied { lava: bool, at: BlockPos },
}

impl Splash {
    fn sound(self) -> &'static str {
        match self {
            Splash::Filled { lava: false } => "minecraft:item.bucket.fill",
            Splash::Filled { lava: true } => "minecraft:item.bucket.fill_lava",
            Splash::Emptied { lava: false, .. } => "minecraft:item.bucket.empty",
            Splash::Emptied { lava: true, .. } => "minecraft:item.bucket.empty_lava",
        }
    }
}

pub(crate) fn announce(session: &mut Session<'_>, result: &UseItemResult) {
    let UseItemResult::Respond(response) = result else {
        return;
    };
    let Some(splash) = response.splash else {
        return;
    };
    let Some(event_id) = static_registry_id(SOUND_EVENT_REGISTRY, splash.sound()) else {
        return;
    };
    let (source, (x, y, z)) = match splash {
        Splash::Filled { .. } => (SOUND_SOURCE_PLAYERS, session.player.pos),
        Splash::Emptied { at, .. } => {
            let middle = |block| f64::from(block) + 0.5;
            (
                SOUND_SOURCE_BLOCKS,
                (middle(at.x), middle(at.y), middle(at.z)),
            )
        }
    };
    let sound = SoundAt {
        event_id,
        source,
        pos: [x, y, z],
        volume: 1.0,
        pitch: 1.0,
        seed: next_rand(&mut session.rng) as i64,
    };
    let near = session
        .registry
        .players_within((x, y, z), SOUND_RANGE, session.uuid);
    if let Some(frame) = frame_arc(packet_ids::clientbound::SOUND, &sound_payload(&sound)) {
        push_frame(&near, &frame);
    }
}
