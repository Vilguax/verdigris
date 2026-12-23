use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use tracing::error;
use verdigris_protocol::static_registries::ENTITY_TYPE_REGISTRY;
use verdigris_protocol::{
    BlockEntity, BlockPos, ChunkColumn, ChunkGenerator, MIN_Y, PendingLoot, biome_index,
    block_entity_type, block_index, plains_biome_id, static_registry_id,
};
use verdigris_worldgen::feature::region::GeneratedEntity;
use verdigris_worldgen::feature::zoom::biome_cell;
use verdigris_worldgen::feature::{
    Decoration, DecorationContext, EmissionPlan, ProtoChunk, TerrainFeatureWorld,
};
use verdigris_worldgen::{ChunkTerrain, SearchState, WorldGenerator, zoom_seed};

use crate::creatures::populate;
use crate::generator::GenMetrics;

struct DecorationState {
    world: TerrainFeatureWorld,
    ctx: DecorationContext,
    decorated: HashSet<(i32, i32)>,
    emitted: HashSet<(i32, i32)>,
    building: HashSet<(i32, i32)>,
}

pub struct DecoratedGenerator {
    state: Mutex<DecorationState>,
    built: Condvar,
    decoration: Decoration,
    generator: Arc<WorldGenerator>,
    metrics: Arc<GenMetrics>,
    seed: i64,
    zoom: i64,
    biome: u16,
    height: usize,
}

struct Scratch {
    terrain: ChunkTerrain,
    search: SearchState,
}

thread_local! {
    static SCRATCH: RefCell<Option<Scratch>> = const { RefCell::new(None) };
}

impl DecoratedGenerator {
    pub fn new(
        generator: Arc<WorldGenerator>,
        seed: i64,
        metrics: Arc<GenMetrics>,
    ) -> Result<Self, String> {
        let decoration = Decoration::embedded().map_err(|err| err.to_string())?;
        let biome = plains_biome_id().map_err(|err| err.to_string())? as u16;
        let height = generator.height();
        let world = TerrainFeatureWorld::new(Arc::clone(&generator));
        Ok(DecoratedGenerator {
            state: Mutex::new(DecorationState {
                world,
                ctx: DecorationContext::new(),
                decorated: HashSet::new(),
                emitted: HashSet::new(),
                building: HashSet::new(),
            }),
            built: Condvar::new(),
            decoration,
            generator,
            metrics,
            seed,
            zoom: zoom_seed(seed),
            biome,
            height,
        })
    }

    fn build_proto(&self, cx: i32, cz: i32) -> ProtoChunk {
        SCRATCH.with(|cell| {
            let mut slot = cell.borrow_mut();
            let scratch = slot.get_or_insert_with(|| Scratch {
                terrain: self.generator.terrain(),
                search: SearchState::new(),
            });
            match self.generator.fill_chunk(cx, cz, &mut scratch.terrain) {
                Ok(()) => ProtoChunk::from_terrain(
                    &self.generator,
                    cx,
                    cz,
                    &scratch.terrain,
                    &mut scratch.search,
                ),
                Err(err) => {
                    error!(
                        x = cx,
                        z = cz,
                        erreur = %err,
                        "remplissage de chunk échoué, prototype d'air inséré"
                    );
                    ProtoChunk::empty(&self.generator, cx, cz, &mut scratch.search)
                }
            }
        })
    }

    fn emit_column(&self, world: &TerrainFeatureWorld, cx: i32, cz: i32) -> ChunkColumn {
        let mut column = ChunkColumn::empty(self.biome);
        if let Some(states) = world.column_states(cx, cz) {
            for lz in 0..16usize {
                for lx in 0..16usize {
                    let base = (lx + 16 * lz) * self.height;
                    for j in 0..self.height {
                        let state = states[base + j];
                        if state != 0 {
                            column.sections[j / 16].states[block_index(lx, j % 16, lz)] = state;
                        }
                    }
                }
            }
        }
        if let Some(biomes) = world.column_biomes(cx, cz) {
            for (j, section) in column.sections.iter_mut().enumerate() {
                for yl in 0..4usize {
                    let qy = j * 4 + yl;
                    for qz in 0..4usize {
                        for qx in 0..4usize {
                            section.biomes[biome_index(qx, yl, qz)] = biomes[qy * 16 + qz * 4 + qx];
                        }
                    }
                }
            }
        }
        for ((x, y, z), generated) in world.generated_entities(cx, cz) {
            keep_generated(&mut column, (x & 15) as u8, y, (z & 15) as u8, generated);
        }
        column
    }

    fn build_many(&self, claimed: &[(i32, i32)]) -> Vec<((i32, i32), ProtoChunk)> {
        let workers = claimed.len().min(TERRAIN_WORKERS);
        if workers <= 1 {
            return claimed
                .iter()
                .map(|&p| (p, self.build_proto(p.0, p.1)))
                .collect();
        }
        let per_worker = claimed.len().div_ceil(workers);
        std::thread::scope(|scope| {
            let handles: Vec<_> = claimed
                .chunks(per_worker)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|&p| (p, self.build_proto(p.0, p.1)))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap())
                .collect()
        })
    }

    fn generate_column(&self, cx: i32, cz: i32) -> ChunkColumn {
        let mut guard = self.state.lock().unwrap();
        loop {
            if guard.emitted.contains(&(cx, cz)) {
                self.forget(&mut guard);
            }
            let plan = EmissionPlan::new((cx, cz), |p| guard.decorated.contains(&p));
            let missing: Coords = plan
                .terrain
                .iter()
                .copied()
                .filter(|p| !guard.world.is_loaded(p.0, p.1))
                .collect();
            if missing.is_empty() {
                self.decorate(&mut guard, &plan.decorations);
                return self.emit(&mut guard, cx, cz);
            }
            let mine: Coords = missing
                .into_iter()
                .filter(|p| guard.building.insert(*p))
                .collect();
            if mine.is_empty() {
                guard = self.built.wait(guard).unwrap();
                continue;
            }
            drop(guard);
            let claim = Claim {
                owner: self,
                points: &mine,
            };
            let built = self.build_many(&mine);
            guard = self.state.lock().unwrap();
            std::mem::forget(claim);
            for (p, proto) in built {
                guard.world.insert_chunk(p.0, p.1, proto);
                guard.building.remove(&p);
            }
            self.built.notify_all();
        }
    }

    fn biome(&self, pos: BlockPos) -> u16 {
        let (x, y, z) = biome_cell(self.zoom, pos.x, pos.y, pos.z);
        let source = &self.generator.material().biome_source;
        let grid = source.grid(x >> 2, z >> 2, &mut SearchState::new());
        let level = (y - (MIN_Y >> 2)) as usize;
        let cell = level * 16 + (z & 3) as usize * 4 + (x & 3) as usize;
        grid.get(cell).copied().unwrap_or(self.biome)
    }

    fn forget(&self, state: &mut DecorationState) {
        state.world = TerrainFeatureWorld::new(Arc::clone(&self.generator));
        state.decorated.clear();
        state.emitted.clear();
    }

    fn decorate(&self, state: &mut DecorationState, places: &[(i32, i32)]) {
        for &(x, z) in places {
            let mut region = state.world.region(x, z);
            if let Err(err) =
                self.decoration
                    .decorate_chunk(&mut region, &mut state.ctx, self.seed, x, z)
            {
                error!(
                    x,
                    z,
                    erreur = %err,
                    "décoration de chunk échouée, poses partielles conservées"
                );
            }
            state.decorated.insert((x, z));
        }
    }

    fn emit(&self, state: &mut DecorationState, cx: i32, cz: i32) -> ChunkColumn {
        let column = self.emit_column(&state.world, cx, cz);
        state.emitted.insert((cx, cz));
        state.world.remove_chunk(cx, cz);
        if state.world.chunk_count() > RESIDENT_LIMIT {
            self.forget(state);
        }
        column
    }
}

fn keep_generated(column: &mut ChunkColumn, x: u8, y: i32, z: u8, generated: &GeneratedEntity) {
    let state = column.state_at(x as usize, (y - MIN_Y) as usize, z as usize);
    let Some(kind) = block_entity_type(i32::from(state)) else {
        return;
    };
    let mut entity = BlockEntity::empty(kind);
    let kept = match generated {
        GeneratedEntity::Loot { table, seed } => entity.set_loot(PendingLoot {
            table: table.clone(),
            seed: *seed,
        }),
        GeneratedEntity::Spawner(creature) => static_registry_id(ENTITY_TYPE_REGISTRY, creature)
            .is_some_and(|creature| entity.set_creature(creature)),
    };
    if kept {
        column.insert_block_entity(x, y, z, entity);
    }
}

const TERRAIN_WORKERS: usize = 16;
const RESIDENT_LIMIT: usize = 4096;

type Coords = Vec<(i32, i32)>;

struct Claim<'a> {
    owner: &'a DecoratedGenerator,
    points: &'a [(i32, i32)],
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.owner.state.lock() {
            for p in self.points {
                guard.building.remove(p);
            }
        }
        self.owner.built.notify_all();
    }
}

impl ChunkGenerator for DecoratedGenerator {
    fn generate(&self, chunk_x: i32, chunk_z: i32) -> ChunkColumn {
        let start = Instant::now();
        let mut column = self.generate_column(chunk_x, chunk_z);
        populate(&mut column, self.seed, (chunk_x, chunk_z), |pos| {
            self.biome(pos)
        });
        self.metrics
            .record(start.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        column
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::{Barrier, OnceLock, mpsc};
    use std::thread;
    use std::time::Duration;
    use verdigris_protocol::static_registries::{BLOCK_ENTITY_TYPE_REGISTRY, static_registry_name};
    use verdigris_protocol::{FlatGenerator, default_state_of_name};
    use verdigris_worldgen::AquiferMode;
    use verdigris_worldgen::chunk_fill::CHUNK_WIDTH;

    const GUARD: Duration = Duration::from_secs(120);

    const SEED: i64 = 20_261_029;

    fn generator() -> Arc<WorldGenerator> {
        static SHARED: OnceLock<Arc<WorldGenerator>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| Arc::new(WorldGenerator::new(SEED).expect("generator"))))
    }

    fn decorated(generator: Arc<WorldGenerator>) -> DecoratedGenerator {
        DecoratedGenerator::new(generator, SEED, Arc::new(GenMetrics::default()))
            .expect("decorated")
    }

    fn column_has_terrain(column: &ChunkColumn) -> bool {
        column
            .sections
            .iter()
            .any(|s| s.states.iter().any(|&st| st != 0))
    }

    fn reference_column(generator: Arc<WorldGenerator>, cx: i32, cz: i32) -> (Vec<u16>, Vec<u16>) {
        let decoration = Decoration::embedded().expect("decoration");
        let mut world = TerrainFeatureWorld::new(generator);
        let plan = EmissionPlan::new((cx, cz), |_| false);
        for (nx, nz) in plan.terrain {
            world.load_chunk(nx, nz).expect("load terrain");
        }
        let mut ctx = DecorationContext::new();
        for (nx, nz) in plan.decorations {
            let mut region = world.region(nx, nz);
            decoration
                .decorate_chunk(&mut region, &mut ctx, SEED, nx, nz)
                .expect("decorate");
        }
        let height = world.height();
        let min_y = world.min_y();
        let mut states = vec![0u16; height * 256];
        for lz in 0..CHUNK_WIDTH {
            for lx in 0..CHUNK_WIDTH {
                for j in 0..height {
                    let y = min_y + j as i32;
                    states[(lx + CHUNK_WIDTH * lz) * height + j] =
                        world.state_at(cx, cz, lx, y, lz);
                }
            }
        }
        let biomes = world.column_biomes(cx, cz).expect("biomes").to_vec();
        (states, biomes)
    }

    #[test]
    fn worldgen_protocol_state_correspondence() {
        let generator = generator();
        let world = TerrainFeatureWorld::new(Arc::clone(&generator));
        let worldgen_states = world.material_default_states();
        for (name, &wg) in generator
            .material()
            .blocks
            .iter()
            .zip(worldgen_states.iter())
        {
            let proto = default_state_of_name(name)
                .unwrap_or_else(|| panic!("bloc absent du registre protocole: {name}"))
                as u16;
            assert_eq!(wg, proto, "état divergent pour {name}");
        }
    }

    #[test]
    #[ignore = "génération de terrain coûteuse en debug: lancer avec --ignored ou en release"]
    fn central_chunk_matches_reference() {
        let generator = generator();
        let (reference, reference_biomes) = reference_column(Arc::clone(&generator), 4, -3);
        let dec = decorated(generator);
        let column = dec.generate(4, -3);
        let height = dec.height;
        for lz in 0..16usize {
            for lx in 0..16usize {
                for j in 0..height {
                    let want = reference[(lx + 16 * lz) * height + j];
                    let got = column.sections[j / 16].states[block_index(lx, j % 16, lz)];
                    assert_eq!(want, got, "divergence d'état en ({lx},{j},{lz})");
                }
            }
        }
        for (j, section) in column.sections.iter().enumerate() {
            for yl in 0..4usize {
                let qy = j * 4 + yl;
                for qz in 0..4usize {
                    for qx in 0..4usize {
                        let want = reference_biomes[qy * 16 + qz * 4 + qx];
                        let got = section.biomes[biome_index(qx, yl, qz)];
                        assert_eq!(want, got, "divergence de biome en ({qx},{qy},{qz})");
                    }
                }
            }
        }
        let bedrock = default_state_of_name("minecraft:bedrock").unwrap() as u16;
        let has_bedrock = (0..16usize).any(|lz| {
            (0..16usize).any(|lx| column.sections[0].states[block_index(lx, 0, lz)] == bedrock)
        });
        assert!(has_bedrock, "terrain présent: bedrock en bas du chunk");
    }

    #[test]
    #[ignore = "génération de terrain coûteuse en debug: lancer avec --ignored ou en release"]
    fn release_zone_bounds_and_contents() {
        let dec = decorated(generator());
        let iron = default_state_of_name("minecraft:iron_ore").unwrap() as u16;
        let deep_iron = default_state_of_name("minecraft:deepslate_iron_ore").unwrap() as u16;
        let sediments: Vec<u16> = ["minecraft:clay", "minecraft:gravel", "minecraft:sand"]
            .iter()
            .map(|n| default_state_of_name(n).unwrap() as u16)
            .collect();
        let bedrock = default_state_of_name("minecraft:bedrock").unwrap() as u16;
        let mut found_ore = false;
        let mut found_sediment = false;
        let mut found_terrain = false;
        for cz in 0..6 {
            for cx in 0..6 {
                let column = dec.generate(cx, cz);
                for section in &column.sections {
                    for &state in section.states.iter() {
                        if state == iron || state == deep_iron {
                            found_ore = true;
                        }
                        if sediments.contains(&state) {
                            found_sediment = true;
                        }
                        if state == bedrock {
                            found_terrain = true;
                        }
                    }
                }
            }
        }
        assert!(found_terrain, "terrain présent dans la zone");
        assert!(found_ore, "au moins un minerai de fer posé");
        assert!(
            found_sediment,
            "au moins un bloc d'argile, gravier ou sable posé"
        );
        let guard = dec.state.lock().unwrap();
        for &(px, pz) in guard.emitted.iter() {
            assert!(
                !guard.world.is_loaded(px, pz),
                "prototype émis ({px},{pz}) non libéré"
            );
        }
        assert!(
            guard.world.chunk_count() <= 160,
            "nombre de prototypes résidents borné: {}",
            guard.world.chunk_count()
        );
    }

    fn blocks_of(dec: &DecoratedGenerator, place: (i32, i32)) -> Vec<Vec<u16>> {
        let column = dec.generate(place.0, place.1);
        column.sections.iter().map(|s| s.states.to_vec()).collect()
    }

    #[test]
    fn exploration_order_does_not_change_the_blocks() {
        let zone = [(-215, 3), (-214, 3), (-215, 4), (-214, 4)];
        let near = decorated(generator());
        let expected: Vec<_> = zone.iter().map(|p| blocks_of(&near, *p)).collect();
        let far = decorated(generator());
        for place in [(-211, 6), (-217, 2)] {
            far.generate(place.0, place.1);
        }
        for (place, expected) in zone.iter().zip(&expected).rev() {
            assert!(blocks_of(&far, *place) == *expected, "chunk {place:?}");
        }
        let log = default_state_of_name("minecraft:dark_oak_log").unwrap() as u16;
        assert!(expected.iter().flatten().flatten().any(|s| *s == log));
    }

    #[test]
    #[ignore = "génération de terrain coûteuse en debug: lancer avec --ignored ou en release"]
    fn a_chunk_asked_twice_is_the_same() {
        let dec = decorated(generator());
        let first = blocks_of(&dec, (4, -3));
        dec.generate(5, -3);
        assert!(blocks_of(&dec, (4, -3)) == first);
    }

    #[test]
    #[ignore = "génération de terrain coûteuse en debug: lancer avec --ignored ou en release"]
    fn concurrent_distinct_chunks_no_deadlock() {
        let dec = Arc::new(decorated(generator()));
        let coords: Vec<(i32, i32)> = (0..8).map(|i| (i % 4, i / 4)).collect();
        let barrier = Arc::new(Barrier::new(coords.len()));
        let (tx, rx) = mpsc::channel();
        let handles: Vec<_> = coords
            .into_iter()
            .map(|(cx, cz)| {
                let dec = Arc::clone(&dec);
                let barrier = Arc::clone(&barrier);
                let tx = tx.clone();
                thread::spawn(move || {
                    barrier.wait();
                    let column = dec.generate(cx, cz);
                    assert!(
                        column_has_terrain(&column),
                        "chunk ({cx},{cz}) a du terrain"
                    );
                    tx.send(()).unwrap();
                })
            })
            .collect();
        drop(tx);
        for _ in 0..handles.len() {
            rx.recv_timeout(GUARD)
                .expect("génération concurrente sans interblocage (timeout de garde)");
        }
        for h in handles {
            h.join().expect("thread sans panique");
        }
    }

    #[test]
    #[ignore = "génération de terrain coûteuse en debug: lancer avec --ignored ou en release"]
    fn overlapping_neighbors_no_double_decoration() {
        let dec = Arc::new(decorated(generator()));
        let iron = default_state_of_name("minecraft:iron_ore").unwrap() as u16;
        let deep_iron = default_state_of_name("minecraft:deepslate_iron_ore").unwrap() as u16;
        let sediments: Vec<u16> = ["minecraft:clay", "minecraft:gravel", "minecraft:sand"]
            .iter()
            .map(|n| default_state_of_name(n).unwrap() as u16)
            .collect();
        let decorated_in = |column: &ChunkColumn| -> bool {
            column.sections.iter().any(|s| {
                s.states
                    .iter()
                    .any(|&st| st == iron || st == deep_iron || sediments.contains(&st))
            })
        };
        for round in 0..4 {
            let base = round * 10;
            let pair = [(base, 0), (base + 1, 0)];
            let barrier = Arc::new(Barrier::new(pair.len()));
            let (tx, rx) = mpsc::channel();
            let handles: Vec<_> = pair
                .into_iter()
                .map(|(cx, cz)| {
                    let dec = Arc::clone(&dec);
                    let barrier = Arc::clone(&barrier);
                    let tx = tx.clone();
                    thread::spawn(move || {
                        barrier.wait();
                        tx.send(dec.generate(cx, cz)).unwrap();
                    })
                })
                .collect();
            drop(tx);
            let mut columns = Vec::new();
            for _ in 0..handles.len() {
                columns.push(
                    rx.recv_timeout(GUARD)
                        .expect("génération concurrente sans interblocage (timeout de garde)"),
                );
            }
            for h in handles {
                h.join().expect("thread sans panique");
            }
            for column in &columns {
                assert!(column_has_terrain(column), "colonne concurrente non vide");
            }
            assert!(
                columns.iter().any(&decorated_in),
                "décoration présente dans les sorties du tour {round}"
            );
        }
    }

    #[test]
    fn flat_generator_unchanged() {
        let flat = FlatGenerator::new().expect("flat");
        let column = flat.generate(3, -4);
        let bedrock = default_state_of_name("minecraft:bedrock").unwrap() as u16;
        let dirt = default_state_of_name("minecraft:dirt").unwrap() as u16;
        let grass = default_state_of_name("minecraft:grass_block").unwrap() as u16;
        assert_eq!(column.sections[0].states[block_index(0, 0, 0)], bedrock);
        assert_eq!(column.sections[0].states[block_index(0, 1, 0)], dirt);
        assert_eq!(column.sections[0].states[block_index(0, 2, 0)], dirt);
        assert_eq!(column.sections[0].states[block_index(0, 3, 0)], grass);
    }

    fn generated_entities(column: &ChunkColumn, cx: i32, cz: i32) -> Value {
        let mut found = Vec::new();
        for (x, z, y, entity) in column.block_entities() {
            let kind = static_registry_name(BLOCK_ENTITY_TYPE_REGISTRY, entity.kind()).unwrap();
            let (x, z) = (cx * 16 + i32::from(x), cz * 16 + i32::from(z));
            let shown = match (entity.loot(), entity.creature()) {
                (Some(loot), _) => json!([x, y, z, kind, loot.table, loot.seed]),
                (None, Some(creature)) => {
                    let creature = static_registry_name(ENTITY_TYPE_REGISTRY, creature).unwrap();
                    json!([x, y, z, kind, creature])
                }
                (None, None) => continue,
            };
            found.push(((x, y, z), shown));
        }
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, shown)| shown).collect()
    }

    #[test]
    fn generated_chests_and_spawners_match_vanilla() {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests-data/oracle-coffres/generes.json"
        ));
        let chunks: Vec<Value> = serde_json::from_str(text).unwrap();
        let carved = WorldGenerator::with_options(SEED, AquiferMode::Noise, true).unwrap();
        let world = decorated(Arc::new(carved));
        for chunk in &chunks {
            let [cx, cz] = [0, 1].map(|at| chunk[at].as_i64().unwrap() as i32);
            let found = generated_entities(&world.generate(cx, cz), cx, cz);
            assert_eq!(found, chunk[2], "chunk {cx} {cz}");
        }
    }
}
