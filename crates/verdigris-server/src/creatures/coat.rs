use std::sync::OnceLock;

use verdigris_protocol::{EntityDataValue, tag_ids};

use super::random::Dice;

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const COLD_BIOMES: &str = "minecraft:spawns_cold_variant_farm_animals";
const WARM_BIOMES: &str = "minecraft:spawns_warm_variant_farm_animals";
const SHORN: u8 = 16;
const WOOL_INDEX: u8 = 18;
const WOOL_ODDS: i32 = 100;
const PINK_ODDS: i32 = 500;

const WHITE: u8 = 0;
const PINK: u8 = 6;
const GRAY: u8 = 7;
const LIGHT_GRAY: u8 = 8;
const BROWN: u8 = 12;
const BLACK: u8 = 15;

#[cfg(test)]
pub(crate) const SKINS: [&str; 3] = ["cold", "temperate", "warm"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Climate {
    Cold,
    Temperate,
    Warm,
}

impl Climate {
    pub(crate) fn of(biome: u16) -> Self {
        static TABLE: OnceLock<[&[i32]; 2]> = OnceLock::new();
        let [cold, warm] = TABLE.get_or_init(|| {
            [COLD_BIOMES, WARM_BIOMES].map(|tag| tag_ids(BIOME_REGISTRY, tag).unwrap_or_default())
        });
        if cold.contains(&i32::from(biome)) {
            Climate::Cold
        } else if warm.contains(&i32::from(biome)) {
            Climate::Warm
        } else {
            Climate::Temperate
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Slot {
    pub(crate) index: u8,
    pub(crate) serializer: u8,
}

impl Slot {
    fn holding(&self, id: u8) -> (u8, EntityDataValue) {
        let value = EntityDataValue::Registered {
            serializer: self.serializer,
            id: i32::from(id),
        };
        (self.index, value)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Attire {
    Skinned {
        skin: Slot,
        tone: Slot,
        tones: &'static [&'static str],
        usual: u8,
    },
    Woolly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Coat {
    pub(crate) skin: u8,
    pub(crate) tone: u8,
    pub(crate) wool: u8,
    pub(crate) shorn: bool,
}

impl Attire {
    pub(crate) fn plain(&self) -> Coat {
        Coat {
            skin: Climate::Temperate as u8,
            tone: match self {
                Attire::Skinned { usual, .. } => *usual,
                Attire::Woolly => 0,
            },
            wool: WHITE,
            shorn: false,
        }
    }

    pub(crate) fn pick(&self, climate: Climate, dice: &mut impl Dice) -> Coat {
        let plain = self.plain();
        match self {
            Attire::Skinned { tones, .. } => {
                dice.bounded(1);
                Coat {
                    skin: climate as u8,
                    tone: dice.bounded(tones.len() as i32) as u8,
                    ..plain
                }
            }
            Attire::Woolly => Coat {
                wool: fleece(climate, dice),
                ..plain
            },
        }
    }

    pub(crate) fn data(&self, coat: &Coat) -> [Option<(u8, EntityDataValue)>; 2] {
        match self {
            Attire::Skinned { skin, tone, .. } => {
                [Some(skin.holding(coat.skin)), Some(tone.holding(coat.tone))]
            }
            Attire::Woolly => {
                let shorn = if coat.shorn { SHORN } else { 0 };
                let wool = EntityDataValue::Byte((coat.wool | shorn) as i8);
                [Some((WOOL_INDEX, wool)), None]
            }
        }
    }
}

fn fleece(climate: Climate, dice: &mut impl Dice) -> u8 {
    let [first, second, third, fourth, usual] = match climate {
        Climate::Temperate => [BLACK, GRAY, LIGHT_GRAY, BROWN, WHITE],
        Climate::Warm => [GRAY, LIGHT_GRAY, WHITE, BLACK, BROWN],
        Climate::Cold => [LIGHT_GRAY, GRAY, WHITE, BROWN, BLACK],
    };
    match dice.bounded(WOOL_ODDS) {
        0..5 => first,
        5..10 => second,
        10..15 => third,
        15..18 => fourth,
        _ if dice.bounded(PINK_ODDS) == PINK_ODDS - 1 => PINK,
        _ => usual,
    }
}
