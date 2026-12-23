use std::sync::OnceLock;

use verdigris_protocol::{EntityDataValue, item_id_of_name, item_name_of_id, tag_ids};

use super::random::{Dice, Random};
use crate::loot_creature::DYES;

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const COLD_BIOMES: &str = "minecraft:spawns_cold_variant_farm_animals";
const WARM_BIOMES: &str = "minecraft:spawns_warm_variant_farm_animals";
const SHORN: u8 = 16;
const WOOL_INDEX: u8 = 18;
const WOOL_ODDS: i32 = 100;
const PINK_ODDS: i32 = 500;

const WHITE: u8 = 0;
const ORANGE: u8 = 1;
const MAGENTA: u8 = 2;
const LIGHT_BLUE: u8 = 3;
const YELLOW: u8 = 4;
const LIME: u8 = 5;
const PINK: u8 = 6;
const GRAY: u8 = 7;
const LIGHT_GRAY: u8 = 8;
const CYAN: u8 = 9;
const PURPLE: u8 = 10;
const BLUE: u8 = 11;
const BROWN: u8 = 12;
const GREEN: u8 = 13;
const RED: u8 = 14;
const BLACK: u8 = 15;

const BLENDS: [([u8; 2], u8); 9] = [
    ([BLACK, WHITE], GRAY),
    ([GRAY, WHITE], LIGHT_GRAY),
    ([BLUE, WHITE], LIGHT_BLUE),
    ([GREEN, WHITE], LIME),
    ([RED, WHITE], PINK),
    ([RED, YELLOW], ORANGE),
    ([BLUE, GREEN], CYAN),
    ([BLUE, RED], PURPLE),
    ([PURPLE, PINK], MAGENTA),
];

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
    Bare,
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
                Attire::Woolly | Attire::Bare => 0,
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
            Attire::Bare => plain,
        }
    }

    pub(crate) fn inherit(
        &self,
        [mine, theirs]: [Coat; 2],
        own: &mut Random,
        shared: &mut Random,
    ) -> Coat {
        let plain = self.plain();
        match self {
            Attire::Skinned { .. } => Coat {
                skin: if own.boolean() {
                    mine.skin
                } else {
                    theirs.skin
                },
                ..plain
            },
            Attire::Woolly => Coat {
                wool: blend(mine.wool, theirs.wool).unwrap_or_else(|| {
                    if shared.boolean() {
                        mine.wool
                    } else {
                        theirs.wool
                    }
                }),
                ..plain
            },
            Attire::Bare => plain,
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
            Attire::Bare => [None, None],
        }
    }
}

pub(crate) fn wool_of_dye(item: i32) -> Option<u8> {
    let name = item_name_of_id(item)?.strip_prefix("minecraft:")?;
    let color = name.strip_suffix("_dye")?;
    let rank = DYES.iter().position(|dye| *dye == color)?;
    u8::try_from(rank).ok()
}

pub(crate) fn wool_item(wool: u8) -> Option<i32> {
    let color = DYES.get(usize::from(wool))?;
    item_id_of_name(&format!("minecraft:{color}_wool"))
}

fn blend(mine: u8, theirs: u8) -> Option<u8> {
    let made = |(pair, _): &&([u8; 2], u8)| *pair == [mine, theirs] || *pair == [theirs, mine];
    BLENDS.iter().find(made).map(|(_, blend)| *blend)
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

#[cfg(test)]
mod tests {
    use super::super::species::{COW, SHEEP};
    use super::*;

    fn heir(attire: &Attire, parents: [Coat; 2], seed: i64) -> (Coat, [bool; 2]) {
        let fresh = Random::seeded(seed);
        let (mut own, mut shared) = (fresh.clone(), fresh.clone());
        let coat = attire.inherit(parents, &mut own, &mut shared);
        (
            coat,
            [own, shared].map(|dice| dice.state() != fresh.state()),
        )
    }

    #[test]
    fn deux_laines_qui_se_melangent_ne_tirent_rien() {
        let sheep = SHEEP.attire.plain();
        for ([first, second], blend) in BLENDS {
            for [mine, theirs] in [[first, second], [second, first]] {
                let parents = [mine, theirs].map(|wool| Coat { wool, ..sheep });
                let (coat, drawn) = heir(&SHEEP.attire, parents, 1);
                assert_eq!((coat.wool, drawn), (blend, [false; 2]));
            }
        }
    }

    #[test]
    fn sinon_un_parent_est_tire_au_sort() {
        let shorn = Coat {
            wool: BROWN,
            shorn: true,
            ..SHEEP.attire.plain()
        };
        let sheep = [shorn, Coat { wool: RED, ..shorn }];
        let cows = [0, 2].map(|skin| Coat {
            skin,
            tone: 1,
            ..COW.attire.plain()
        });
        let mut found = [[0; 2]; 2];
        for seed in (0..64).map(|rank| rank << 40) {
            let (coat, drawn) = heir(&SHEEP.attire, sheep, seed);
            assert_eq!((coat.shorn, drawn), (false, [false, true]));
            found[0][usize::from(coat.wool == RED)] += 1;
            let (coat, drawn) = heir(&COW.attire, cows, seed);
            assert_eq!((coat.tone, drawn), (0, [true, false]));
            found[1][usize::from(coat.skin == 2)] += 1;
        }
        assert!(found.as_flattened().iter().all(|&count| count > 10));
    }
}
