use std::sync::OnceLock;

use verdigris_protocol::BlockPos;
use verdigris_worldgen::biome_names;
use verdigris_worldgen::feature::climate::Climate;

use super::explosion::{Blast, Target};
use super::level::Level;
use super::tnt::Primer;
use crate::registry::PlayerRegistry;
use crate::rules::{Rule, RuleSet};
use crate::weather::Weather;

const EVERYWHERE: i32 = -1;

const HUMID_BIOMES: [&str; 8] = [
    "minecraft:bamboo_jungle",
    "minecraft:frozen_peaks",
    "minecraft:jagged_peaks",
    "minecraft:jungle",
    "minecraft:mangrove_swamp",
    "minecraft:mushroom_fields",
    "minecraft:snowy_slopes",
    "minecraft:swamp",
];

#[derive(Debug, Clone, Default)]
pub(crate) struct Conditions {
    pub(crate) players: Vec<[f64; 3]>,
    pub(crate) raining: bool,
    pub(crate) difficulty: i32,
    pub(crate) primers: Vec<Primer>,
    pub(crate) blasts: Vec<Blast>,
    pub(crate) targets: Vec<Target>,
    pub(crate) rules: RuleSet,
}

impl Conditions {
    pub(crate) fn of(registry: &PlayerRegistry) -> Self {
        Conditions {
            players: registry.with_watchers(|watchers| {
                watchers
                    .iter()
                    .filter(|watcher| watcher.attracts_orbs)
                    .map(|watcher| [watcher.x, watcher.y, watcher.z])
                    .collect()
            }),
            raining: registry.weather() != Weather::Clear,
            difficulty: registry.difficulty().value as i32,
            primers: std::mem::take(&mut registry.primers.lock().unwrap()),
            blasts: std::mem::take(&mut registry.blasts.lock().unwrap()),
            targets: Vec::new(),
            rules: registry.rules.all(),
        }
    }

    pub(crate) fn fire_spreads_at(&self, pos: BlockPos) -> bool {
        let radius = self.rules.number(Rule::FireSpreadRadiusAroundPlayer);
        if radius == EVERYWHERE {
            return true;
        }
        let radius = f64::from(radius);
        let corner = [pos.x, pos.y, pos.z].map(f64::from);
        self.players.iter().any(|player| {
            let apart: f64 = (0..3)
                .map(|axis| (player[axis] - corner[axis]).powi(2))
                .sum();
            apart < radius * radius
        })
    }
}

fn sides(pos: BlockPos) -> [BlockPos; 5] {
    [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)].map(|(dx, dz)| pos.offset(dx, 0, dz))
}

pub(super) fn rains_at(level: &mut Level<'_>, pos: BlockPos) -> bool {
    level.conditions.raining
        && level.is_under_open_sky(pos)
        && Climate::embedded()
            .is_ok_and(|climate| climate.rains(level.biome(pos), (pos.x, pos.y, pos.z)))
}

pub(super) fn rains_around(level: &mut Level<'_>, pos: BlockPos) -> bool {
    level.conditions.raining && sides(pos).into_iter().any(|side| rains_at(level, side))
}

pub(super) fn is_humid(level: &mut Level<'_>, pos: BlockPos) -> bool {
    static HUMID: OnceLock<Vec<bool>> = OnceLock::new();
    let humid = HUMID.get_or_init(|| {
        let names = biome_names();
        (0..names.len())
            .map(|id| {
                names
                    .name_of(id as u16)
                    .is_some_and(|name| HUMID_BIOMES.contains(&name))
            })
            .collect()
    });
    let biome = usize::from(level.biome(pos));
    humid.get(biome).copied().unwrap_or(false)
}
