use std::sync::{LazyLock, Mutex};

use verdigris_protocol::{RecipeKind, RecipesUsed, World, chebyshev, chunk_coord, recipe_book};

use crate::diffuse_block_changes;
use crate::registry::PlayerRegistry;
use crate::simulation::PLANNED_MARGIN;
use crate::teleport::{next_rand, seed_rng};

const NOBODY: u128 = 0;

static LUCK: LazyLock<Mutex<u64>> = LazyLock::new(|| Mutex::new(seed_rng()));

fn draw() -> f32 {
    (next_rand(&mut LUCK.lock().unwrap()) >> 40) as f32 / (1u32 << 24) as f32
}

pub(crate) fn tick(registry: &PlayerRegistry, world: &World) {
    let players: Vec<(i32, i32)> = registry.with_watchers(|watchers| {
        watchers
            .iter()
            .map(|watcher| (chunk_coord(watcher.x), chunk_coord(watcher.z)))
            .collect()
    });
    let reach = registry.distances().simulation + PLANNED_MARGIN;
    let switched = world.tick_furnaces(|x, z| {
        players
            .iter()
            .any(|&player| chebyshev(player, (x, z)) <= reach)
    });
    diffuse_block_changes(registry, world, NOBODY, &switched);
    for (pos, used) in world.take_spilled_cooking() {
        let center = [pos.x, pos.y, pos.z].map(|block| f64::from(block) + 0.5);
        release_experience(registry, center, &used);
    }
}

pub(crate) fn release_experience(registry: &PlayerRegistry, at: [f64; 3], used: &RecipesUsed) {
    for points in experience_points(used, draw) {
        registry.drop_experience(at, points);
    }
}

fn experience_points(used: &RecipesUsed, mut draw: impl FnMut() -> f32) -> Vec<i32> {
    used.iter()
        .filter_map(|(id, &count)| {
            let (RecipeKind::Smelting(recipe)
            | RecipeKind::Blasting(recipe)
            | RecipeKind::Smoking(recipe)) = &recipe_book().recipe(id)?.kind
            else {
                return None;
            };
            let due = count as f32 * recipe.experience;
            let rest = due.fract();
            let points = due as i32 + i32::from(rest > 0.0 && draw() < rest);
            (points > 0).then_some(points)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::{
        ItemStack, block_update_payload, default_state_of_name, item_id_of_name,
    };

    use super::*;
    use crate::play_cb;
    use crate::registry::Outbound;

    const IRON: &str = "minecraft:iron_ingot_from_smelting_raw_iron";

    fn loaded_furnace(world: &World, x: i32) {
        let state = default_state_of_name("minecraft:furnace").unwrap();
        world.set_state(x, -60, 0, state as u16);
        for (slot, name) in [(0, "minecraft:raw_iron"), (1, "minecraft:coal")] {
            let stack = ItemStack::new(item_id_of_name(name).unwrap(), 1);
            assert!(world.set_block_entity_slot(x, -60, 0, slot, stack));
        }
    }

    #[test]
    fn furnaces_burn_one_chunk_past_the_simulation_distance() {
        let registry =
            PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), 0).with_distances(10, 5);
        let world = World::flat().unwrap();
        let (near, far) = (-6 * 16, 7 * 16);
        loaded_furnace(&world, near);
        loaded_furnace(&world, far);
        let cold = world.state_at(near, -60, 0);
        tick(&registry, &world);
        assert_eq!(world.state_at(near, -60, 0), cold);

        let (sender, mut frames) = unbounded_channel();
        registry.register(1, 1, (0.5, -60.0, 0.5), "Bob".into(), 1, 0, sender);
        registry.update_sent_chunks(1, &HashSet::from([(-6, 0), (7, 0)]));
        registry.activate(1);
        while frames.try_recv().is_ok() {}
        tick(&registry, &world);
        assert_eq!(world.state_at(near, -60, 0), cold - 1);
        assert_eq!(world.state_at(far, -60, 0), cold);
        let place = verdigris_protocol::BlockPos {
            x: near,
            y: -60,
            z: 0,
        };
        let lit = block_update_payload(place, i32::from(cold) - 1);
        let Ok(Outbound::Frame(frame)) = frames.try_recv() else {
            panic!("allumage non diffusé");
        };
        assert_eq!(Some(frame), crate::frame_arc(play_cb::BLOCK_UPDATE, &lit));
        assert!(frames.try_recv().is_err());
    }

    #[test]
    fn experience_keeps_the_fraction_as_a_chance() {
        let points = |count, luck| experience_points(&RecipesUsed::from([(IRON, count)]), || luck);
        assert_eq!(points(2, 0.5), [1]);
        assert_eq!(points(2, 0.3), [2]);
        assert_eq!(points(3, 0.05), [3]);
        assert_eq!(points(3, 0.5), [2]);
        assert_eq!(points(1, 0.8), [0; 0]);
        assert_eq!(points(1, 0.6), [1]);
    }

    #[test]
    fn every_recipe_pays_on_its_own() {
        let used = RecipesUsed::from([
            ("minecraft:charcoal", 7),
            ("minecraft:gold_ingot_from_blasting_raw_gold", 2),
            ("minecraft:iron_ingot_from_blasting_raw_iron", 3),
        ]);
        assert_eq!(experience_points(&used, || 0.99), [1, 2, 2]);
        assert_eq!(experience_points(&used, || 0.0), [2, 2, 3]);
        assert!(
            (0..100)
                .map(|_| draw())
                .all(|luck| (0.0..1.0).contains(&luck))
        );
    }
}
