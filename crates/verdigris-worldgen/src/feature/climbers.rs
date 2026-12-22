use serde_json::Value;

use crate::feature::directions::{Direction, below, shifted};
use crate::feature::error::FeatureError;
use crate::feature::features::float_of;
use crate::feature::lichen::holding_states;
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region};
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};
use crate::feature::tree::kinds::{Kinds, named_state};
use crate::feature::tree::object_of;

const VINE_SIDES: [Direction; 5] = [
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];
const LEAFY_TOP: i32 = 3;

fn is_air<R: Region>(region: &R, (x, y, z): Pos) -> Result<bool, FeatureError> {
    Ok(Kinds::get()?
        .air
        .contains(region.read_block(x, y, z)?.into()))
}

#[derive(Clone, Debug)]
pub(crate) struct Bamboo {
    probability: f32,
    ground: StateSet,
    podzolized: StateSet,
    podzol: u16,
    stalk: u16,
    top: [u16; 3],
}

impl Bamboo {
    pub(crate) fn compile(config: &Value) -> Result<Self, FeatureError> {
        let grown = |leaves: &str, stage: &str| {
            let mut state = named_state("bamboo")?;
            for (property, value) in [("age", "1"), ("leaves", leaves), ("stage", stage)] {
                state = with_property(state, property, value)
                    .ok_or_else(|| FeatureError::UnknownState(format!("{property}={value}")))?;
            }
            Ok::<u16, FeatureError>(state as u16)
        };
        Ok(Self {
            probability: float_of(object_of(config, "bamboo")?, "probability")?,
            ground: StateSet::blocks(&["#supports_bamboo"])?,
            podzolized: StateSet::blocks(&["#beneath_bamboo_podzol_replaceable"])?,
            podzol: named_state("podzol")? as u16,
            stalk: grown("none", "0")?,
            top: [
                grown("large", "1")?,
                grown("large", "0")?,
                grown("small", "0")?,
            ],
        })
    }

    pub(crate) fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        if !is_air(region, origin)? {
            return Ok(false);
        }
        let (x, y, z) = below(origin);
        if !self.ground.contains(region.read_block(x, y, z)?.into()) {
            return Ok(true);
        }
        let height = rng.next_int_bounded(12) + 5;
        if rng.next_float() < self.probability {
            let radius = rng.next_int_bounded(4) + 1;
            self.lay_podzol(region, origin, radius)?;
        }
        let mut at = origin;
        while at.1 - origin.1 < height && is_air(region, at)? {
            region.place_block(at.0, at.1, at.2, self.stalk)?;
            at = shifted(at, (0, 1, 0));
        }
        if at.1 - origin.1 >= LEAFY_TOP {
            for state in self.top {
                region.place_block(at.0, at.1, at.2, state)?;
                at = below(at);
            }
        }
        Ok(true)
    }

    fn lay_podzol<R: Region>(
        &self,
        region: &mut R,
        origin: Pos,
        radius: i32,
    ) -> Result<(), FeatureError> {
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx * dx + dz * dz > radius * radius {
                    continue;
                }
                let (x, z) = (origin.0 + dx, origin.2 + dz);
                let y = region.read_heightmap(Heightmap::WorldSurface, x, z)? - 1;
                if self.podzolized.contains(region.read_block(x, y, z)?.into()) {
                    region.place_block(x, y, z, self.podzol)?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LoneVine([u16; 5]);

impl LoneVine {
    pub(crate) fn compile() -> Result<Self, FeatureError> {
        let vine = named_state("vine")?;
        Ok(Self(VINE_SIDES.map(|side| {
            with_property(vine, side.name(), "true").unwrap_or(vine) as u16
        })))
    }

    pub(crate) fn run<R: Region>(&self, region: &mut R, origin: Pos) -> Result<bool, FeatureError> {
        if !is_air(region, origin)? {
            return Ok(false);
        }
        for (side, vine) in VINE_SIDES.into_iter().zip(self.0) {
            let (x, y, z) = side.from(origin);
            let wall = region.read_block(x, y, z)?;
            if holding_states()[side as usize].contains(wall.into()) {
                region.place_block(origin.0, origin.1, origin.2, vine)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::region::TestRegion;
    use crate::feature::states::property;

    const HERE: Pos = (0, 64, 0);

    fn state(name: &str) -> u16 {
        named_state(name).unwrap() as u16
    }

    fn vine_among(walls: &[(Direction, &str)]) -> Option<Vec<&'static str>> {
        let mut region = TestRegion::new((0, 0));
        for (side, block) in walls {
            let (x, y, z) = side.from(HERE);
            region.set_block_preset(x, y, z, state(block));
        }
        let vine = LoneVine::compile().unwrap();
        vine.run(&mut region, HERE).unwrap().then(|| {
            let placed = region.written(HERE.0, HERE.1, HERE.2).unwrap().into();
            VINE_SIDES
                .into_iter()
                .map(Direction::name)
                .filter(|side| property(placed, side) == Some("true"))
                .collect()
        })
    }

    #[test]
    fn a_lone_vine_holds_the_first_full_face() {
        let (north, east) = (Direction::North, Direction::East);
        assert_eq!(vine_among(&[]), None);
        assert_eq!(vine_among(&[(north, "torch")]), None);
        assert_eq!(
            vine_among(&[(east, "stone"), (north, "oak_leaves")]),
            Some(vec!["north"])
        );
        assert_eq!(
            vine_among(&[(east, "stone"), (Direction::Up, "stone")]),
            Some(vec!["up"])
        );
    }

    #[test]
    fn bamboo_replaces_the_ceiling_that_stops_it() {
        let config = serde_json::json!({"probability": 0.0});
        let bamboo = Bamboo::compile(&config).unwrap();
        let mut region = TestRegion::new((0, 0));
        region.set_block_preset(0, 63, 0, state("grass_block"));
        region.set_block_preset(0, 67, 0, state("stone"));
        let mut rng = FeatureRng::new(1);
        assert!(bamboo.run(&mut region, &mut rng, HERE).unwrap());
        let leaves = |y| {
            let placed = region.written(0, y, 0).unwrap().into();
            property(placed, "leaves").unwrap()
        };
        assert_eq!(
            [64, 65, 66, 67].map(leaves),
            ["none", "small", "large", "large"]
        );
    }
}
