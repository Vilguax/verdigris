use std::sync::OnceLock;

use crate::biome::biome_names;
use crate::data::biome_temperature;
use crate::feature::error::FeatureError;
use crate::feature::palette::{default_state_id, fluid_ids, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::{Heightmap, Region, WORLD_MAX_Y_EXCLUSIVE, WORLD_MIN_Y};
use crate::feature::states::{StateSet, has_property, with_property};
use crate::feature::survival::survives;
use crate::feature::zoom::biome_at_block;
use crate::material::{FrozenNoise, Simplex, TemperatureModifier, cold_enough_to_snow};
use crate::registry::worldgen_value;

const CHUNK_WIDTH: i32 = 16;

#[derive(Clone, Copy)]
struct BiomeClimate {
    temperature: (f32, TemperatureModifier),
    precipitation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precipitation {
    None,
    Rain,
    Snow,
}

pub struct Climate {
    frozen: FrozenNoise,
    altitude: Simplex,
    biomes: Vec<BiomeClimate>,
    water: Vec<u16>,
    water_block: StateSet,
    snow_cover: StateSet,
    ice: u16,
    snow: u32,
}

fn state(name: &str) -> Result<u32, FeatureError> {
    default_state_id(name).ok_or_else(|| FeatureError::UnknownState(name.to_string()))
}

impl Climate {
    pub fn embedded() -> Result<&'static Self, FeatureError> {
        static CLIMATE: OnceLock<Result<Climate, FeatureError>> = OnceLock::new();
        CLIMATE
            .get_or_init(Self::build)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn build() -> Result<Self, FeatureError> {
        let climates = &worldgen_value()["biome"];
        let names = biome_names();
        let biomes = (0..names.len())
            .map(|id| {
                let name = names.name_of(id as u16).unwrap_or_default();
                let biome = &climates[name];
                BiomeClimate {
                    temperature: biome_temperature(biome),
                    precipitation: biome["has_precipitation"].as_bool().unwrap_or(false),
                }
            })
            .collect();
        let air = StateSet::of(|s| physics_of_state(s).is_air());
        Ok(Self {
            frozen: FrozenNoise::new(),
            altitude: Simplex::from_lcg(1234),
            biomes,
            water: fluid_ids("minecraft:water"),
            water_block: StateSet::blocks(&["water"])?,
            snow_cover: air.or(&StateSet::blocks(&["snow"])?),
            ice: state("ice")? as u16,
            snow: state("snow")?,
        })
    }

    pub fn precipitation(&self, biome: u16, pos: Pos) -> Precipitation {
        let falls = self
            .biomes
            .get(usize::from(biome))
            .is_some_and(|b| b.precipitation);
        if !falls {
            Precipitation::None
        } else if self.cold(biome, pos) {
            Precipitation::Snow
        } else {
            Precipitation::Rain
        }
    }

    pub fn cold(&self, biome: u16, pos: Pos) -> bool {
        self.biomes
            .get(usize::from(biome))
            .is_some_and(|b| cold_enough_to_snow(&self.frozen, &self.altitude, b.temperature, pos))
    }

    pub fn rains(&self, biome: u16, pos: Pos) -> bool {
        self.precipitates(biome) && !self.cold(biome, pos)
    }

    fn precipitates(&self, biome: u16) -> bool {
        self.biomes
            .get(usize::from(biome))
            .is_some_and(|b| b.precipitation)
    }

    fn freezes<R: Region>(&self, region: &R, biome: u16, pos: Pos) -> Result<bool, FeatureError> {
        if !in_world(pos) || !self.cold(biome, pos) {
            return Ok(false);
        }
        let here = u32::from(region.read_block(pos.0, pos.1, pos.2)?);
        Ok(self.water_block.contains(here) && self.water.contains(&physics_of_state(here).fluid))
    }

    fn snows<R: Region>(&self, region: &R, biome: u16, pos: Pos) -> Result<bool, FeatureError> {
        if !self.precipitates(biome) || !in_world(pos) || !self.cold(biome, pos) {
            return Ok(false);
        }
        let here = u32::from(region.read_block(pos.0, pos.1, pos.2)?);
        Ok(self.snow_cover.contains(here) && survives(region, self.snow, pos)?)
    }

    pub fn ice_over<R: Region>(
        &self,
        region: &R,
        zoom_seed: i64,
        pos: Pos,
    ) -> Result<Option<u16>, FeatureError> {
        let biome = biome_at_block(region, zoom_seed, pos.0, pos.1, pos.2)?;
        Ok(self.freezes(region, biome, pos)?.then_some(self.ice))
    }

    pub fn freeze_top_layer<R: Region>(
        &self,
        region: &mut R,
        zoom_seed: i64,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        for dx in 0..CHUNK_WIDTH {
            for dz in 0..CHUNK_WIDTH {
                let (x, z) = (origin.0 + dx, origin.2 + dz);
                let y = region.read_heightmap(Heightmap::MotionBlocking, x, z)?;
                let biome = biome_at_block(region, zoom_seed, x, y, z)?;
                if self.freezes(region, biome, (x, y - 1, z))? {
                    region.place_block(x, y - 1, z, self.ice)?;
                }
                if self.snows(region, biome, (x, y, z))? {
                    region.place_block(x, y, z, self.snow as u16)?;
                    let below = u32::from(region.read_block(x, y - 1, z)?);
                    if has_property(below, "snowy")
                        && let Some(snowy) = with_property(below, "snowy", "true")
                    {
                        region.place_block(x, y - 1, z, snowy as u16)?;
                    }
                }
            }
        }
        Ok(true)
    }
}

fn in_world((_, y, _): Pos) -> bool {
    (WORLD_MIN_Y..WORLD_MAX_Y_EXCLUSIVE).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::region::TestRegion;
    use crate::feature::states::property;

    const COLUMN: Pos = (3, 70, 5);

    fn named(name: &str) -> u16 {
        default_state_id(name).unwrap() as u16
    }

    fn frozen_column(biome: &str, ground: &str) -> (Option<u16>, Option<u16>) {
        let mut region = TestRegion::new((0, 0));
        region.set_default_biome(biome_names().id_of(biome).unwrap());
        let (x, y, z) = COLUMN;
        region.set_block_preset(x, y - 1, z, named(ground));
        region.set_heightmap(x, z, y);
        Climate::embedded()
            .unwrap()
            .freeze_top_layer(&mut region, 0, (0, WORLD_MIN_Y, 0))
            .unwrap();
        (region.written(x, y - 1, z), region.written(x, y, z))
    }

    #[test]
    fn water_freezes_only_in_the_cold() {
        let (water, _) = frozen_column("minecraft:snowy_plains", "water");
        assert_eq!(water, Some(named("ice")));
        let (water, above) = frozen_column("minecraft:windswept_hills", "water");
        assert_eq!((water, above), (Some(named("water")), None));
    }

    #[test]
    fn snow_lies_on_grass_and_whitens_it() {
        let (grass, above) = frozen_column("minecraft:snowy_plains", "grass_block");
        assert_eq!(above, Some(named("snow")));
        assert_eq!(property(grass.unwrap().into(), "snowy"), Some("true"));
    }

    #[test]
    fn snow_does_not_lie_on_ice() {
        for ground in ["ice", "packed_ice", "barrier"] {
            let (_, above) = frozen_column("minecraft:snowy_plains", ground);
            assert_eq!(above, None, "{ground}");
        }
    }
}
