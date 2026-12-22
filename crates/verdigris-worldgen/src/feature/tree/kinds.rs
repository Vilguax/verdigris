use std::sync::OnceLock;

use crate::feature::error::FeatureError;
use crate::feature::palette::{default_state_id, fluid_ids, physics_of_state, state_count};
use crate::feature::states::{StateSet, property};

pub(crate) const FAR_FROM_LOGS: u8 = 7;
const NO_DISTANCE: u8 = u8::MAX;

#[derive(Debug)]
pub(crate) struct Kinds {
    pub(crate) air: StateSet,
    pub(crate) wet: StateSet,
    pub(crate) source: StateSet,
    pub(crate) water: StateSet,
    pub(crate) replaceable: StateSet,
    pub(crate) solid_render: StateSet,
    pub(crate) sturdy_top: StateSet,
    pub(crate) free: StateSet,
    pub(crate) logs: StateSet,
    pub(crate) leaves: StateSet,
    pub(crate) vine: StateSet,
    pub(crate) persistent: StateSet,
    pub(crate) shelf_mushroom: StateSet,
    leaf_distances: Vec<u8>,
}

impl Kinds {
    pub(crate) fn get() -> Result<&'static Kinds, FeatureError> {
        static K: OnceLock<Result<Kinds, FeatureError>> = OnceLock::new();
        K.get_or_init(Kinds::build).as_ref().map_err(Clone::clone)
    }

    fn build() -> Result<Self, FeatureError> {
        let air = StateSet::of(|s| physics_of_state(s).is_air());
        let water_fluids = fluid_ids("minecraft:water");
        let source = named_state("water")?;
        let source_fluid = physics_of_state(source).fluid;
        let near_logs = StateSet::blocks(&["#prevents_nearby_leaf_decay"])?;
        Ok(Self {
            wet: StateSet::of(|s| water_fluids.contains(&physics_of_state(s).fluid)),
            source: StateSet::of(|s| physics_of_state(s).fluid == source_fluid),
            water: StateSet::blocks(&["water"])?,
            replaceable: StateSet::of(|s| physics_of_state(s).is_replaceable()),
            solid_render: StateSet::of(|s| physics_of_state(s).is_solid_render()),
            sturdy_top: StateSet::of(|s| physics_of_state(s).sturdy_full("up")),
            free: StateSet::blocks(&["#replaceable_by_trees"])?.or(&air),
            logs: StateSet::blocks(&["#logs"])?,
            leaves: StateSet::blocks(&["#leaves"])?,
            vine: StateSet::blocks(&["vine"])?,
            persistent: StateSet::of(|s| property(s, "persistent") == Some("true")),
            shelf_mushroom: StateSet::blocks(&["shelf_mushroom"])?,
            leaf_distances: (0..state_count() as u32)
                .map(|s| match property(s, "distance") {
                    _ if near_logs.contains(s) => 0,
                    Some(distance) => distance.parse().unwrap_or(NO_DISTANCE),
                    None => NO_DISTANCE,
                })
                .collect(),
            air,
        })
    }

    pub(crate) fn leaf_distance(&self, state: u32) -> Option<u8> {
        self.leaf_distances
            .get(state as usize)
            .copied()
            .filter(|d| *d != NO_DISTANCE)
    }
}

pub(crate) fn named_state(name: &str) -> Result<u32, FeatureError> {
    default_state_id(name).ok_or_else(|| FeatureError::UnknownState(name.to_string()))
}
