use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::network::network_data;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SpawnGroup {
    pub entity: String,
    pub weight: i32,
    pub least: i32,
    pub most: i32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BiomeSpawns {
    pub chance: f32,
    pub creature: Vec<SpawnGroup>,
    pub monster: Vec<SpawnGroup>,
}

#[derive(Deserialize)]
struct RawData {
    biomes: HashMap<String, BiomeSpawns>,
}

pub fn highest_spawn_chance() -> f32 {
    static HIGHEST: OnceLock<f32> = OnceLock::new();
    *HIGHEST.get_or_init(|| {
        let known = (0..=u16::MAX).map_while(biome_spawns);
        known.map(|spawns| spawns.chance).fold(0.0, f32::max)
    })
}

pub fn biome_spawns(biome: u16) -> Option<&'static BiomeSpawns> {
    static TABLE: OnceLock<Vec<Option<BiomeSpawns>>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut raw: RawData = serde_json::from_str(include_str!("../data/26.3/spawns.json"))
            .expect("embedded 26.3/spawns.json is valid");
        network_data()
            .registry("minecraft:worldgen/biome")
            .map(|registry| {
                let names = registry.entries.iter();
                names.map(|name| raw.biomes.remove(name)).collect()
            })
            .unwrap_or_default()
    });
    table.get(usize::from(biome))?.as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn biome(name: &str) -> u16 {
        let registry = network_data().registry("minecraft:worldgen/biome").unwrap();
        registry.entry_id(&format!("minecraft:{name}")).unwrap() as u16
    }

    #[test]
    fn plains_hold_the_farm_animals() {
        let plains = biome_spawns(biome("plains")).unwrap();
        assert_eq!(plains.chance, 0.1);
        let found: Vec<_> = plains
            .creature
            .iter()
            .map(|group| (group.entity.as_str(), group.weight, group.least, group.most))
            .collect();
        assert_eq!(
            found,
            [
                ("minecraft:sheep", 12, 4, 4),
                ("minecraft:pig", 10, 4, 4),
                ("minecraft:chicken", 10, 4, 4),
                ("minecraft:cow", 8, 4, 4),
                ("minecraft:horse", 5, 2, 6),
                ("minecraft:donkey", 1, 1, 3),
            ]
        );
        assert_eq!(biome_spawns(biome("badlands")).unwrap().chance, 0.03);
    }

    #[test]
    fn monsters_live_where_the_game_puts_them() {
        let zombies = |name: &str| {
            let spawns = biome_spawns(biome(name)).unwrap();
            let mut groups = spawns.monster.iter();
            let zombie = groups.find(|group| group.entity == "minecraft:zombie");
            zombie.map(|group| (group.weight, group.least, group.most))
        };
        assert_eq!(zombies("plains"), Some((90, 4, 4)));
        assert_eq!(zombies("forest"), Some((95, 4, 4)));
        assert_eq!(zombies("desert"), Some((19, 4, 4)));
        for calm in ["mushroom_fields", "deep_dark"] {
            assert_eq!(biome_spawns(biome(calm)).unwrap().monster, []);
        }
    }

    #[test]
    fn every_biome_is_known() {
        let registry = network_data().registry("minecraft:worldgen/biome").unwrap();
        for id in 0..registry.entries.len() as u16 {
            let spawns = biome_spawns(id).unwrap();
            assert!((0.0..1.0).contains(&spawns.chance));
            for group in spawns.creature.iter().chain(&spawns.monster) {
                assert!(group.weight > 0 && group.least > 0 && group.least <= group.most);
            }
        }
        assert!(biome_spawns(registry.entries.len() as u16).is_none());
        assert_eq!(highest_spawn_chance(), 0.1);
    }
}
