use super::habits::{self, Habits};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Build {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) eye: f32,
}

#[derive(Debug)]
pub(crate) struct Voice {
    pub(crate) idle: &'static str,
    pub(crate) hurt: &'static str,
    pub(crate) death: &'static str,
    pub(crate) step: &'static str,
}

#[derive(Debug)]
pub(crate) struct Species {
    pub(crate) name: &'static str,
    pub(crate) adult: Build,
    pub(crate) young: Build,
    pub(crate) health: f32,
    pub(crate) volume: f32,
    pub(crate) voice: Voice,
    pub(crate) young_voice: Voice,
    pub(crate) flutters: bool,
    pub(crate) habits: &'static Habits,
}

const COW_VOICE: Voice = Voice {
    idle: "minecraft:entity.cow.ambient",
    hurt: "minecraft:entity.cow.hurt",
    death: "minecraft:entity.cow.death",
    step: "minecraft:entity.cow.step",
};

const SHEEP_VOICE: Voice = Voice {
    idle: "minecraft:entity.sheep.ambient",
    hurt: "minecraft:entity.sheep.hurt",
    death: "minecraft:entity.sheep.death",
    step: "minecraft:entity.sheep.step",
};

pub(crate) static COW: Species = Species {
    name: "minecraft:cow",
    adult: Build {
        width: 0.9,
        height: 1.4,
        eye: 1.3,
    },
    young: Build {
        width: 0.45,
        height: 0.7,
        eye: 0.69,
    },
    health: 10.0,
    volume: 0.4,
    voice: COW_VOICE,
    young_voice: COW_VOICE,
    flutters: false,
    habits: &habits::COW,
};

pub(crate) static PIG: Species = Species {
    name: "minecraft:pig",
    adult: Build {
        width: 0.9,
        height: 0.9,
        eye: 0.9 * 0.85,
    },
    young: Build {
        width: 0.45,
        height: 0.45,
        eye: 0.40625,
    },
    health: 10.0,
    volume: 1.0,
    voice: Voice {
        idle: "minecraft:entity.pig.ambient",
        hurt: "minecraft:entity.pig.hurt",
        death: "minecraft:entity.pig.death",
        step: "minecraft:entity.pig.step",
    },
    young_voice: Voice {
        idle: "minecraft:entity.baby_pig.ambient",
        hurt: "minecraft:entity.baby_pig.hurt",
        death: "minecraft:entity.baby_pig.death",
        step: "minecraft:entity.baby_pig.step",
    },
    flutters: false,
    habits: &habits::PIG,
};

pub(crate) static SHEEP: Species = Species {
    name: "minecraft:sheep",
    adult: Build {
        width: 0.9,
        height: 1.3,
        eye: 1.235,
    },
    young: Build {
        width: 0.45,
        height: 0.65,
        eye: 0.65625,
    },
    health: 8.0,
    volume: 1.0,
    voice: SHEEP_VOICE,
    young_voice: SHEEP_VOICE,
    flutters: false,
    habits: &habits::SHEEP,
};

pub(crate) static CHICKEN: Species = Species {
    name: "minecraft:chicken",
    adult: Build {
        width: 0.4,
        height: 0.7,
        eye: 0.644,
    },
    young: Build {
        width: 0.3,
        height: 0.4,
        eye: 0.28125,
    },
    health: 4.0,
    volume: 1.0,
    voice: Voice {
        idle: "minecraft:entity.chicken.ambient",
        hurt: "minecraft:entity.chicken.hurt",
        death: "minecraft:entity.chicken.death",
        step: "minecraft:entity.chicken.step",
    },
    young_voice: Voice {
        idle: "minecraft:entity.baby_chicken.ambient",
        hurt: "minecraft:entity.baby_chicken.hurt",
        death: "minecraft:entity.baby_chicken.death",
        step: "minecraft:entity.baby_chicken.step",
    },
    flutters: true,
    habits: &habits::CHICKEN,
};

static ALL: [&Species; 4] = [&COW, &PIG, &SHEEP, &CHICKEN];

pub(crate) fn species_of_name(name: &str) -> Option<&'static Species> {
    ALL.into_iter().find(|species| species.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::{SOUND_EVENT_REGISTRY, static_registry_id};

    #[test]
    fn chaque_son_existe() {
        for species in ALL {
            for voice in [&species.voice, &species.young_voice] {
                for name in [voice.idle, voice.hurt, voice.death, voice.step] {
                    assert!(
                        static_registry_id(SOUND_EVENT_REGISTRY, name).is_some(),
                        "{name}"
                    );
                }
            }
            assert!(static_registry_id("minecraft:entity_type", species.name).is_some());
        }
    }
}
