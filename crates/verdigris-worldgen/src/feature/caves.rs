use serde_json::Value;

use crate::feature::dripstone::LargeDripstone;
use crate::feature::error::FeatureError;
use crate::feature::features::NamedProviders;
use crate::feature::geode::Geode;
use crate::feature::ice::{BlueIce, Iceberg, Spike};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::rooms::MonsterRoom;
use crate::feature::sculk::SculkPatch;
use crate::feature::speleothem::{Speleothem, SpeleothemCluster};
use crate::feature::stamp::{Fossil, TemplateFeature};

#[derive(Clone, Debug)]
pub enum CaveFeature {
    Geode(Box<Geode>),
    LargeDripstone(Box<LargeDripstone>),
    Speleothem(Box<Speleothem>),
    SpeleothemCluster(Box<SpeleothemCluster>),
    MonsterRoom(Box<MonsterRoom>),
    Fossil(Box<Fossil>),
    Template(Box<TemplateFeature>),
    SculkPatch(Box<SculkPatch>),
    Iceberg(Box<Iceberg>),
    BlueIce(Box<BlueIce>),
    Spike(Box<Spike>),
}

impl CaveFeature {
    pub fn compile(
        ty: &str,
        config: &Value,
        named: &NamedProviders,
    ) -> Result<Option<Self>, FeatureError> {
        Ok(Some(match ty {
            "geode" => Self::Geode(Box::new(Geode::compile(config, named)?)),
            "large_dripstone" => Self::LargeDripstone(Box::new(LargeDripstone::compile(config)?)),
            "speleothem" => Self::Speleothem(Box::new(Speleothem::compile(config)?)),
            "speleothem_cluster" => {
                Self::SpeleothemCluster(Box::new(SpeleothemCluster::compile(config)?))
            }
            "monster_room" => Self::MonsterRoom(Box::new(MonsterRoom::compile()?)),
            "fossil" => Self::Fossil(Box::new(Fossil::compile(config)?)),
            "template" => Self::Template(Box::new(TemplateFeature::compile(config)?)),
            "sculk_patch" => Self::SculkPatch(Box::new(SculkPatch::compile(config)?)),
            "iceberg" => Self::Iceberg(Box::new(Iceberg::compile(config)?)),
            "blue_ice" => Self::BlueIce(Box::new(BlueIce::compile()?)),
            "spike" => Self::Spike(Box::new(Spike::compile(config)?)),
            _ => return Ok(None),
        }))
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        level_seed: i64,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        match self {
            Self::Geode(cfg) => cfg.run(region, rng, level_seed, pos),
            Self::LargeDripstone(cfg) => cfg.run(region, rng, pos),
            Self::Speleothem(cfg) => cfg.run(region, rng, pos),
            Self::SpeleothemCluster(cfg) => cfg.run(region, rng, pos),
            Self::MonsterRoom(cfg) => cfg.run(region, rng, pos),
            Self::Fossil(cfg) => cfg.run(region, rng, pos),
            Self::Template(cfg) => cfg.run(region, rng, pos),
            Self::SculkPatch(cfg) => cfg.run(region, rng, pos),
            Self::Iceberg(cfg) => cfg.run(region, rng, pos),
            Self::BlueIce(cfg) => cfg.run(region, rng, pos),
            Self::Spike(cfg) => cfg.run(region, rng, pos),
        }
    }
}
