use std::sync::LazyLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{
    fluid_state, light_dampening, light_emission, shades_face,
};
use verdigris_protocol::{AIR_STATE, BlockPos, WORLD_MAX_Y, WORLD_MIN_Y};
use verdigris_worldgen::feature::Precipitation;

use super::growth::kinds::Kinds;
use super::level::{Level, NEIGHBOR_ORDER, beside};

pub(crate) const FULL_LIGHT: u8 = 15;

static HOLDS_RAIN: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#blocks_motion_in_heightmap"]));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    Raw,
    Local,
    Block,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    lit_from: i32,
    dry_below: i32,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Given {
    pub(crate) pos: BlockPos,
    pub(crate) raw: u8,
    pub(crate) raw_above: u8,
    pub(crate) block: u8,
}

fn stops_light(from: u16, side: Direction, to: u16) -> bool {
    shades_face(i32::from(from), side) || shades_face(i32::from(to), side.opposite())
}

impl Level<'_> {
    fn column(&mut self, x: i32, z: i32) -> Column {
        if let Some(&column) = self.columns.get(&(x, z)) {
            return column;
        }
        let column = self.survey_column(x, z);
        self.columns.insert((x, z), column);
        column
    }

    fn survey_column(&mut self, x: i32, z: i32) -> Column {
        let (mut lit_from, mut dry_below) = (None, None);
        let mut above = AIR_STATE;
        let loaded = self.descend(x, z, |y, state| {
            if state == AIR_STATE && above == AIR_STATE {
                return true;
            }
            let dims = light_dampening(i32::from(state)) > 0;
            if lit_from.is_none() && (dims || stops_light(above, Direction::Down, state)) {
                lit_from = Some(y + 1);
            }
            let holds = HOLDS_RAIN.has(state) || fluid_state(i32::from(state)).is_some();
            if dry_below.is_none() && holds {
                dry_below = Some(y + 1);
            }
            above = state;
            lit_from.is_none() || dry_below.is_none()
        });
        let bottom = if loaded { WORLD_MIN_Y } else { i32::MAX };
        Column {
            lit_from: lit_from.unwrap_or(bottom),
            dry_below: dry_below.unwrap_or(bottom),
        }
    }

    pub(crate) fn rain_floor(&mut self, x: i32, z: i32) -> i32 {
        self.column(x, z).dry_below
    }

    pub(crate) fn is_open(&mut self, pos: BlockPos) -> bool {
        self.column(pos.x, pos.z).lit_from <= pos.y
    }

    pub(crate) fn rains_on(&mut self, pos: BlockPos) -> bool {
        self.sky.rain
            && self.is_open(pos)
            && self.rain_floor(pos.x, pos.z) <= pos.y
            && self.precipitation(pos) == Precipitation::Rain
    }

    pub(crate) fn lit(&mut self, pos: BlockPos, reading: Reading, least: u8) -> bool {
        self.light_up_to(pos, reading, least, least) >= least
    }

    pub(crate) fn light(&mut self, pos: BlockPos, reading: Reading, least: u8) -> u8 {
        self.light_up_to(pos, reading, least, FULL_LIGHT)
    }

    fn light_up_to(&mut self, pos: BlockPos, reading: Reading, least: u8, enough: u8) -> u8 {
        let shade = match reading {
            Reading::Raw => 0,
            Reading::Local => self.sky.darkness,
            Reading::Block => FULL_LIGHT,
        };
        #[cfg(test)]
        if let Some(given) = self.given_light {
            let raw = if pos.y > given.pos.y {
                given.raw_above
            } else {
                given.raw
            };
            return raw.saturating_sub(shade).max(given.block);
        }
        self.brightest(pos, shade, least.max(1), enough)
    }

    fn brightest(&mut self, pos: BlockPos, shade: u8, least: u8, enough: u8) -> u8 {
        let mut best = 0;
        let reach = i32::from(FULL_LIGHT.saturating_sub(least));
        let most = if shade == 0 || self.may_glow(pos, reach) {
            FULL_LIGHT
        } else {
            FULL_LIGHT - shade
        };
        if most < least {
            return best;
        }
        let mut rings: [Vec<BlockPos>; FULL_LIGHT as usize] = Default::default();
        rings[0].push(pos);
        let width = (2 * reach + 1) as usize;
        let mut seen = vec![false; width.pow(3)];
        for spent in 0..FULL_LIGHT {
            if best >= enough || most.saturating_sub(spent) < least.max(best + 1) {
                break;
            }
            for at in std::mem::take(&mut rings[usize::from(spent)]) {
                let [x, y, z] =
                    [at.x - pos.x, at.y - pos.y, at.z - pos.z].map(|away| (away + reach) as usize);
                if std::mem::replace(&mut seen[(y * width + z) * width + x], true) {
                    continue;
                }
                let state = self.state(at);
                let glow = light_emission(i32::from(state)).saturating_sub(spent);
                let daylight = (FULL_LIGHT - shade).saturating_sub(spent);
                let daylight = if daylight > best && self.is_open(at) {
                    daylight
                } else {
                    0
                };
                best = best.max(glow).max(daylight);
                let next = spent + light_dampening(i32::from(state)).max(1);
                if next >= FULL_LIGHT || most.saturating_sub(next) < least.max(best + 1) {
                    continue;
                }
                for side in NEIGHBOR_ORDER {
                    let near = beside(at, side);
                    if (WORLD_MIN_Y - 1..=WORLD_MAX_Y + 1).contains(&near.y)
                        && !stops_light(state, side, self.state(near))
                    {
                        rings[usize::from(next)].push(near);
                    }
                }
            }
        }
        if best >= least { best } else { 0 }
    }
}
