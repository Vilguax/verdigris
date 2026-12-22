use std::sync::LazyLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::{AIR_STATE, BlockPos, WORLD_MAX_Y, block_of_state};

use super::empty;
use super::kinds::{Kinds, aged, named, number, text, with};
use crate::simulation::level::{CLIENTS, Level, PLACE};
use crate::simulation::light::Reading;

const GROWING_LIGHT: u8 = 9;
const LIVING_LIGHT: u8 = 8;
const TALL_PITCHER: i32 = 3;
const FERTILE_SPEED: f32 = 25.0;

static SUPPORTS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#supports_crops"]));
static GROWS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#grows_crops"]));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Crop {
    Field { ripe: i32 },
    Torchflower,
    Pitcher,
}

pub(super) fn growth_bound(level: &mut Level<'_>, pos: BlockPos, state: u16) -> i32 {
    let mut speed = 1.0_f32;
    for dx in -1..=1 {
        for dz in -1..=1 {
            let ground = level.state(pos.offset(dx, -1, dz));
            let mut gain = 0.0;
            if GROWS.has(ground) {
                gain = if number(ground, "moisture") > 0 {
                    3.0
                } else {
                    1.0
                };
            }
            if (dx, dz) != (0, 0) {
                gain /= 4.0;
            }
            speed += gain;
        }
    }
    let block = block_of_state(i32::from(state));
    let mut same = |dx, dz| block_of_state(i32::from(level.state(pos.offset(dx, 0, dz)))) == block;
    let across = same(-1, 0) || same(1, 0);
    let along = same(0, -1) || same(0, 1);
    let crowded = if across && along {
        true
    } else {
        same(-1, -1) || same(1, -1) || same(1, 1) || same(-1, 1)
    };
    if crowded {
        speed /= 2.0;
    }
    (FERTILE_SPEED / speed) as i32 + 1
}

pub(super) fn grows_now(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    let bound = growth_bound(level, pos, state);
    level.rng.next_int_bounded(bound) == 0
}

impl Crop {
    pub(super) fn named(name: &str) -> Option<Crop> {
        Some(match name {
            "wheat" | "carrots" | "potatoes" => Crop::Field { ripe: 7 },
            "beetroots" => Crop::Field { ripe: 3 },
            "torchflower_crop" => Crop::Torchflower,
            "pitcher_crop" => Crop::Pitcher,
            _ => return None,
        })
    }

    pub(super) fn random_tick(self, level: &mut Level<'_>, pos: BlockPos, state: u16) {
        let grows = if self == Crop::Pitcher {
            text(state, "half") == "lower" && grows_now(level, pos, state)
        } else {
            !(self.idles() && level.rng.next_int_bounded(3) == 0)
                && level.lit(pos, Reading::Raw, GROWING_LIGHT)
                && number(state, "age") < self.ripe()
                && grows_now(level, pos, state)
        };
        if grows {
            self.grow(level, pos, state, 1);
        }
    }

    fn idles(self) -> bool {
        self == Crop::Torchflower || self == Crop::Field { ripe: 3 }
    }

    fn ripe(self) -> i32 {
        match self {
            Crop::Field { ripe } => ripe,
            Crop::Torchflower => 2,
            Crop::Pitcher => 4,
        }
    }

    pub(super) fn grow(self, level: &mut Level<'_>, pos: BlockPos, state: u16, ages: i32) {
        let age = (number(state, "age") + ages).min(self.ripe());
        match self {
            Crop::Field { .. } => {
                level.set_block(pos, aged(state, age), CLIENTS);
            }
            Crop::Torchflower => {
                let grown = if age == self.ripe() {
                    named("torchflower")
                } else {
                    aged(state, age)
                };
                level.set_block(pos, grown, CLIENTS);
            }
            Crop::Pitcher => {
                if !pitcher_can_grow(level, pos, state) {
                    return;
                }
                let grown = aged(state, age);
                level.set_block(pos, grown, CLIENTS);
                if age >= TALL_PITCHER {
                    level.set_block(pos.offset(0, 1, 0), with(grown, "half", "upper"), PLACE);
                }
            }
        }
    }

    pub(super) fn survives(self, level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
        if self == Crop::Pitcher && text(state, "half") == "upper" {
            let below = level.state(pos.offset(0, -1, 0));
            return is_pitcher(below) && text(below, "half") == "lower";
        }
        SUPPORTS.has(level.state(pos.offset(0, -1, 0)))
            && level.lit(pos, Reading::Raw, LIVING_LIGHT)
    }

    pub(super) fn reshaped(
        self,
        level: &mut Level<'_>,
        pos: BlockPos,
        state: u16,
        side: Direction,
        neighbor: u16,
    ) -> u16 {
        if self == Crop::Pitcher && number(state, "age") >= TALL_PITCHER {
            let (other, half) = if text(state, "half") == "lower" {
                (Direction::Up, "upper")
            } else {
                (Direction::Down, "lower")
            };
            if side == other && !(is_pitcher(neighbor) && text(neighbor, "half") == half) {
                return AIR_STATE;
            }
        }
        if self.survives(level, pos, state) {
            state
        } else {
            AIR_STATE
        }
    }
}

fn is_pitcher(state: u16) -> bool {
    block_of_state(i32::from(state)) == block_of_state(i32::from(named("pitcher_crop")))
}

pub(super) fn pitcher_can_grow(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    let age = number(state, "age");
    let above = pos.offset(0, 1, 0);
    if age >= Crop::Pitcher.ripe()
        || !level.lit(pos, Reading::Raw, LIVING_LIGHT)
        || above.y > WORLD_MAX_Y
    {
        return false;
    }
    let top = level.state(above);
    age + 1 < TALL_PITCHER || empty(top) || is_pitcher(top)
}
