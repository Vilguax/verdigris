use std::sync::OnceLock;

use crate::feature::carpet;
use crate::feature::directions::Direction;
use crate::feature::error::FeatureError;
use crate::feature::heightmaps;
use crate::feature::lichen::{FaceBlock, SIDES, has_face, holding_states};
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region};
use crate::feature::rng::FeatureRng;
use crate::feature::survival;
use crate::feature::tree::shape;

fn lichen() -> Result<&'static FaceBlock, FeatureError> {
    static L: OnceLock<Result<FaceBlock, FeatureError>> = OnceLock::new();
    L.get_or_init(|| FaceBlock::of("glow_lichen"))
        .as_ref()
        .map_err(Clone::clone)
}

pub fn reacts(state: u16) -> bool {
    shape::reacts(state.into()).unwrap_or(false)
}

pub fn after_change<R: Region>(
    region: &R,
    state: u16,
    pos: Pos,
    from: usize,
) -> Result<u16, FeatureError> {
    let from = Direction::ALL[from % SIDES.len()];
    shape::next_state(region, state.into(), pos, from).map(|state| state as u16)
}

pub fn has_needs(state: u16) -> bool {
    survival::has_survival_rule(state.into()).is_ok()
}

pub fn stands<R: Region>(region: &R, state: u16, pos: Pos) -> Result<bool, FeatureError> {
    survival::survives(region, state.into(), pos)
}

pub fn clings(towards: usize, wall: u16) -> bool {
    holding_states()[towards % SIDES.len()].contains(wall.into())
}

pub fn stops_column(map: Heightmap, state: u16) -> bool {
    heightmaps::stops(map, state)
}

pub fn climbing_carpet<R: Region>(region: &R, pos: Pos) -> Result<Option<u16>, FeatureError> {
    carpet::climbing(region, pos).map(|wall| wall.map(|wall| wall as u16))
}

pub fn lichen_can_spread<R: Region>(region: &R, pos: Pos) -> Result<bool, FeatureError> {
    let state = region.read_block(pos.0, pos.1, pos.2)?.into();
    for face in SIDES {
        for side in SIDES {
            let next = lichen()?.next_growth(region, state, pos, face, side)?;
            if next.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn spread_lichen<R: Region>(
    region: &mut R,
    rng: &mut FeatureRng,
    pos: Pos,
) -> Result<bool, FeatureError> {
    let state = region.read_block(pos.0, pos.1, pos.2)?.into();
    let mut faces = SIDES;
    rng.shuffle(&mut faces);
    for face in faces {
        if has_face(state, face) && lichen()?.spread(region, rng, state, pos, face)? {
            return Ok(true);
        }
    }
    Ok(false)
}
