use verdigris_protocol::entitydata::{
    SERIALIZER_CHICKEN_SOUND_VARIANT, SERIALIZER_CHICKEN_VARIANT, SERIALIZER_COW_SOUND_VARIANT,
    SERIALIZER_COW_VARIANT, SERIALIZER_PIG_SOUND_VARIANT, SERIALIZER_PIG_VARIANT,
};

use verdigris_protocol::survival::{SOUND_SOURCE_HOSTILE, SOUND_SOURCE_NEUTRAL};

use super::coat::{Attire, Slot};
use super::habits::{self, Habits};
use crate::attributes::Attribute::{
    self, Armor, AttackDamage, FollowRange, MaxHealth, MovementSpeed,
};
use crate::difficulty::Difficulty;

const RANGE: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nature {
    Animal,
    Monster,
}

impl Nature {
    pub(crate) fn silence(self) -> i32 {
        match self {
            Nature::Animal => -120,
            Nature::Monster => -80,
        }
    }

    pub(crate) fn source(self) -> i32 {
        match self {
            Nature::Animal => SOUND_SOURCE_NEUTRAL,
            Nature::Monster => SOUND_SOURCE_HOSTILE,
        }
    }

    pub(crate) fn seen_from(self) -> f64 {
        match self {
            Nature::Animal => 160.0,
            Nature::Monster => 128.0,
        }
    }

    pub(crate) fn swim(self) -> &'static str {
        match self {
            Nature::Animal => "minecraft:entity.generic.swim",
            Nature::Monster => "minecraft:entity.hostile.swim",
        }
    }

    pub(crate) fn splash(self) -> &'static str {
        match self {
            Nature::Animal => "minecraft:entity.generic.splash",
            Nature::Monster => "minecraft:entity.hostile.splash",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Build {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) eye: f32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Voice {
    pub(crate) idle: &'static str,
    pub(crate) hurt: &'static str,
    pub(crate) death: &'static str,
    pub(crate) step: &'static str,
    pub(crate) meal: Option<&'static str>,
}

#[derive(Debug)]
pub(crate) struct Species {
    pub(crate) name: &'static str,
    pub(crate) adult: Build,
    pub(crate) young: Build,
    pub(crate) nature: Nature,
    pub(crate) undead: bool,
    pub(crate) bases: &'static [(Attribute, f64)],
    pub(crate) volume: f32,
    pub(crate) voices: &'static [Voice],
    pub(crate) young_voice: Option<Voice>,
    pub(crate) flutters: bool,
    pub(crate) habits: &'static Habits,
    pub(crate) attire: Attire,
}

impl PartialEq for Species {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Species {
    pub(crate) fn base(&self, attribute: Attribute) -> f64 {
        let own = self.bases.iter().find(|(known, _)| *known == attribute);
        own.map_or(attribute.base(), |(_, base)| *base)
    }

    pub(crate) fn has_young(&self) -> bool {
        self.young != self.adult
    }

    pub(crate) fn is_barred(&self, difficulty: Difficulty) -> bool {
        self.nature == Nature::Monster && difficulty == Difficulty::Peaceful
    }

    pub(crate) fn voice(&'static self, young: bool, tone: u8) -> &'static Voice {
        match &self.young_voice {
            Some(voice) if young => voice,
            _ => self
                .voices
                .get(usize::from(tone))
                .unwrap_or(&self.voices[0]),
        }
    }
}

const COW_VOICES: [Voice; 2] = [
    Voice {
        idle: "minecraft:entity.cow.ambient",
        hurt: "minecraft:entity.cow.hurt",
        death: "minecraft:entity.cow.death",
        step: "minecraft:entity.cow.step",
        meal: None,
    },
    Voice {
        idle: "minecraft:entity.cow_moody.ambient",
        hurt: "minecraft:entity.cow_moody.hurt",
        death: "minecraft:entity.cow_moody.death",
        step: "minecraft:entity.cow_moody.step",
        meal: None,
    },
];

const PIG_VOICES: [Voice; 3] = [
    Voice {
        idle: "minecraft:entity.pig_big.ambient",
        hurt: "minecraft:entity.pig_big.hurt",
        death: "minecraft:entity.pig_big.death",
        step: "minecraft:entity.pig.step",
        meal: Some("minecraft:entity.pig_big.eat"),
    },
    Voice {
        idle: "minecraft:entity.pig.ambient",
        hurt: "minecraft:entity.pig.hurt",
        death: "minecraft:entity.pig.death",
        step: "minecraft:entity.pig.step",
        meal: Some("minecraft:entity.pig.eat"),
    },
    Voice {
        idle: "minecraft:entity.pig_mini.ambient",
        hurt: "minecraft:entity.pig_mini.hurt",
        death: "minecraft:entity.pig_mini.death",
        step: "minecraft:entity.pig.step",
        meal: Some("minecraft:entity.pig_mini.eat"),
    },
];

const SHEEP_VOICES: [Voice; 1] = [Voice {
    idle: "minecraft:entity.sheep.ambient",
    hurt: "minecraft:entity.sheep.hurt",
    death: "minecraft:entity.sheep.death",
    step: "minecraft:entity.sheep.step",
    meal: None,
}];

const CHICKEN_VOICES: [Voice; 2] = [
    Voice {
        idle: "minecraft:entity.chicken.ambient",
        hurt: "minecraft:entity.chicken.hurt",
        death: "minecraft:entity.chicken.death",
        step: "minecraft:entity.chicken.step",
        meal: None,
    },
    Voice {
        idle: "minecraft:entity.chicken_picky.ambient",
        hurt: "minecraft:entity.chicken_picky.hurt",
        death: "minecraft:entity.chicken_picky.death",
        step: "minecraft:entity.chicken.step",
        meal: None,
    },
];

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
    nature: Nature::Animal,
    undead: false,
    bases: &[
        (MaxHealth, 10.0),
        (MovementSpeed, 0.2_f32 as f64),
        (FollowRange, RANGE),
    ],
    volume: 0.4,
    voices: &COW_VOICES,
    young_voice: None,
    flutters: false,
    habits: &habits::COW,
    attire: Attire::Skinned {
        skin: Slot {
            index: 18,
            serializer: SERIALIZER_COW_VARIANT,
        },
        tone: Slot {
            index: 19,
            serializer: SERIALIZER_COW_SOUND_VARIANT,
        },
        tones: &["classic", "moody"],
        usual: 0,
    },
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
    nature: Nature::Animal,
    undead: false,
    bases: &[
        (MaxHealth, 10.0),
        (MovementSpeed, 0.25),
        (FollowRange, RANGE),
    ],
    volume: 1.0,
    voices: &PIG_VOICES,
    young_voice: Some(Voice {
        idle: "minecraft:entity.baby_pig.ambient",
        hurt: "minecraft:entity.baby_pig.hurt",
        death: "minecraft:entity.baby_pig.death",
        step: "minecraft:entity.baby_pig.step",
        meal: Some("minecraft:entity.baby_pig.eat"),
    }),
    flutters: false,
    habits: &habits::PIG,
    attire: Attire::Skinned {
        skin: Slot {
            index: 19,
            serializer: SERIALIZER_PIG_VARIANT,
        },
        tone: Slot {
            index: 20,
            serializer: SERIALIZER_PIG_SOUND_VARIANT,
        },
        tones: &["big", "classic", "mini"],
        usual: 1,
    },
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
    nature: Nature::Animal,
    undead: false,
    bases: &[
        (MaxHealth, 8.0),
        (MovementSpeed, 0.23_f32 as f64),
        (FollowRange, RANGE),
    ],
    volume: 1.0,
    voices: &SHEEP_VOICES,
    young_voice: None,
    flutters: false,
    habits: &habits::SHEEP,
    attire: Attire::Woolly,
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
    nature: Nature::Animal,
    undead: false,
    bases: &[
        (MaxHealth, 4.0),
        (MovementSpeed, 0.25),
        (FollowRange, RANGE),
    ],
    volume: 1.0,
    voices: &CHICKEN_VOICES,
    young_voice: Some(Voice {
        idle: "minecraft:entity.baby_chicken.ambient",
        hurt: "minecraft:entity.baby_chicken.hurt",
        death: "minecraft:entity.baby_chicken.death",
        step: "minecraft:entity.baby_chicken.step",
        meal: None,
    }),
    flutters: true,
    habits: &habits::CHICKEN,
    attire: Attire::Skinned {
        skin: Slot {
            index: 18,
            serializer: SERIALIZER_CHICKEN_VARIANT,
        },
        tone: Slot {
            index: 19,
            serializer: SERIALIZER_CHICKEN_SOUND_VARIANT,
        },
        tones: &["classic", "picky"],
        usual: 0,
    },
};

const ZOMBIE_VOICES: [Voice; 1] = [Voice {
    idle: "minecraft:entity.zombie.ambient",
    hurt: "minecraft:entity.zombie.hurt",
    death: "minecraft:entity.zombie.death",
    step: "minecraft:entity.zombie.step",
    meal: None,
}];

pub(crate) static ZOMBIE: Species = Species {
    name: "minecraft:zombie",
    adult: Build {
        width: 0.6,
        height: 1.95,
        eye: 1.74,
    },
    young: Build {
        width: 0.49,
        height: 0.98,
        eye: 0.775,
    },
    nature: Nature::Monster,
    undead: true,
    bases: &[
        (MaxHealth, 20.0),
        (MovementSpeed, 0.23_f32 as f64),
        (FollowRange, 35.0),
        (AttackDamage, 3.0),
        (Armor, 2.0),
    ],
    volume: 1.0,
    voices: &ZOMBIE_VOICES,
    young_voice: None,
    flutters: false,
    habits: &habits::ZOMBIE,
    attire: Attire::Bare,
};

const SPIDER_VOICES: [Voice; 1] = [Voice {
    idle: "minecraft:entity.spider.ambient",
    hurt: "minecraft:entity.spider.hurt",
    death: "minecraft:entity.spider.death",
    step: "minecraft:entity.spider.step",
    meal: None,
}];

const SPIDER_BUILD: Build = Build {
    width: 1.4,
    height: 0.9,
    eye: 0.65,
};

pub(crate) static SPIDER: Species = Species {
    name: "minecraft:spider",
    adult: SPIDER_BUILD,
    young: SPIDER_BUILD,
    nature: Nature::Monster,
    undead: false,
    bases: &[
        (MaxHealth, 16.0),
        (MovementSpeed, 0.3_f32 as f64),
        (FollowRange, RANGE),
        (AttackDamage, 2.0),
    ],
    volume: 1.0,
    voices: &SPIDER_VOICES,
    young_voice: None,
    flutters: false,
    habits: &habits::SPIDER,
    attire: Attire::Bare,
};

static ALL: [&Species; 6] = [&COW, &PIG, &SHEEP, &CHICKEN, &ZOMBIE, &SPIDER];

pub(crate) fn species_of_name(name: &str) -> Option<&'static Species> {
    ALL.into_iter().find(|species| species.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creatures::coat::SKINS;
    use verdigris_protocol::{SOUND_EVENT_REGISTRY, network_data, static_registry_id};

    #[test]
    fn chaque_son_existe() {
        for species in ALL {
            for voice in species.voices.iter().chain(&species.young_voice) {
                let sounds = [voice.idle, voice.hurt, voice.death, voice.step];
                let nature = [species.nature.swim(), species.nature.splash()];
                for name in sounds.into_iter().chain(voice.meal).chain(nature) {
                    assert!(
                        static_registry_id(SOUND_EVENT_REGISTRY, name).is_some(),
                        "{name}"
                    );
                }
            }
            assert!(static_registry_id("minecraft:entity_type", species.name).is_some());
        }
    }

    #[test]
    fn les_rangs_de_variante_et_de_voix_sont_ceux_du_registre() {
        for species in ALL {
            let Attire::Skinned { tones, .. } = species.attire else {
                continue;
            };
            assert_eq!(species.voices.len(), tones.len());
            for (names, suffix) in [(&SKINS[..], "variant"), (tones, "sound_variant")] {
                let id = format!("{}_{suffix}", species.name);
                let registry = network_data()
                    .registries
                    .iter()
                    .find(|registry| registry.id == id)
                    .unwrap();
                let known: Vec<String> = names
                    .iter()
                    .map(|name| format!("minecraft:{name}"))
                    .collect();
                assert_eq!(registry.entries, known);
            }
        }
    }
}
