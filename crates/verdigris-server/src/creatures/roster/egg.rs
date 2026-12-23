use verdigris_protocol::collision::Aabb;
use verdigris_protocol::{BlockPos, Direction, WORLD_MAX_Y, WORLD_MIN_Y, World, item_name_of_id};

use super::super::arrival::{Band, Moment, join};
use super::super::creature::{Creature, wrap};
use super::super::random::Random;
use super::super::species::{Species, species_of_name};
use super::super::terrain::{Ground, Terrain, obstacles, slide_all, traits, unlit};
use super::Creatures;
use crate::placement::offset;
use crate::registry::PlayerRegistry;
use crate::simulation::probe;
use crate::teleport::next_rand;

pub(crate) fn species_of_egg(item: i32) -> Option<&'static Species> {
    species_of_name(item_name_of_id(item)?.strip_suffix("_spawn_egg")?)
}

fn lower(creature: &mut Creature, ground: &Ground<'_>, cell: [f64; 3], depth: f64) {
    let area = Aabb {
        min: [cell[0], cell[1] + 1.0 - depth, cell[2]],
        max: cell.map(|side| side + 1.0),
    };
    let mut found = Vec::new();
    obstacles(ground, &area, &mut found);
    let fall = slide_all(creature.bounds(), &found, [0.0, -depth, 0.0]);
    creature.pos[1] += fall[1];
    creature.earlier = creature.pos;
}

impl Creatures {
    pub(crate) fn hatch(
        &self,
        registry: &PlayerRegistry,
        world: &World,
        species: &'static Species,
        clicked: BlockPos,
        face: Direction,
    ) -> Option<i32> {
        let moment = Moment::now(registry);
        if species.is_barred(moment.difficulty) {
            return None;
        }
        let ground = Ground::new(world, &unlit);
        let solid = traits(ground.state([clicked.x, clicked.y, clicked.z])).shaped;
        let target = if solid {
            offset(clicked, face)
        } else {
            clicked
        };
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&target.y)
            || !world.is_chunk_loaded(target.x >> 4, target.z >> 4)
        {
            return None;
        }
        let onto = solid && face == Direction::Up;
        let cell = [target.x, target.y, target.z].map(f64::from);
        let above = [cell[0] + 0.5, cell[1] + 1.0, cell[2] + 0.5];
        let mut store = self.lock();
        let store = &mut *store;
        let own = Random::seeded(next_rand(&mut store.rng) as i64);
        let yaw = wrap(store.dice.float() * 360.0);
        let mut creature = Creature::new(species, above, yaw, own);
        lower(&mut creature, &ground, cell, if onto { 2.0 } else { 1.0 });
        let feet @ [x, y, z] = creature.feet();
        let biome = probe(world, |level| level.biome(BlockPos { x, y, z }));
        let setting = moment.setting(world, feet, biome);
        let (band, rng) = (&mut Band::default(), &mut store.rng);
        let mount = join(&mut creature, band, &setting, rng, &mut store.dice);
        let note = creature.voice().idle.map(|name| creature.cry(name));
        let pos = creature.pos;
        let id = store.add(creature)?;
        store.notes.extend(note);
        store.tell(store.links.len() - 1, pos);
        if let Some(mount) = mount {
            store.add(mount);
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::{block_of_state, default_state_of_name, item_id_of_name, state_with};

    use super::super::super::species::ZOMBIE;
    use super::super::super::zombie::tests::{RISINGS, rows};
    use super::*;
    use crate::difficulty::Difficulty;
    use crate::presence::scene::{ids, packets, scene};
    use crate::simulation::TickingSections;
    use verdigris_protocol::survival::packet_ids::clientbound as survival_cb;

    const FLOOR: BlockPos = BlockPos { x: 3, y: -61, z: 5 };

    #[test]
    fn chaque_espece_a_son_oeuf() {
        for name in [
            "cow", "pig", "sheep", "chicken", "zombie", "spider", "creeper", "skeleton",
        ] {
            let item = item_id_of_name(&format!("minecraft:{name}_spawn_egg")).unwrap();
            let species = species_of_egg(item).unwrap();
            assert_eq!(species.name, format!("minecraft:{name}"));
        }
        for other in ["minecraft:warden_spawn_egg", "minecraft:egg"] {
            assert!(species_of_egg(item_id_of_name(other).unwrap()).is_none());
        }
    }

    fn hatched(clicked: BlockPos, face: Direction, block: Option<i32>) -> Option<[f64; 3]> {
        let (registry, world, mut channels) = scene(1);
        let sections = &mut TickingSections::default();
        registry.creatures.tick(&registry, &world, sections);
        if let Some(state) = block {
            world.place_state(clicked, state as u16, 0);
        }
        let cow = species_of_name("minecraft:cow").unwrap();
        registry
            .creatures
            .hatch(&registry, &world, cow, clicked, face)?;
        assert!(ids(&packets(&mut channels[0])).contains(&survival_cb::SOUND));
        let store = registry.creatures.lock();
        let creature = store.herd.get(0).unwrap();
        assert!((-180.0..180.0).contains(&creature.yaw));
        assert_eq!(creature.age, 0);
        assert!(creature.stretched().is_some());
        Some(creature.pos)
    }

    #[test]
    fn un_creeper_sort_de_son_oeuf_sans_un_bruit() {
        let (registry, world, mut channels) = scene(1);
        let creeper = species_of_name("minecraft:creeper").unwrap();
        let creatures = &registry.creatures;
        let born = creatures.hatch(&registry, &world, creeper, FLOOR, Direction::Up);
        assert!(born.is_some());
        let shown = ids(&packets(&mut channels[0]));
        assert!(!shown.contains(&survival_cb::SOUND));
    }

    #[test]
    fn un_oeuf_de_zombie_ne_sert_a_rien_en_paisible() {
        let egg = item_id_of_name("minecraft:zombie_spawn_egg").unwrap();
        for told in rows(RISINGS, "eggs") {
            let (registry, world, _channels) = scene(1);
            let onto = told[1] == true;
            let parent = registry.spawn_creature("minecraft:zombie", [8.5, -60.0, 8.5]);
            registry.update_difficulty(|state| {
                state.value = Difficulty::parse(told[0].as_str().unwrap()).unwrap();
                true
            });
            let creatures = &registry.creatures;
            let used = if onto {
                let touched = creatures.touch(&registry, &world, parent.unwrap(), egg);
                touched.is_some()
            } else {
                let below = BlockPos { x: 8, y: -61, z: 8 };
                let born = creatures.hatch(&registry, &world, &ZOMBIE, below, Direction::Up);
                born.is_some()
            };
            assert_eq!(used, told[2] == "Success", "{told}");
            let store = creatures.lock();
            let kinds = (0..store.herd.len()).map(|slot| store.herd.get(slot).unwrap().species);
            let born = kinds.filter(|kind| **kind == ZOMBIE).count() - 1;
            assert_eq!(born as i64, told[4].as_i64().unwrap(), "{told}");
        }
    }

    #[test]
    fn l_oeuf_pose_la_creature_contre_la_face_cliquee() {
        let up = Direction::Up;
        assert_eq!(hatched(FLOOR, up, None), Some([3.5, -60.0, 5.5]));
        let side = BlockPos { y: -58, ..FLOOR };
        let stone = default_state_of_name("minecraft:stone");
        assert_eq!(
            hatched(side, Direction::East, stone),
            Some([4.5, -58.0, 5.5])
        );
        let slab = default_state_of_name("minecraft:stone_slab").unwrap();
        let slab = state_with(block_of_state(slab), &[("type", "bottom")]);
        let floor = BlockPos { y: -60, ..FLOOR };
        assert_eq!(hatched(floor, up, slab), Some([3.5, -59.5, 5.5]));
        let grass = default_state_of_name("minecraft:short_grass");
        assert_eq!(hatched(floor, up, grass), Some([3.5, -60.0, 5.5]));
        let summit = BlockPos {
            y: WORLD_MAX_Y,
            ..FLOOR
        };
        assert_eq!(hatched(summit, up, stone), None);
    }
}
