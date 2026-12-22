use verdigris_protocol::BlockPos;
use verdigris_protocol::survival::{SOUND_SOURCE_BLOCKS, SOUND_SOURCE_PLAYERS};

use crate::Session;
use crate::player::UseItemResult;
use crate::sounds::{Noise, middle, play_to_others};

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
    let (source, at) = match splash {
        Splash::Filled { .. } => (SOUND_SOURCE_PLAYERS, session.player.pos.into()),
        Splash::Emptied { at, .. } => (SOUND_SOURCE_BLOCKS, middle(at)),
    };
    let noise = Noise {
        name: splash.sound(),
        source,
        at,
        pitch: 1.0,
    };
    play_to_others(session, &noise);
}
