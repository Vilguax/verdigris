use std::sync::OnceLock;

use crate::feature::directions::{Direction, above, below};
use crate::feature::error::FeatureError;
use crate::feature::lichen::holding_states;
use crate::feature::palette::physics_of_state;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::states::{StateSet, property, with_property};
use crate::feature::survival::survives;
use crate::feature::tree::kinds::named_state;

fn carpets() -> Result<&'static StateSet, FeatureError> {
    static S: OnceLock<Result<StateSet, FeatureError>> = OnceLock::new();
    S.get_or_init(|| StateSet::blocks(&["pale_moss_carpet"]))
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn is_carpet(state: u32) -> Result<bool, FeatureError> {
    Ok(carpets()?.contains(state))
}

fn lies_flat(state: u32) -> bool {
    property(state, "bottom") == Some("true")
}

fn side_of(state: u32, side: Direction) -> &'static str {
    property(state, side.name()).unwrap_or("none")
}

fn has_side(state: u32) -> bool {
    Direction::HORIZONTAL
        .into_iter()
        .any(|side| side_of(state, side) != "none")
}

fn read<R: Region>(region: &R, (x, y, z): Pos) -> Result<u32, FeatureError> {
    Ok(region.read_block(x, y, z)?.into())
}

fn with_sides<R: Region>(
    region: &R,
    carpet: u32,
    pos: Pos,
    create: bool,
) -> Result<u32, FeatureError> {
    let carpets = carpets()?;
    let flat = lies_flat(carpet);
    let (top, bottom) = (read(region, above(pos))?, read(region, below(pos))?);
    let mut state = carpet;
    for side in Direction::HORIZONTAL {
        let wall = read(region, side.from(pos))?;
        let mut value = match holding_states()[side as usize].contains(wall) {
            false => "none",
            true if create || flat => "low",
            true => side_of(carpet, side),
        };
        if value == "low" {
            if carpets.contains(top) && !lies_flat(top) && side_of(top, side) != "none" {
                value = "tall";
            }
            if !flat && carpets.contains(bottom) && side_of(bottom, side) == "none" {
                value = "none";
            }
        }
        state = with_property(state, side.name(), value).unwrap_or(state);
    }
    Ok(state)
}

fn wall_above<R: Region>(region: &R, top: Pos) -> Result<Option<(u32, u32)>, FeatureError> {
    let old = read(region, top)?;
    let open = match carpets()?.contains(old) {
        true => !lies_flat(old),
        false => physics_of_state(old).is_replaceable(),
    };
    if !open {
        return Ok(None);
    }
    let default = named_state("pale_moss_carpet")?;
    let raised = with_property(default, "bottom", "false").unwrap_or(default);
    Ok(Some((old, with_sides(region, raised, top, true)?)))
}

pub(crate) fn climbing<R: Region>(region: &R, pos: Pos) -> Result<Option<u32>, FeatureError> {
    let wall = wall_above(region, above(pos))?;
    Ok(wall.and_then(|(old, wall)| (has_side(wall) && wall != old).then_some(wall)))
}

pub(crate) fn place<R: Region>(
    region: &mut R,
    mut keeps_side: impl FnMut() -> bool,
    pos: Pos,
) -> Result<(), FeatureError> {
    let default = named_state("pale_moss_carpet")?;
    let flat = with_property(default, "bottom", "true").unwrap_or(default);
    let put = |region: &mut R, (x, y, z): Pos, state: u32| {
        region.place_block(x, y, z, state as u16).map(|_| ())
    };
    let ground = with_sides(region, flat, pos, true)?;
    put(region, pos, ground)?;
    let top = above(pos);
    let Some((old, mut wall)) = wall_above(region, top)? else {
        return Ok(());
    };
    for side in Direction::HORIZONTAL {
        if side_of(wall, side) != "none" && !keeps_side() {
            wall = with_property(wall, side.name(), "none").unwrap_or(wall);
        }
    }
    if has_side(wall) && wall != old {
        put(region, top, wall)?;
        let ground = with_sides(region, ground, pos, true)?;
        put(region, pos, ground)?;
    }
    Ok(())
}

pub(crate) fn after_change<R: Region>(
    region: &R,
    carpet: u32,
    pos: Pos,
) -> Result<u32, FeatureError> {
    if !survives(region, carpet, pos)? {
        return Ok(0);
    }
    let state = with_sides(region, carpet, pos, false)?;
    let stays = lies_flat(state) || has_side(state);
    Ok(if stays { state } else { 0 })
}
