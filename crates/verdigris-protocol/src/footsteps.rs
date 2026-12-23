use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::blocks::{block_id_of_name, block_of_state};

#[derive(Debug, PartialEq)]
pub struct Footstep {
    pub sound: String,
    pub volume: f32,
    pub pitch: f32,
}

#[derive(Deserialize)]
struct RawFootsteps {
    footsteps: Vec<(String, f32, f32, Vec<String>)>,
}

pub fn footstep(state: i32) -> Option<&'static Footstep> {
    static TABLE: OnceLock<(Vec<Footstep>, HashMap<i32, usize>)> = OnceLock::new();
    let (footsteps, ranks) = TABLE.get_or_init(|| {
        let raw: RawFootsteps = serde_json::from_str(include_str!("../data/26.3/footsteps.json"))
            .expect("embedded 26.3/footsteps.json is valid");
        let (mut footsteps, mut ranks) = (Vec::new(), HashMap::new());
        for (sound, volume, pitch, blocks) in raw.footsteps {
            for name in blocks {
                let block = block_id_of_name(&format!("minecraft:{name}"));
                let block = block.unwrap_or_else(|| panic!("footsteps.json: bloc {name} inconnu"));
                ranks.insert(block, footsteps.len());
            }
            footsteps.push(Footstep {
                sound: format!("minecraft:{sound}"),
                volume,
                pitch,
            });
        }
        (footsteps, ranks)
    });
    footsteps.get(*ranks.get(&block_of_state(state))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{EXPECTED_STATE_COUNT, default_state_of_name};
    use crate::static_registries::{SOUND_EVENT_REGISTRY, static_registry_id};

    #[test]
    fn chaque_bloc_a_un_bruit_de_pas_du_registre() {
        for state in 0..EXPECTED_STATE_COUNT {
            let sound = &footstep(state).unwrap().sound;
            assert!(
                static_registry_id(SOUND_EVENT_REGISTRY, sound).is_some(),
                "{sound}"
            );
        }
        let heard = |name: &str| {
            let state = default_state_of_name(&format!("minecraft:{name}")).unwrap();
            let Footstep {
                sound,
                volume,
                pitch,
            } = footstep(state).unwrap();
            (sound.as_str(), *volume, *pitch)
        };
        assert_eq!(
            heard("grass_block"),
            ("minecraft:block.grass.step", 1.0, 1.0)
        );
        assert_eq!(heard("anvil"), ("minecraft:block.anvil.step", 0.3, 1.0));
        assert_eq!(
            heard("emerald_block"),
            ("minecraft:block.metal.step", 1.0, 1.5)
        );
    }
}
