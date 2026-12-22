use serde_json::Value;

use crate::feature::carpet;
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{NamedProviders, StateProvider};
use crate::feature::numbers::IntProvider;
use crate::feature::palette::{fluid_ids, physics_of_state};
use crate::feature::placement::{BlockPredicate, Pos, direction_step};
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{block_name, has_property, property, with_property};
use crate::feature::survival::{has_survival_rule, survives};
use crate::xoroshiro::Xoroshiro;

const LEFT_ASIDE: &[&str] = &["fire"];

#[derive(Clone, Debug)]
pub struct SimpleBlock {
    to_place: StateProvider,
    schedules_tick: bool,
    water: Vec<u16>,
}

impl SimpleBlock {
    pub fn compile(config: &Value, named: &NamedProviders) -> Result<Option<Self>, FeatureError> {
        let to_place = StateProvider::compile_named(field(config, "to_place")?, named)?;
        for state in to_place.possible_states() {
            if LEFT_ASIDE.contains(&strip_ns(block_name(state))) {
                return Ok(None);
            }
            has_survival_rule(state)?;
        }
        Ok(Some(Self {
            to_place,
            schedules_tick: config.get("schedule_tick").and_then(Value::as_bool) == Some(true),
            water: fluid_ids("minecraft:water"),
        }))
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        region_rng: Option<&mut Xoroshiro>,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let (x, y, z) = pos;
        let Some(state) = self.to_place.optional_state(region, x, y, z, rng)? else {
            return Ok(false);
        };
        if !survives(region, state, pos)? {
            return Ok(false);
        }
        if carpet::is_carpet(state)? {
            match region_rng {
                Some(own) => carpet::place(region, || own.next_boolean(), pos)?,
                None => carpet::place(region, || rng.next_boolean(), pos)?,
            }
            return Ok(true);
        }
        if !matches!(property(state, "half"), Some("lower" | "upper")) {
            region.place_block(x, y, z, state as u16)?;
            if self.schedules_tick {
                region.schedule_tick(x, y, z, state as u16);
            }
            return Ok(true);
        }
        let above = physics_of_state(region.read_block(x, y + 1, z)?.into());
        let same_fluid = above.fluid == physics_of_state(state).fluid;
        if !above.is_air() && !(same_fluid && above.is_replaceable()) {
            return Ok(false);
        }
        for (half, y) in [("lower", y), ("upper", y + 1)] {
            let half = with_property(state, "half", half).unwrap_or(state);
            let half = if has_property(half, "waterlogged") {
                let fluid = physics_of_state(region.read_block(x, y, z)?.into()).fluid;
                let wet = if self.water.contains(&fluid) {
                    "true"
                } else {
                    "false"
                };
                with_property(half, "waterlogged", wet).unwrap_or(half)
            } else {
                half
            };
            region.place_block(x, y, z, half as u16)?;
        }
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub struct BlockColumn {
    layers: Vec<(IntProvider, StateProvider)>,
    direction: Pos,
    allowed: BlockPredicate,
    prioritize_tip: bool,
}

impl BlockColumn {
    pub fn compile(config: &Value, named: &NamedProviders) -> Result<Self, FeatureError> {
        let layers = field(config, "layers")?
            .as_array()
            .ok_or_else(|| FeatureError::BadField("layers".to_string()))?
            .iter()
            .map(|layer| {
                Ok((
                    IntProvider::parse(field(layer, "height")?)?,
                    StateProvider::compile_named(field(layer, "provider")?, named)?,
                ))
            })
            .collect::<Result<_, FeatureError>>()?;
        Ok(Self {
            layers,
            direction: field(config, "direction")?
                .as_str()
                .and_then(direction_step)
                .ok_or_else(|| FeatureError::BadField("direction".to_string()))?,
            allowed: BlockPredicate::compile(field(config, "allowed_placement")?)?,
            prioritize_tip: field(config, "prioritize_tip")?
                .as_bool()
                .ok_or_else(|| FeatureError::BadField("prioritize_tip".to_string()))?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let mut heights: Vec<i32> = self
            .layers
            .iter()
            .map(|(height, _)| height.sample(rng))
            .collect();
        let total: i32 = heights.iter().sum();
        if total == 0 {
            return Ok(false);
        }
        let mut free = 0;
        let mut next = step(pos, self.direction);
        while free < total && self.allowed.test(region, next.0, next.1, next.2)? {
            free += 1;
            next = step(next, self.direction);
        }
        shorten(&mut heights, total - free, self.prioritize_tip);

        let mut at = pos;
        for ((_, provider), height) in self.layers.iter().zip(heights) {
            for _ in 0..height {
                let state = provider.state(region, at.0, at.1, at.2, rng)?;
                region.place_block(at.0, at.1, at.2, state as u16)?;
                at = step(at, self.direction);
            }
        }
        Ok(true)
    }
}

fn shorten(heights: &mut [i32], mut excess: i32, from_first: bool) {
    let mut cut = |height: &mut i32| {
        let taken = excess.min(*height);
        *height -= taken;
        excess -= taken;
    };
    if from_first {
        heights.iter_mut().for_each(&mut cut);
    } else {
        heights.iter_mut().rev().for_each(&mut cut);
    }
}

fn step(pos: Pos, by: Pos) -> Pos {
    (pos.0 + by.0, pos.1 + by.1, pos.2 + by.2)
}

fn field<'a>(config: &'a Value, key: &str) -> Result<&'a Value, FeatureError> {
    config
        .get(key)
        .ok_or_else(|| FeatureError::MissingField(key.to_string()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::feature::palette::default_state_id;
    use crate::feature::region::TestRegion;
    use crate::feature::registry::FEATURES_JSON;

    const COAL_SEED: i64 = 6_279_314_215_104_696_350;

    fn state(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    fn drawn_column(tip_first: bool) -> BlockColumn {
        let layer = |block: &str| {
            json!({
                "height": {"type": "uniform", "min_inclusive": 0, "max_inclusive": 15},
                "provider": {"id": block}
            })
        };
        let config = json!({
            "layers": [layer("dirt"), layer("stone"), layer("granite"), layer("andesite")],
            "direction": "up",
            "allowed_placement": {"type": "matching_blocks", "blocks": "air"},
            "prioritize_tip": tip_first
        });
        BlockColumn::compile(&config, &NamedProviders::default()).unwrap()
    }

    fn grow(column: &BlockColumn, region: &mut TestRegion) -> Vec<u16> {
        let mut rng = FeatureRng::new(COAL_SEED);
        assert!(column.run(region, &mut rng, (0, 0, 0)).unwrap());
        (0..18)
            .map_while(|y| region.written(0, y, 0))
            .take_while(|s| *s != state("bedrock"))
            .collect()
    }

    fn blocks(runs: &[(&str, usize)]) -> Vec<u16> {
        runs.iter()
            .flat_map(|(name, count)| vec![state(name); *count])
            .collect()
    }

    #[test]
    fn column_heights_follow_the_drawn_vector() {
        let mut region = TestRegion::new((0, 0));
        assert_eq!(
            grow(&drawn_column(false), &mut region),
            blocks(&[("stone", 9), ("granite", 7), ("andesite", 1)])
        );
    }

    #[test]
    fn column_is_cut_under_a_ceiling() {
        let under_ceiling = |tip_first| {
            let mut region = TestRegion::new((0, 0));
            region.set_block_preset(0, 13, 0, state("bedrock"));
            grow(&drawn_column(tip_first), &mut region)
        };
        assert_eq!(
            under_ceiling(false),
            blocks(&[("stone", 9), ("granite", 3)])
        );
        assert_eq!(
            under_ceiling(true),
            blocks(&[("stone", 4), ("granite", 7), ("andesite", 1)])
        );
    }

    #[test]
    fn simple_block_places_both_halves_only_with_room() {
        let config = json!({"to_place": {"id": "tall_grass", "properties": {"half": "lower"}}});
        let grass = SimpleBlock::compile(&config, &NamedProviders::default())
            .unwrap()
            .unwrap();
        let mut rng = FeatureRng::new(0);
        let mut walls = Xoroshiro::from_seed(0);
        let mut region = TestRegion::new((0, 0));
        region.set_block_preset(0, 9, 0, state("grass_block"));
        region.set_block_preset(0, 11, 0, state("stone"));
        assert!(
            !grass
                .run(&mut region, &mut rng, Some(&mut walls), (0, 10, 0))
                .unwrap()
        );
        assert_eq!(region.written(0, 10, 0), None);

        region.set_block_preset(0, 11, 0, 0);
        assert!(
            grass
                .run(&mut region, &mut rng, Some(&mut walls), (0, 10, 0))
                .unwrap()
        );
        let half = |y| property(region.written(0, y, 0).unwrap().into(), "half");
        assert_eq!((half(10), half(11)), (Some("lower"), Some("upper")));
    }

    #[test]
    fn kelp_and_seagrass_stay_under_water() {
        let root: Value = serde_json::from_str(FEATURES_JSON).unwrap();
        let filter = root["placed_feature"]["minecraft:kelp_cold"]["placement"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|step| step.get("predicate"))
            .unwrap();
        let filter = BlockPredicate::compile(filter).unwrap();
        let seagrass = with_property(state("tall_seagrass").into(), "half", "lower").unwrap();
        for (ground, fluid, expected) in [
            ("sand", "water", true),
            ("sand", "air", false),
            ("magma_block", "water", false),
        ] {
            let mut region = TestRegion::new((0, 0));
            region.set_block_preset(0, 9, 0, state(ground));
            region.set_block_preset(0, 10, 0, state(fluid));
            region.set_block_preset(0, 11, 0, state(fluid));
            assert_eq!(
                filter.test(&region, 0, 10, 0).unwrap(),
                expected,
                "{ground}"
            );
            assert_eq!(
                survives(&region, seagrass, (0, 10, 0)).unwrap(),
                expected,
                "{ground}"
            );
        }
    }
}
