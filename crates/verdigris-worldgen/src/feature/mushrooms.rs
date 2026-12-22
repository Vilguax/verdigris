use std::ops::RangeInclusive;

use serde_json::Value;

use crate::feature::directions::{Direction, below, shifted};
use crate::feature::error::FeatureError;
use crate::feature::features::{StateProvider, int_of};
use crate::feature::lakes::field;
use crate::feature::placement::{BlockPredicate, Pos};
use crate::feature::region::{Region, WORLD_MAX_Y_EXCLUSIVE, WORLD_MIN_Y};
use crate::feature::registry::FeatureRegistry;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};
use crate::feature::tree::kinds::Kinds;
use crate::feature::tree::object_of;

const DEFAULT_RADIUS: i32 = 2;
const BARE_STEM: i32 = 3;

#[derive(Clone, Debug)]
pub(crate) struct HugeMushroom {
    flat: bool,
    cap: StateProvider,
    stem: StateProvider,
    radius: i32,
    can_place_on: BlockPredicate,
    replaceable: StateSet,
    clear: StateSet,
}

impl HugeMushroom {
    pub(crate) fn compile(
        config: &Value,
        registry: &FeatureRegistry,
        flat: bool,
    ) -> Result<Self, FeatureError> {
        let obj = object_of(config, "huge_mushroom")?;
        let provider =
            |key: &str| StateProvider::compile_named(field(config, key)?, &registry.providers);
        let kinds = Kinds::get()?;
        Ok(Self {
            flat,
            cap: provider("cap_provider")?,
            stem: provider("stem_provider")?,
            radius: match obj.contains_key("foliage_radius") {
                true => int_of(obj, "foliage_radius")?,
                false => DEFAULT_RADIUS,
            },
            can_place_on: BlockPredicate::compile(field(config, "can_place_on")?)?,
            replaceable: StateSet::blocks(&["#replaceable_by_mushrooms"])?.or(&kinds.air),
            clear: kinds.leaves.clone().or(&kinds.air),
        })
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let mut height = rng.next_int_bounded(3) + 4;
        if rng.next_int_bounded(12) == 0 {
            height *= 2;
        }
        let inside = origin.1 > WORLD_MIN_Y && origin.1 + height + 1 < WORLD_MAX_Y_EXCLUSIVE;
        let (x, y, z) = below(origin);
        if !inside || !self.can_place_on.test(region, x, y, z)? {
            return Ok(false);
        }
        if !self.has_room(region, origin, height)? {
            return Ok(false);
        }
        if self.flat {
            self.flat_cap(region, rng, shifted(origin, (0, height, 0)))?;
        } else {
            self.round_cap(region, rng, origin, height)?;
        }
        for y in 0..height {
            self.put(region, rng, &self.stem, shifted(origin, (0, y, 0)), None)?;
        }
        Ok(true)
    }

    fn has_room<R: Region>(
        &self,
        region: &R,
        (x, y, z): Pos,
        height: i32,
    ) -> Result<bool, FeatureError> {
        for up in 0..=height {
            let radius = if self.flat && up > BARE_STEM {
                self.radius
            } else {
                0
            };
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let here = region.read_block(x + dx, y + up, z + dz)?;
                    if !self.clear.contains(here.into()) {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    fn put<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        provider: &StateProvider,
        (x, y, z): Pos,
        faces: Option<&[(Direction, bool)]>,
    ) -> Result<(), FeatureError> {
        let mut state = provider.state(region, x, y, z, rng)?;
        for (side, skin) in faces.unwrap_or_default() {
            let skin = if *skin { "true" } else { "false" };
            state = with_property(state, side.name(), skin).unwrap_or(state);
        }
        if self
            .replaceable
            .contains(region.read_block(x, y, z)?.into())
        {
            region.place_block(x, y, z, state as u16)?;
        }
        Ok(())
    }

    fn flat_cap<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        center: Pos,
    ) -> Result<(), FeatureError> {
        let r = self.radius;
        for (dx, dz) in square(-r..=r) {
            if dx.abs() == r && dz.abs() == r {
                continue;
            }
            let skin = |along: i32, across: i32| along == r || across.abs() == r && along == r - 1;
            let faces = [
                (Direction::West, skin(-dx, dz)),
                (Direction::East, skin(dx, dz)),
                (Direction::North, skin(-dz, dx)),
                (Direction::South, skin(dz, dx)),
            ];
            let pos = shifted(center, (dx, 0, dz));
            self.put(region, rng, &self.cap, pos, Some(&faces))?;
        }
        Ok(())
    }

    fn round_cap<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
        height: i32,
    ) -> Result<(), FeatureError> {
        let core = self.radius - 2;
        for y in height - 3..=height {
            let r = if y < height {
                self.radius
            } else {
                self.radius - 1
            };
            for (dx, dz) in square(-r..=r) {
                if y < height && (dx.abs() == r) == (dz.abs() == r) {
                    continue;
                }
                let faces = [
                    (Direction::Up, y >= height - 1),
                    (Direction::West, dx < -core),
                    (Direction::East, dx > core),
                    (Direction::North, dz < -core),
                    (Direction::South, dz > core),
                ];
                let pos = shifted(origin, (dx, y, dz));
                self.put(region, rng, &self.cap, pos, Some(&faces))?;
            }
        }
        Ok(())
    }
}

fn square(side: RangeInclusive<i32>) -> impl Iterator<Item = (i32, i32)> {
    side.clone()
        .flat_map(move |dx| side.clone().map(move |dz| (dx, dz)))
}
