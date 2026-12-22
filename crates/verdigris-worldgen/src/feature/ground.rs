use std::sync::OnceLock;

use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::lichen::read;
use crate::feature::palette::{default_state_id, fluid_ids, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::states::StateSet;

#[derive(Debug)]
pub(crate) struct Ground {
    pub(crate) air: StateSet,
    pub(crate) water: StateSet,
    pub(crate) lava: StateSet,
    pub(crate) open: StateSet,
    pub(crate) hollow: StateSet,
    pub(crate) wet: StateSet,
    pub(crate) source: StateSet,
    pub(crate) lava_source: StateSet,
    pub(crate) solid: StateSet,
    pub(crate) base_stone: StateSet,
    pub(crate) protected: StateSet,
}

impl Ground {
    fn build() -> Result<Self, FeatureError> {
        let air = StateSet::of(|s| physics_of_state(s).is_air());
        let water = StateSet::blocks(&["water"])?;
        let lava = StateSet::blocks(&["lava"])?;
        let open = air.clone().or(&water);
        let waters = fluid_ids("minecraft:water");
        let still = |name: &str| {
            let fluid = physics_of_state(state_named(name)?).fluid;
            Ok(StateSet::of(|s| physics_of_state(s).fluid == fluid))
        };
        Ok(Self {
            hollow: open.clone().or(&lava),
            open,
            air,
            water,
            lava,
            wet: StateSet::of(|s| waters.contains(&physics_of_state(s).fluid)),
            source: still("water")?,
            lava_source: still("lava")?,
            solid: StateSet::of(|s| physics_of_state(s).is_legacy_solid()),
            base_stone: StateSet::blocks(&["#base_stone_overworld"])?,
            protected: StateSet::blocks(&["#features_cannot_replace"])?,
        })
    }

    pub(crate) fn replace<R: Region>(
        &self,
        region: &mut R,
        at: Pos,
        state: u32,
    ) -> Result<(), FeatureError> {
        if !self.protected.contains(read(region, at)?) {
            put(region, at, state)?;
        }
        Ok(())
    }
}

pub(crate) fn ground() -> Result<&'static Ground, FeatureError> {
    static G: OnceLock<Result<Ground, FeatureError>> = OnceLock::new();
    G.get_or_init(Ground::build).as_ref().map_err(Clone::clone)
}

pub(crate) fn state_named(name: &str) -> Result<u32, FeatureError> {
    default_state_id(name).ok_or_else(|| FeatureError::UnknownState(name.to_string()))
}

pub(crate) fn text<'a>(config: &'a Value, key: &str) -> Result<&'a str, FeatureError> {
    config
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| FeatureError::MissingField(key.to_string()))
}

pub(crate) fn real_or(config: &Value, key: &str, default: f64) -> Result<f64, FeatureError> {
    match config.get(key) {
        Some(value) => value
            .as_f64()
            .ok_or_else(|| FeatureError::BadField(key.to_string())),
        None => Ok(default),
    }
}

pub(crate) fn whole_or(config: &Value, key: &str, default: i32) -> Result<i32, FeatureError> {
    match config.get(key) {
        Some(value) => value
            .as_i64()
            .map(|v| v as i32)
            .ok_or_else(|| FeatureError::BadField(key.to_string())),
        None => Ok(default),
    }
}

pub(crate) fn put<R: Region>(
    region: &mut R,
    (x, y, z): Pos,
    state: u32,
) -> Result<bool, FeatureError> {
    region.place_block(x, y, z, state as u16)
}

pub(crate) struct Shaft {
    pub(crate) floor: Option<i32>,
    pub(crate) ceiling: Option<i32>,
}

impl Shaft {
    pub(crate) fn around<R: Region>(
        region: &R,
        (x, y, z): Pos,
        range: i32,
        open: &StateSet,
        edge: impl Fn(u32) -> bool,
    ) -> Result<Option<Self>, FeatureError> {
        let at = |y: i32| -> Result<u32, FeatureError> { Ok(region.read_block(x, y, z)?.into()) };
        if !open.contains(at(y)?) {
            return Ok(None);
        }
        let end = |by: i32| -> Result<Option<i32>, FeatureError> {
            let mut cursor = y;
            for _ in 1..range {
                if !open.contains(at(cursor)?) {
                    break;
                }
                cursor += by;
            }
            Ok(edge(at(cursor)?).then_some(cursor))
        };
        Ok(Some(Self {
            ceiling: end(1)?,
            floor: end(-1)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::region::TestRegion;

    #[test]
    fn shaft_stops_after_its_range() {
        let stone = state_named("stone").unwrap();
        let mut region = TestRegion::new((0, 0));
        region.set_block_preset(0, 0, 0, stone as u16);
        region.set_block_preset(0, 11, 0, stone as u16);
        let look = |y: i32, range: i32| {
            let g = ground().unwrap();
            let edge = |s: u32| !g.open.contains(s);
            Shaft::around(&region, (0, y, 0), range, &g.open, edge)
                .unwrap()
                .map(|s| (s.floor, s.ceiling))
        };
        assert_eq!(look(0, 12), None);
        assert_eq!(look(5, 12), Some((Some(0), Some(11))));
        assert_eq!(look(5, 7), Some((Some(0), Some(11))));
        assert_eq!(look(5, 6), Some((Some(0), None)));
    }
}
