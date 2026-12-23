use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

use crate::blockentity::{BlockEntity, CONTAINER_SLOTS, LootSource, block_entity_type};
use crate::blocks::{block_of_state, default_state_of_name, with_property};
use crate::chunk::{ChunkColumn, MIN_Y, WORLD_HEIGHT, biome_index, block_index};
use crate::components::ItemComponents;
use crate::furnace::RecipesUsed;
use crate::play::{BlockPos, ItemStack, PlayError, plains_biome_id};
use crate::ticks::WorldTicks;

pub const BEDROCK: &str = "minecraft:bedrock";
pub const DIRT: &str = "minecraft:dirt";
pub const GRASS_BLOCK: &str = "minecraft:grass_block";

pub const BLOCK_REGISTRY: &str = "minecraft:block";

pub const WORLD_MIN_Y: i32 = MIN_Y;
pub const WORLD_MAX_Y: i32 = MIN_Y + WORLD_HEIGHT as i32 - 1;

pub const FLOOR_BEDROCK_Y: i32 = -64;
pub const FLOOR_DIRT_LOWER_Y: i32 = -63;
pub const FLOOR_DIRT_UPPER_Y: i32 = -62;
pub const FLOOR_GRASS_Y: i32 = -61;

pub trait ChunkGenerator: Send + Sync {
    fn generate(&self, chunk_x: i32, chunk_z: i32) -> ChunkColumn;
}

pub trait ChunkLoader: Send + Sync {
    fn load(&self, chunk_x: i32, chunk_z: i32) -> Option<ChunkColumn>;
}

fn block_state(name: &'static str) -> Result<u16, PlayError> {
    default_state_of_name(name)
        .map(|state| state as u16)
        .ok_or(PlayError::MissingEntry {
            registry: BLOCK_REGISTRY,
            entry: name,
        })
}

pub struct FlatGenerator {
    bedrock: u16,
    dirt: u16,
    grass: u16,
    biome: u16,
}

impl FlatGenerator {
    pub fn new() -> Result<Self, PlayError> {
        Ok(FlatGenerator {
            bedrock: block_state(BEDROCK)?,
            dirt: block_state(DIRT)?,
            grass: block_state(GRASS_BLOCK)?,
            biome: plains_biome_id()? as u16,
        })
    }
}

impl ChunkGenerator for FlatGenerator {
    fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
        let mut column = ChunkColumn::empty(self.biome);
        let floor = &mut column.sections[0];
        for z in 0..16 {
            for x in 0..16 {
                floor.states[block_index(x, 0, z)] = self.bedrock;
                floor.states[block_index(x, 1, z)] = self.dirt;
                floor.states[block_index(x, 2, z)] = self.dirt;
                floor.states[block_index(x, 3, z)] = self.grass;
            }
        }
        column
    }
}

pub type SharedChunk = Arc<Mutex<ChunkColumn>>;

type ChunkSlot = Arc<OnceLock<SharedChunk>>;

struct GenerationLimit {
    free: Mutex<usize>,
    available: Condvar,
}

struct GenerationPermit<'a> {
    limit: &'a GenerationLimit,
}

impl GenerationLimit {
    fn new(permits: usize) -> Self {
        GenerationLimit {
            free: Mutex::new(permits.max(1)),
            available: Condvar::new(),
        }
    }

    fn acquire(&self) -> GenerationPermit<'_> {
        let mut free = self.free.lock().unwrap();
        while *free == 0 {
            free = self.available.wait(free).unwrap();
        }
        *free -= 1;
        GenerationPermit { limit: self }
    }
}

impl Drop for GenerationPermit<'_> {
    fn drop(&mut self) {
        *self.limit.free.lock().unwrap() += 1;
        self.limit.available.notify_one();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEdit {
    pub pos: BlockPos,
    pub before: u16,
    pub after: u16,
    pub author: i32,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Replaced {
    pub before: u16,
    pub contents: Vec<ItemStack>,
}

pub type Settlers = HashMap<(i32, i32), Vec<Vec<u8>>>;

struct WorldInner {
    cache: HashMap<(i32, i32), ChunkSlot>,
    dirty: HashSet<(i32, i32)>,
    furnaces: HashSet<(i32, i32)>,
}

pub struct World {
    generator: Box<dyn ChunkGenerator>,
    loader: Option<Box<dyn ChunkLoader>>,
    limit: Option<GenerationLimit>,
    loot: Option<&'static dyn LootSource>,
    seed: i64,
    inner: Mutex<WorldInner>,
    spilled: Mutex<Vec<(BlockPos, RecipesUsed)>>,
    edits: Mutex<Vec<BlockEdit>>,
    ticks: Mutex<WorldTicks>,
    settlers: Mutex<Settlers>,
}

impl World {
    pub fn new(generator: Box<dyn ChunkGenerator>) -> Self {
        World {
            generator,
            loader: None,
            limit: None,
            loot: None,
            seed: 0,
            inner: Mutex::new(WorldInner {
                cache: HashMap::new(),
                dirty: HashSet::new(),
                furnaces: HashSet::new(),
            }),
            spilled: Mutex::new(Vec::new()),
            edits: Mutex::default(),
            ticks: Mutex::default(),
            settlers: Mutex::default(),
        }
    }

    pub fn with_loader(generator: Box<dyn ChunkGenerator>, loader: Box<dyn ChunkLoader>) -> Self {
        World {
            generator,
            loader: Some(loader),
            limit: None,
            loot: None,
            seed: 0,
            inner: Mutex::new(WorldInner {
                cache: HashMap::new(),
                dirty: HashSet::new(),
                furnaces: HashSet::new(),
            }),
            spilled: Mutex::new(Vec::new()),
            edits: Mutex::default(),
            ticks: Mutex::default(),
            settlers: Mutex::default(),
        }
    }

    pub fn with_generation_limit(mut self, permits: usize) -> Self {
        self.limit = Some(GenerationLimit::new(permits));
        self
    }

    pub fn with_loot(mut self, source: &'static dyn LootSource) -> Self {
        self.loot = Some(source);
        self
    }

    pub fn with_seed(mut self, seed: i64) -> Self {
        self.seed = seed;
        self
    }

    pub fn seed(&self) -> i64 {
        self.seed
    }

    fn unpack(&self, entity: &mut BlockEntity, biome: u16) -> bool {
        self.loot.is_some_and(|source| entity.unpack(source, biome))
    }

    fn unpack_at(&self, column: &mut ChunkColumn, x: u8, y: i32, z: u8) -> bool {
        let biome = biome_at(column, x, y, z);
        column
            .block_entities
            .get_mut(&(x, z, y))
            .is_some_and(|entity| self.unpack(entity, biome))
    }

    pub fn flat() -> Result<Self, PlayError> {
        Ok(World::new(Box::new(FlatGenerator::new()?)))
    }

    pub fn chunk(&self, chunk_x: i32, chunk_z: i32) -> SharedChunk {
        let slot = {
            let mut inner = self.inner.lock().unwrap();
            Arc::clone(
                inner
                    .cache
                    .entry((chunk_x, chunk_z))
                    .or_insert_with(|| Arc::new(OnceLock::new())),
            )
        };
        slot.get_or_init(|| {
            let _permit = self.limit.as_ref().map(GenerationLimit::acquire);
            Arc::new(Mutex::new(self.load_or_generate(chunk_x, chunk_z)))
        })
        .clone()
    }

    fn load_or_generate(&self, chunk_x: i32, chunk_z: i32) -> ChunkColumn {
        let mut column = if let Some(loader) = &self.loader
            && let Some(column) = loader.load(chunk_x, chunk_z)
        {
            column
        } else {
            self.generator.generate(chunk_x, chunk_z)
        };
        reconcile_block_entities(&mut column);
        let asleep = std::mem::take(&mut column.ticks);
        if !asleep.is_empty() {
            self.ticks().restore((chunk_x, chunk_z), asleep);
        }
        let settlers = std::mem::take(&mut column.creatures);
        if !settlers.is_empty() {
            self.settlers().insert((chunk_x, chunk_z), settlers);
        }
        if column
            .block_entities()
            .any(|(_, _, _, entity)| entity.furnace().is_some())
        {
            self.remember_furnace(chunk_x, chunk_z);
        }
        column
    }

    pub fn state_at(&self, x: i32, y: i32, z: i32) -> u16 {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return 0;
        }
        let column = self.chunk(x.div_euclid(16), z.div_euclid(16));
        let column = column.lock().unwrap();
        column.state_at(
            x.rem_euclid(16) as usize,
            (y - WORLD_MIN_Y) as usize,
            z.rem_euclid(16) as usize,
        )
    }

    pub fn set_state(&self, x: i32, y: i32, z: i32, state: u16) -> Vec<ItemStack> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return Vec::new();
        }
        let column = self.chunk(x.div_euclid(16), z.div_euclid(16));
        self.replace_state(&column, BlockPos { x, y, z }, state)
            .contents
    }

    pub fn place_state(&self, pos: BlockPos, state: u16, author: i32) -> Replaced {
        self.place_dressed(pos, state, author, &ItemComponents::EMPTY)
    }

    pub fn place_dressed(
        &self,
        pos: BlockPos,
        state: u16,
        author: i32,
        item: &ItemComponents,
    ) -> Replaced {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y) {
            return Replaced::default();
        }
        let column = self.chunk(pos.x.div_euclid(16), pos.z.div_euclid(16));
        let mut edits = self.edits();
        let replaced = self.replace_dressed(&column, pos, state, item);
        if replaced.before != state {
            edits.push(BlockEdit {
                pos,
                before: replaced.before,
                after: state,
                author,
            });
        }
        replaced
    }

    pub fn edits(&self) -> MutexGuard<'_, Vec<BlockEdit>> {
        self.edits.lock().unwrap()
    }

    pub fn ticks(&self) -> MutexGuard<'_, WorldTicks> {
        self.ticks.lock().unwrap()
    }

    pub fn settlers(&self) -> MutexGuard<'_, Settlers> {
        self.settlers.lock().unwrap()
    }

    pub fn loaded_chunk(&self, chunk_x: i32, chunk_z: i32) -> Option<SharedChunk> {
        self.inner
            .lock()
            .unwrap()
            .cache
            .get(&(chunk_x, chunk_z))
            .and_then(|slot| slot.get().cloned())
    }

    pub fn replace_state(&self, column: &SharedChunk, pos: BlockPos, state: u16) -> Replaced {
        self.replace_dressed(column, pos, state, &ItemComponents::EMPTY)
    }

    fn replace_dressed(
        &self,
        column: &SharedChunk,
        pos: BlockPos,
        state: u16,
        item: &ItemComponents,
    ) -> Replaced {
        let BlockPos { x, y, z } = pos;
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return Replaced::default();
        }
        let chunk_x = x.div_euclid(16);
        let chunk_z = z.div_euclid(16);
        let lx = x.rem_euclid(16) as u8;
        let lz = z.rem_euclid(16) as u8;
        let mut cooked = RecipesUsed::new();
        let mut furnace = false;
        let (before, contents) = {
            let mut column = column.lock().unwrap();
            let rel = (y - WORLD_MIN_Y) as usize;
            let index = block_index(lx as usize, rel % 16, lz as usize);
            let old = column.sections[rel / 16].states[index];
            column.sections[rel / 16].states[index] = state;
            if block_of_state(old as i32) == block_of_state(state as i32) {
                (old, Vec::new())
            } else {
                let mut removed = Vec::new();
                if let Some(mut entity) = column.remove_block_entity(lx, y, lz) {
                    self.unpack(&mut entity, biome_at(&column, lx, y, lz));
                    if !entity.keeps_contents() {
                        removed.extend(entity.non_empty_slots().map(|(_, stack)| stack));
                    }
                    cooked.extend(
                        entity
                            .furnace()
                            .into_iter()
                            .flat_map(|f| f.recipes_used.clone()),
                    );
                }
                if let Some(ty) = block_entity_type(state as i32) {
                    let mut entity = BlockEntity::empty(ty);
                    if !item.is_empty() {
                        entity.dress(item);
                    }
                    furnace = entity.furnace().is_some();
                    column.insert_block_entity(lx, y, lz, entity);
                }
                (old, removed)
            }
        };
        if furnace {
            self.remember_furnace(chunk_x, chunk_z);
        }
        if !cooked.is_empty() {
            self.spilled.lock().unwrap().push((pos, cooked));
        }
        if before != state {
            self.mark_dirty(chunk_x, chunk_z);
        }
        Replaced { before, contents }
    }

    pub fn block_entity_slots(
        &self,
        x: i32,
        y: i32,
        z: i32,
    ) -> Option<[ItemStack; CONTAINER_SLOTS]> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return None;
        }
        let column = self.chunk(x.div_euclid(16), z.div_euclid(16));
        let column = column.lock().unwrap();
        column
            .block_entity(x.rem_euclid(16) as u8, y, z.rem_euclid(16) as u8)
            .map(BlockEntity::slots)
    }

    pub fn block_entity(&self, pos: BlockPos) -> Option<BlockEntity> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y) {
            return None;
        }
        let column = self.chunk(pos.x.div_euclid(16), pos.z.div_euclid(16));
        let column = column.lock().unwrap();
        column
            .block_entity(
                pos.x.rem_euclid(16) as u8,
                pos.y,
                pos.z.rem_euclid(16) as u8,
            )
            .cloned()
    }

    pub fn open_container(&self, pos: BlockPos) -> Option<BlockEntity> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y) {
            return None;
        }
        let (chunk_x, chunk_z) = (pos.x.div_euclid(16), pos.z.div_euclid(16));
        let (lx, lz) = (pos.x.rem_euclid(16) as u8, pos.z.rem_euclid(16) as u8);
        let column = self.chunk(chunk_x, chunk_z);
        let (entity, unpacked) = {
            let mut column = column.lock().unwrap();
            let unpacked = self.unpack_at(&mut column, lx, pos.y, lz);
            (column.block_entity(lx, pos.y, lz).cloned(), unpacked)
        };
        if unpacked {
            self.mark_dirty(chunk_x, chunk_z);
        }
        entity
    }

    pub fn pack(&self, pos: BlockPos) -> Option<BlockEntity> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y) {
            return None;
        }
        let (chunk_x, chunk_z) = (pos.x.div_euclid(16), pos.z.div_euclid(16));
        let (lx, lz) = (pos.x.rem_euclid(16) as u8, pos.z.rem_euclid(16) as u8);
        let column = self.chunk(chunk_x, chunk_z);
        let (packed, changed) = {
            let mut column = column.lock().unwrap();
            let unpacked = self.unpack_at(&mut column, lx, pos.y, lz);
            let entity = column.block_entities.get_mut(&(lx, lz, pos.y))?;
            let packed = entity.clone();
            let emptied = entity.keeps_contents();
            if emptied {
                entity.clear_slots();
            }
            (packed, unpacked || emptied)
        };
        if changed {
            self.mark_dirty(chunk_x, chunk_z);
        }
        Some(packed)
    }

    pub fn take_recipes_used(&self, pos: BlockPos) -> RecipesUsed {
        let (chunk_x, chunk_z) = (pos.x.div_euclid(16), pos.z.div_euclid(16));
        let local = (
            pos.x.rem_euclid(16) as u8,
            pos.z.rem_euclid(16) as u8,
            pos.y,
        );
        let used = self
            .chunk(chunk_x, chunk_z)
            .lock()
            .unwrap()
            .block_entities
            .get_mut(&local)
            .and_then(BlockEntity::furnace_mut)
            .map(|furnace| std::mem::take(&mut furnace.recipes_used))
            .unwrap_or_default();
        if !used.is_empty() {
            self.mark_dirty(chunk_x, chunk_z);
        }
        used
    }

    pub fn set_block_entity_slot(
        &self,
        x: i32,
        y: i32,
        z: i32,
        slot: usize,
        stack: ItemStack,
    ) -> bool {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return false;
        }
        let chunk_x = x.div_euclid(16);
        let chunk_z = z.div_euclid(16);
        let column = self.chunk(chunk_x, chunk_z);
        let (lx, lz) = (x.rem_euclid(16) as u8, z.rem_euclid(16) as u8);
        let (ok, unpacked) = {
            let mut column = column.lock().unwrap();
            let unpacked = self.unpack_at(&mut column, lx, y, lz);
            let ok = column.set_block_entity_slot(lx, y, lz, slot, stack);
            (ok, unpacked)
        };
        if ok || unpacked {
            self.mark_dirty(chunk_x, chunk_z);
        }
        ok
    }

    pub fn with_container<R>(
        &self,
        x: i32,
        y: i32,
        z: i32,
        edit: impl FnOnce(&mut [ItemStack; CONTAINER_SLOTS]) -> R,
    ) -> Option<R> {
        if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
            return None;
        }
        let chunk_x = x.div_euclid(16);
        let chunk_z = z.div_euclid(16);
        let (lx, lz) = (x.rem_euclid(16) as u8, z.rem_euclid(16) as u8);
        let column = self.chunk(chunk_x, chunk_z);
        let (result, changed) = {
            let mut column = column.lock().unwrap();
            let mut changed = self.unpack_at(&mut column, lx, y, lz);
            let before = column.block_entity(lx, y, lz)?.slots();
            let mut slots = before.clone();
            let result = edit(&mut slots);
            for (index, (old, new)) in before.iter().zip(&slots).enumerate() {
                if old != new {
                    changed |= column.set_block_entity_slot(lx, y, lz, index, new.clone());
                }
            }
            (result, changed)
        };
        if changed {
            self.mark_dirty(chunk_x, chunk_z);
        }
        Some(result)
    }

    fn remember_furnace(&self, chunk_x: i32, chunk_z: i32) {
        self.inner
            .lock()
            .unwrap()
            .furnaces
            .insert((chunk_x, chunk_z));
    }

    pub fn tick_furnaces(&self, active: impl Fn(i32, i32) -> bool) -> Vec<BlockPos> {
        let mut chunks: Vec<(i32, i32)> = self
            .inner
            .lock()
            .unwrap()
            .furnaces
            .iter()
            .copied()
            .collect();
        chunks.retain(|&(x, z)| active(x, z));
        let mut switched = Vec::new();
        for (chunk_x, chunk_z) in chunks {
            let shared = self.chunk(chunk_x, chunk_z);
            let mut changed = false;
            {
                let mut column = shared.lock().unwrap();
                let ChunkColumn {
                    sections,
                    block_entities,
                    ..
                } = &mut *column;
                for (&(x, z, y), entity) in block_entities.iter_mut() {
                    let Some(tick) = entity.tick_furnace() else {
                        continue;
                    };
                    changed |= tick.changed;
                    let Some(lit) = tick.lit else {
                        continue;
                    };
                    let rel = (y - WORLD_MIN_Y) as usize;
                    let state = &mut sections[rel / 16].states
                        [block_index(x as usize, rel % 16, z as usize)];
                    let Some(next) =
                        with_property(i32::from(*state), "lit", if lit { "true" } else { "false" })
                    else {
                        continue;
                    };
                    if next != i32::from(*state) {
                        *state = next as u16;
                        switched.push(BlockPos {
                            x: chunk_x * 16 + i32::from(x),
                            y,
                            z: chunk_z * 16 + i32::from(z),
                        });
                    }
                }
            }
            if changed {
                self.mark_dirty(chunk_x, chunk_z);
            }
        }
        switched
    }

    pub fn take_spilled_cooking(&self) -> Vec<(BlockPos, RecipesUsed)> {
        std::mem::take(&mut *self.spilled.lock().unwrap())
    }

    pub fn mark_dirty(&self, chunk_x: i32, chunk_z: i32) {
        self.inner.lock().unwrap().dirty.insert((chunk_x, chunk_z));
    }

    pub fn take_dirty(&self) -> Vec<(i32, i32, ChunkColumn)> {
        let mut inner = self.inner.lock().unwrap();
        let coords: Vec<(i32, i32)> = inner.dirty.drain().collect();
        let mut out = Vec::with_capacity(coords.len());
        for (x, z) in coords {
            if let Some(slot) = inner.cache.get(&(x, z))
                && let Some(shared) = slot.get()
            {
                let mut column = shared.lock().unwrap().clone();
                column.ticks = self.ticks().save((x, z));
                column.creatures = self.settlers().get(&(x, z)).cloned().unwrap_or_default();
                out.push((x, z, column));
            }
        }
        out
    }

    pub fn is_chunk_loaded(&self, chunk_x: i32, chunk_z: i32) -> bool {
        self.inner
            .lock()
            .unwrap()
            .cache
            .get(&(chunk_x, chunk_z))
            .is_some_and(|slot| slot.get().is_some())
    }

    pub fn loaded_len(&self) -> usize {
        self.inner
            .lock()
            .unwrap()
            .cache
            .values()
            .filter(|slot| slot.get().is_some())
            .count()
    }

    pub fn dirty_len(&self) -> usize {
        self.inner.lock().unwrap().dirty.len()
    }
}

fn biome_at(column: &ChunkColumn, x: u8, y: i32, z: u8) -> u16 {
    let rel = (y - WORLD_MIN_Y) as usize;
    let cell = biome_index(x as usize / 4, rel % 16 / 4, z as usize / 4);
    column.sections[rel / 16].biomes[cell]
}

fn reconcile_block_entities(column: &mut ChunkColumn) {
    let ChunkColumn {
        sections,
        block_entities,
        ..
    } = column;
    let mut expected = HashMap::new();
    for (section_index, section) in sections.iter().enumerate() {
        for (index, &state) in section.states.iter().enumerate() {
            if let Some(ty) = block_entity_type(state as i32) {
                let x = (index % 16) as u8;
                let z = (index / 16 % 16) as u8;
                let y = (section_index * 16 + index / 256) as i32 + MIN_Y;
                expected.insert((x, z, y), ty);
            }
        }
    }
    block_entities.retain(|position, entity| expected.get(position) == Some(&entity.kind()));
    for (position, ty) in expected {
        block_entities
            .entry(position)
            .or_insert_with(|| BlockEntity::empty(ty));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockentity::PendingLoot;
    use crate::chunk::MIN_Y;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn state_at(column: &ChunkColumn, y: i32) -> u16 {
        let rel = (y - MIN_Y) as usize;
        column.sections[rel / 16].states[block_index(0, rel % 16, 0)]
    }

    #[test]
    fn flat_terrain_layers() {
        let generator = FlatGenerator::new().unwrap();
        let column = generator.generate(3, -7);

        assert_eq!(
            state_at(&column, FLOOR_BEDROCK_Y),
            block_state(BEDROCK).unwrap()
        );
        assert_eq!(
            state_at(&column, FLOOR_DIRT_LOWER_Y),
            block_state(DIRT).unwrap()
        );
        assert_eq!(
            state_at(&column, FLOOR_DIRT_UPPER_Y),
            block_state(DIRT).unwrap()
        );
        assert_eq!(
            state_at(&column, FLOOR_GRASS_Y),
            block_state(GRASS_BLOCK).unwrap()
        );
        assert_eq!(state_at(&column, FLOOR_GRASS_Y + 1), 0);
        assert_eq!(state_at(&column, 100), 0);
    }

    #[test]
    fn flat_terrain_biome_is_plains_everywhere() {
        let generator = FlatGenerator::new().unwrap();
        let column = generator.generate(0, 0);
        let plains = plains_biome_id().unwrap() as u16;
        for section in &column.sections {
            assert!(section.biomes.iter().all(|&biome| biome == plains));
        }
    }

    struct TenOfTheSeed;

    impl LootSource for TenOfTheSeed {
        fn fill(&self, loot: &PendingLoot, biome: u16, slots: &mut [ItemStack]) {
            assert_eq!(biome, plains_biome_id().unwrap() as u16);
            for slot in &mut slots[..10] {
                *slot = ItemStack::new(loot.seed as i32, 1);
            }
        }
    }

    fn world_with_loot(pos: BlockPos) -> World {
        let world = World::flat().unwrap().with_loot(&TenOfTheSeed);
        world.set_state(pos.x, pos.y, pos.z, block_state("minecraft:chest").unwrap());
        let shared = world.chunk(pos.x.div_euclid(16), pos.z.div_euclid(16));
        let at = (
            pos.x.rem_euclid(16) as u8,
            pos.z.rem_euclid(16) as u8,
            pos.y,
        );
        let pending = PendingLoot {
            table: "minecraft:chests/simple_dungeon".to_owned(),
            seed: 7,
        };
        let mut column = shared.lock().unwrap();
        assert!(
            column
                .block_entities
                .get_mut(&at)
                .unwrap()
                .set_loot(pending)
        );
        drop(column);
        world.take_dirty();
        world
    }

    const CHEST: BlockPos = BlockPos {
        x: -3,
        y: -60,
        z: 18,
    };

    #[test]
    fn the_first_opening_fills_the_chest_once() {
        let world = world_with_loot(CHEST);
        assert!(world.block_entity(CHEST).unwrap().loot().is_some());
        assert_eq!(world.dirty_len(), 0);
        let opened = world.open_container(CHEST).unwrap();
        assert_eq!(opened.loot(), None);
        assert_eq!(opened.non_empty_slots().count(), 10);
        assert_eq!(world.take_dirty().len(), 1);
        world.with_container(CHEST.x, CHEST.y, CHEST.z, |slots| {
            slots[0] = ItemStack::Empty;
        });
        world.take_dirty();
        let again = world.open_container(CHEST).unwrap();
        assert_eq!(again.non_empty_slots().count(), 9);
        assert_eq!(world.dirty_len(), 0);
    }

    #[test]
    fn any_first_access_fills_the_chest() {
        let world = world_with_loot(CHEST);
        assert_eq!(world.set_state(CHEST.x, CHEST.y, CHEST.z, 0).len(), 10);
        assert!(world.open_container(CHEST).is_none());

        let world = world_with_loot(CHEST);
        let seen = world.with_container(CHEST.x, CHEST.y, CHEST.z, |slots| slots[9].clone());
        assert_eq!(seen, Some(ItemStack::new(7, 1)));
        assert_eq!(world.dirty_len(), 1);

        let world = world_with_loot(CHEST);
        assert!(world.set_block_entity_slot(CHEST.x, CHEST.y, CHEST.z, 26, ItemStack::new(1, 5)));
        let entity = world.block_entity(CHEST).unwrap();
        assert_eq!(entity.non_empty_slots().count(), 11);
        assert_eq!(entity.loot(), None);
    }

    #[test]
    fn suspicious_blocks_keep_their_loot_to_themselves() {
        let world = World::flat().unwrap().with_loot(&TenOfTheSeed);
        let sand = block_state("minecraft:suspicious_sand").unwrap();
        world.set_state(1, -60, 1, sand);
        let shared = world.chunk(0, 0);
        let entity = PendingLoot {
            table: "minecraft:archaeology/desert_well".to_owned(),
            seed: 7,
        };
        let mut column = shared.lock().unwrap();
        assert!(
            column
                .block_entities
                .get_mut(&(1, 1, -60))
                .unwrap()
                .set_loot(entity)
        );
        drop(column);
        assert!(world.set_state(1, -60, 1, 0).is_empty());
    }

    #[test]
    fn a_shulker_box_packed_twice_gives_its_contents_once() {
        let world = World::flat().unwrap();
        let pos = BlockPos { x: 3, y: 70, z: 9 };
        let mut filled = BlockEntity::empty(
            block_entity_type(i32::from(first_state("minecraft:shulker_box"))).unwrap(),
        );
        assert!(filled.set_slot(4, item(64, 1)));
        let boxed = filled.components();
        for _ in 0..200 {
            let state = first_state("minecraft:shulker_box");
            world.place_dressed(pos, state, 1, &boxed);
            let taken: Vec<ItemStack> = std::thread::scope(|scope| {
                let breakers = [(); 2].map(|()| {
                    scope.spawn(|| {
                        let packed = world.pack(pos);
                        let spilled = world.place_state(pos, 0, 1).contents;
                        let kept = packed.into_iter().flat_map(|entity| entity.slots());
                        kept.chain(spilled).collect::<Vec<_>>()
                    })
                });
                breakers
                    .into_iter()
                    .flat_map(|breaker| breaker.join().unwrap())
                    .filter(|stack| *stack != ItemStack::Empty)
                    .collect()
            });
            assert_eq!(taken, [item(64, 1)]);
        }
    }

    #[test]
    fn opening_and_breaking_at_once_never_duplicates_nor_loses_loot() {
        for _ in 0..200 {
            let world = world_with_loot(CHEST);
            let start = std::sync::Barrier::new(3);
            let total = std::thread::scope(|scope| {
                let taken = scope.spawn(|| {
                    start.wait();
                    world.open_container(CHEST);
                    let grab = |slots: &mut [ItemStack; CONTAINER_SLOTS]| {
                        let mut taken = 0;
                        for slot in &mut slots[..4] {
                            taken += usize::from(*slot != ItemStack::Empty);
                            *slot = ItemStack::Empty;
                        }
                        taken
                    };
                    world
                        .with_container(CHEST.x, CHEST.y, CHEST.z, grab)
                        .unwrap_or(0)
                });
                let broken = scope.spawn(|| {
                    start.wait();
                    world.set_state(CHEST.x, CHEST.y, CHEST.z, 0).len()
                });
                start.wait();
                taken.join().unwrap() + broken.join().unwrap()
            });
            assert_eq!(total, 10);
        }
    }

    struct Counting {
        calls: Arc<AtomicUsize>,
    }

    impl ChunkGenerator for Counting {
        fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
            self.calls.fetch_add(1, Ordering::SeqCst);
            ChunkColumn::empty(0)
        }
    }

    #[test]
    fn each_chunk_generated_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let world = World::new(Box::new(Counting {
            calls: Arc::clone(&calls),
        }));

        let first = world.chunk(2, 5);
        let second = world.chunk(2, 5);
        world.chunk(2, 5);

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(world.loaded_len(), 1);

        world.chunk(2, 6);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(world.loaded_len(), 2);
    }

    #[test]
    fn generator_is_interchangeable() {
        let world = World::new(Box::new(FlatGenerator::new().unwrap()));
        let column = world.chunk(-4, 9);
        let column = column.lock().unwrap();
        assert_eq!(
            state_at(&column, FLOOR_BEDROCK_Y),
            block_state(BEDROCK).unwrap()
        );
    }

    #[test]
    fn set_and_read_state_round_trip() {
        let world = World::flat().unwrap();
        assert_eq!(world.state_at(3, -60, -7), 0);
        world.set_state(3, -60, -7, 10);
        assert_eq!(world.state_at(3, -60, -7), 10);
    }

    #[test]
    fn mutation_survives_chunk_reread() {
        let world = World::flat().unwrap();
        world.set_state(-1, 10, -1, 1);
        let column = world.chunk((-1i32).div_euclid(16), (-1i32).div_euclid(16));
        let column = column.lock().unwrap();
        let rel = (10 - WORLD_MIN_Y) as usize;
        let index = block_index(
            (-1i32).rem_euclid(16) as usize,
            rel % 16,
            (-1i32).rem_euclid(16) as usize,
        );
        assert_eq!(column.sections[rel / 16].states[index], 1);
    }

    #[test]
    fn section_counters_follow_mutations_on_resend() {
        use crate::chunk::{write_chunk_payload, write_section};

        const WATER: u16 = 89;
        let dirt = block_state(DIRT).unwrap();
        let world = World::flat().unwrap();

        world.set_state(0, -49, 0, WATER);
        world.set_state(0, -48, 0, dirt);
        world.set_state(0, -61, 0, 0);

        let shared = world.chunk(0, 0);
        let column = shared.lock().unwrap();

        let mut section0 = Vec::new();
        write_section(&column.sections[0], &mut section0);
        assert_eq!(u16::from_be_bytes([section0[0], section0[1]]), 1024);
        assert_eq!(u16::from_be_bytes([section0[2], section0[3]]), 1);

        let mut section1 = Vec::new();
        write_section(&column.sections[1], &mut section1);
        assert_eq!(u16::from_be_bytes([section1[0], section1[1]]), 1);
        assert_eq!(u16::from_be_bytes([section1[2], section1[3]]), 0);

        let mut emitted = Vec::new();
        write_chunk_payload(0, 0, &column, &mut emitted);

        let mut reference = FlatGenerator::new().unwrap().generate(0, 0);
        reference.sections[0].states[block_index(0, 15, 0)] = WATER;
        reference.sections[1].states[block_index(0, 0, 0)] = dirt;
        reference.sections[0].states[block_index(0, 3, 0)] = 0;
        let mut expected = Vec::new();
        write_chunk_payload(0, 0, &reference, &mut expected);

        assert_eq!(
            emitted, expected,
            "le chunk réémis doit correspondre aux states mutés"
        );
    }

    #[test]
    fn chunk_loaded_only_after_touch() {
        let world = World::flat().unwrap();
        assert!(!world.is_chunk_loaded(0, 0));
        let _ = world.state_at(0, -61, 0);
        assert!(world.is_chunk_loaded(0, 0));
        assert!(!world.is_chunk_loaded(5, 5));
    }

    #[test]
    fn out_of_bounds_reads_air_and_ignores_writes() {
        let world = World::flat().unwrap();
        assert_eq!(world.state_at(0, -65, 0), 0);
        assert_eq!(world.state_at(0, 320, 0), 0);
        world.set_state(0, -65, 0, 1);
        world.set_state(0, 320, 0, 1);
        assert_eq!(world.state_at(0, -65, 0), 0);
        assert_eq!(world.state_at(0, 320, 0), 0);
    }

    struct Meeting {
        expected: usize,
        arrived: Mutex<usize>,
        full: Condvar,
        missed: AtomicUsize,
    }

    impl ChunkGenerator for Meeting {
        fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
            let mut arrived = self.arrived.lock().unwrap();
            *arrived += 1;
            self.full.notify_all();
            let (_arrived, waited) = self
                .full
                .wait_timeout_while(arrived, std::time::Duration::from_secs(20), |count| {
                    *count < self.expected
                })
                .unwrap();
            if waited.timed_out() {
                self.missed.fetch_add(1, Ordering::SeqCst);
            }
            ChunkColumn::empty(0)
        }
    }

    impl ChunkGenerator for Arc<Meeting> {
        fn generate(&self, chunk_x: i32, chunk_z: i32) -> ChunkColumn {
            self.as_ref().generate(chunk_x, chunk_z)
        }
    }

    struct Gate {
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        proceed: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl ChunkGenerator for Gate {
        fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
            self.entered.lock().unwrap().send(()).unwrap();
            self.proceed.lock().unwrap().recv().unwrap();
            ChunkColumn::empty(0)
        }
    }

    struct Peak {
        active: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }

    impl ChunkGenerator for Peak {
        fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            let start = std::time::Instant::now();
            while self.peak.load(Ordering::SeqCst) < 2 && start.elapsed().as_secs() < 30 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            self.active.fetch_sub(1, Ordering::SeqCst);
            ChunkColumn::empty(0)
        }
    }

    #[test]
    fn generation_limit_bounds_concurrent_generations() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let world = Arc::new(
            World::new(Box::new(Peak {
                active: Arc::clone(&active),
                peak: Arc::clone(&peak),
            }))
            .with_generation_limit(2),
        );
        let mut handles = Vec::new();
        for i in 0..8 {
            for _ in 0..3 {
                let world = Arc::clone(&world);
                handles.push(std::thread::spawn(move || {
                    world.chunk(i, 0);
                }));
            }
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(world.loaded_len(), 8);
        assert_eq!(peak.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_requests_of_same_chunk_generate_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let world = Arc::new(World::new(Box::new(Counting {
            calls: Arc::clone(&calls),
        })));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let world = Arc::clone(&world);
            handles.push(std::thread::spawn(move || world.chunk(2, 5)));
        }

        let first = handles.pop().unwrap().join().unwrap();
        for handle in handles {
            let other = handle.join().unwrap();
            assert!(Arc::ptr_eq(&first, &other));
        }

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(world.loaded_len(), 1);
    }

    #[test]
    fn distinct_chunks_generate_in_parallel() {
        let meeting = Arc::new(Meeting {
            expected: 8,
            arrived: Mutex::new(0),
            full: Condvar::new(),
            missed: AtomicUsize::new(0),
        });
        let world = Arc::new(World::new(Box::new(Arc::clone(&meeting))));

        let mut handles = Vec::new();
        for i in 0..8 {
            let world = Arc::clone(&world);
            handles.push(std::thread::spawn(move || {
                world.chunk(i, 0);
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(*meeting.arrived.lock().unwrap(), 8);
        assert_eq!(world.loaded_len(), 8);
        assert_eq!(
            meeting.missed.load(Ordering::SeqCst),
            0,
            "les huit générations doivent être en cours en même temps"
        );
    }

    #[test]
    fn uninitialized_slot_is_not_observable() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();
        let world = Arc::new(World::new(Box::new(Gate {
            entered: Mutex::new(entered_tx),
            proceed: Mutex::new(proceed_rx),
        })));

        let worker = {
            let world = Arc::clone(&world);
            std::thread::spawn(move || {
                world.chunk(0, 0);
            })
        };

        entered_rx.recv().unwrap();
        assert!(!world.is_chunk_loaded(0, 0));
        assert_eq!(world.loaded_len(), 0);
        world.mark_dirty(0, 0);
        assert!(world.take_dirty().is_empty());

        proceed_tx.send(()).unwrap();
        worker.join().unwrap();

        assert!(world.is_chunk_loaded(0, 0));
        assert_eq!(world.loaded_len(), 1);
    }

    use crate::blocks::{block_states_of_name, item_id_of_name};

    fn first_state(name: &str) -> u16 {
        block_states_of_name(name).unwrap().start as u16
    }

    fn item(count: i32, item: i32) -> ItemStack {
        ItemStack::new(item, count)
    }

    fn be_kind(world: &World, x: i32, y: i32, z: i32) -> Option<i32> {
        let column = world.chunk(x.div_euclid(16), z.div_euclid(16));
        let column = column.lock().unwrap();
        column
            .block_entity(x.rem_euclid(16) as u8, y, z.rem_euclid(16) as u8)
            .map(BlockEntity::kind)
    }

    #[test]
    fn u1_container_block_entity_lifecycle() {
        let world = World::flat().unwrap();
        let chest = first_state("minecraft:chest");
        let trapped = first_state("minecraft:trapped_chest");
        let barrel = first_state("minecraft:barrel");

        assert!(world.set_state(0, -60, 0, chest).is_empty());
        assert_eq!(be_kind(&world, 0, -60, 0), Some(1));

        world.set_state(1, -60, 0, trapped);
        assert_eq!(be_kind(&world, 1, -60, 0), Some(2));

        world.set_state(2, -60, 0, barrel);
        assert_eq!(be_kind(&world, 2, -60, 0), Some(26));

        world.set_state(3, -60, 0, 1);
        assert_eq!(be_kind(&world, 3, -60, 0), None);

        assert!(world.set_state(0, -60, 0, 0).is_empty());
        assert_eq!(be_kind(&world, 0, -60, 0), None);

        assert!(world.set_state(0, 320, 0, chest).is_empty());
    }

    #[test]
    fn u2_same_block_keeps_block_entity_and_content() {
        let world = World::flat().unwrap();
        let states = block_states_of_name("minecraft:chest").unwrap();
        let s0 = states.start as u16;
        let s1 = (states.start + 1) as u16;
        world.set_state(0, -60, 0, s0);
        assert!(world.set_block_entity_slot(0, -60, 0, 5, item(10, 1)));
        assert!(world.set_state(0, -60, 0, s1).is_empty());
        let slots = world.block_entity_slots(0, -60, 0).unwrap();
        assert_eq!(slots[5], item(10, 1));
        assert_eq!(be_kind(&world, 0, -60, 0), Some(1));
    }

    #[test]
    fn u3_removal_returns_contents_in_ascending_order() {
        let world = World::flat().unwrap();
        let chest = first_state("minecraft:chest");
        let trapped = first_state("minecraft:trapped_chest");
        world.set_state(0, -60, 0, chest);
        let s64 = item(64, 1);
        let e1 = item(1, item_id_of_name("minecraft:ender_eye").unwrap());
        world.set_block_entity_slot(0, -60, 0, 26, e1.clone());
        world.set_block_entity_slot(0, -60, 0, 0, s64.clone());
        let lost = world.set_state(0, -60, 0, trapped);
        assert_eq!(lost, vec![s64, e1]);
        assert_eq!(be_kind(&world, 0, -60, 0), Some(2));
        let slots = world.block_entity_slots(0, -60, 0).unwrap();
        assert!(slots.iter().all(|stack| *stack == ItemStack::Empty));
    }

    #[test]
    fn u4_content_read_write_and_dirty_tracking() {
        let world = World::flat().unwrap();
        assert!(!world.set_block_entity_slot(0, -60, 0, 0, item(1, 1)));
        assert_eq!(world.dirty_len(), 0);

        world.set_state(0, -60, 0, first_state("minecraft:chest"));
        world.take_dirty();
        assert_eq!(world.dirty_len(), 0);

        assert!(world.set_block_entity_slot(0, -60, 0, 0, item(64, 1)));
        assert_eq!(world.dirty_len(), 1);
        assert_eq!(world.block_entity_slots(0, -60, 0).unwrap()[0], item(64, 1));

        assert!(!world.set_block_entity_slot(0, -60, 0, 27, item(1, 1)));
        assert!(world.set_block_entity_slot(0, -60, 0, 0, ItemStack::new(1, 0)));
        assert_eq!(
            world.block_entity_slots(0, -60, 0).unwrap()[0],
            ItemStack::Empty
        );

        world.set_block_entity_slot(0, -60, 0, 1, item(5, 1));
        let dirty = world.take_dirty();
        assert_eq!(dirty.len(), 1);
        let (_, _, column) = &dirty[0];
        assert_eq!(column.block_entity(0, -60, 0).unwrap().slot(1), item(5, 1));
    }

    struct ContainerGen {
        chest: u16,
        barrel: u16,
    }

    impl ChunkGenerator for ContainerGen {
        fn generate(&self, _chunk_x: i32, _chunk_z: i32) -> ChunkColumn {
            let mut column = ChunkColumn::empty(0);
            column.sections[0].states[block_index(0, 0, 0)] = self.chest;
            column.sections[2].states[block_index(1, 3, 2)] = self.barrel;
            column
        }
    }

    struct ChestLoader {
        chest: u16,
    }

    impl ChunkLoader for ChestLoader {
        fn load(&self, _chunk_x: i32, _chunk_z: i32) -> Option<ChunkColumn> {
            let mut column = ChunkColumn::empty(0);
            column.sections[0].states[block_index(0, 0, 0)] = self.chest;
            Some(column)
        }
    }

    #[test]
    fn u5_reconcile_creates_block_entities_without_dirtying() {
        let chest = first_state("minecraft:chest");
        let barrel = first_state("minecraft:barrel");
        let world = World::new(Box::new(ContainerGen { chest, barrel }));
        {
            let shared = world.chunk(0, 0);
            let column = shared.lock().unwrap();
            assert_eq!(column.block_entities().count(), 2);
            assert_eq!(
                column.block_entity(0, MIN_Y, 0).map(BlockEntity::kind),
                Some(1)
            );
            assert_eq!(
                column
                    .block_entity(1, 2 * 16 + 3 + MIN_Y, 2)
                    .map(BlockEntity::kind),
                Some(26)
            );
        }
        assert_eq!(world.dirty_len(), 0);

        let world = World::with_loader(
            Box::new(FlatGenerator::new().unwrap()),
            Box::new(ChestLoader { chest }),
        );
        let shared = world.chunk(0, 0);
        let column = shared.lock().unwrap();
        assert_eq!(
            column.block_entity(0, MIN_Y, 0).map(BlockEntity::kind),
            Some(1)
        );
        assert_eq!(world.dirty_len(), 0);
    }

    struct StaleLoader {
        chest: u16,
    }

    impl ChunkLoader for StaleLoader {
        fn load(&self, _chunk_x: i32, _chunk_z: i32) -> Option<ChunkColumn> {
            let mut column = ChunkColumn::empty(0);
            column.sections[0].states[block_index(3, 4, 5)] = self.chest;
            column.sections[0].states[block_index(6, 4, 5)] = self.chest;
            let mut kept = BlockEntity::empty(1);
            kept.set_slot(7, item(12, 1));
            column.insert_block_entity(3, -60, 5, kept);
            column.insert_block_entity(6, -60, 5, BlockEntity::empty(26));
            column.insert_block_entity(9, -60, 5, BlockEntity::empty(1));
            Some(column)
        }
    }

    #[test]
    fn reconcile_keeps_content_and_repairs_mismatches() {
        let world = World::with_loader(
            Box::new(FlatGenerator::new().unwrap()),
            Box::new(StaleLoader {
                chest: first_state("minecraft:chest"),
            }),
        );
        assert_eq!(
            world.block_entity_slots(-13, -60, 5).unwrap()[7],
            item(12, 1)
        );
        assert_eq!(be_kind(&world, -10, -60, 5), Some(1));
        assert_eq!(be_kind(&world, -7, -60, 5), None);
        assert_eq!(world.dirty_len(), 0);
    }

    #[test]
    fn with_container_edits_atomically_and_marks_only_real_changes() {
        let world = World::flat().unwrap();
        assert_eq!(world.with_container(0, -60, 0, |_| ()), None);
        assert_eq!(world.with_container(0, 400, 0, |_| ()), None);
        world.set_state(-1, -60, -1, first_state("minecraft:barrel"));
        world.take_dirty();
        assert_eq!(
            world.with_container(-1, -60, -1, |slots| slots[3].clone()),
            Some(ItemStack::Empty)
        );
        assert_eq!(world.dirty_len(), 0);
        world.with_container(-1, -60, -1, |slots| slots[3] = item(7, 1));
        assert_eq!(
            world.block_entity_slots(-1, -60, -1).unwrap()[3],
            item(7, 1)
        );
        assert_eq!(world.dirty_len(), 1);
    }

    fn put(world: &World, x: i32, items: &[(usize, &str, i32)]) {
        for &(slot, name, count) in items {
            let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            assert!(world.set_block_entity_slot(x, -60, 0, slot, item(count, id)));
        }
    }

    fn cook_time(world: &World, x: i32) -> i32 {
        let column = world.chunk(x.div_euclid(16), 0);
        let column = column.lock().unwrap();
        let entity = column.block_entity(x.rem_euclid(16) as u8, -60, 0).unwrap();
        entity.furnace().unwrap().cooking.cook_time
    }

    #[test]
    fn furnaces_only_burn_in_active_chunks() {
        let world = World::flat().unwrap();
        let unlit = with_property(6883, "lit", "false").unwrap() as u16;
        for x in [-1, 160] {
            world.set_state(x, -60, 0, unlit);
            put(&world, x, &[(0, "raw_iron", 1), (1, "coal", 1)]);
        }
        assert!(!world.set_block_entity_slot(-1, -60, 0, 3, item(1, 1)));
        world.take_dirty();
        let near = |x: i32, _: i32| x == -1;
        assert_eq!(
            world.tick_furnaces(near),
            [BlockPos {
                x: -1,
                y: -60,
                z: 0
            }]
        );
        assert_eq!(world.state_at(-1, -60, 0), 6883);
        assert_eq!(world.state_at(160, -60, 0), unlit);
        assert!(world.tick_furnaces(near).is_empty());
        assert_eq!((cook_time(&world, -1), cook_time(&world, 160)), (2, 0));
        let dirty: Vec<_> = world
            .take_dirty()
            .iter()
            .map(|(x, z, _)| (*x, *z))
            .collect();
        assert_eq!(dirty, [(-1, 0)]);
    }

    #[test]
    fn a_broken_furnace_leaves_its_content_and_its_cooking() {
        let world = World::flat().unwrap();
        world.set_state(0, -60, 0, 6884);
        put(&world, 0, &[(0, "raw_iron", 3), (1, "coal", 1)]);
        for _ in 0..400 {
            world.tick_furnaces(|_, _| true);
        }
        assert!(world.set_state(0, -60, 0, 6886).is_empty());
        assert!(world.take_spilled_cooking().is_empty());
        let ingot = item_id_of_name("minecraft:iron_ingot").unwrap();
        let ore = item_id_of_name("minecraft:raw_iron").unwrap();
        assert_eq!(
            world.set_state(0, -60, 0, 0),
            [item(1, ore), item(2, ingot)]
        );
        let used = RecipesUsed::from([("minecraft:iron_ingot_from_smelting_raw_iron", 2)]);
        let place = BlockPos { x: 0, y: -60, z: 0 };
        assert_eq!(world.take_spilled_cooking(), [(place, used)]);
        assert!(world.take_spilled_cooking().is_empty());
        assert!(world.tick_furnaces(|_, _| true).is_empty());
    }

    #[test]
    fn a_reloaded_furnace_goes_on_where_it_stopped() {
        struct Saved(Vec<u8>);
        impl ChunkLoader for Saved {
            fn load(&self, x: i32, z: i32) -> Option<ChunkColumn> {
                ((x, z) == (0, 0)).then(|| crate::chunkfile::decode_chunk(&self.0).unwrap())
            }
        }
        let world = World::flat().unwrap();
        world.set_state(0, -60, 0, 6884);
        put(&world, 0, &[(0, "raw_iron", 1), (1, "coal", 1)]);
        for _ in 0..150 {
            world.tick_furnaces(|_, _| true);
        }
        let saved = crate::chunkfile::encode_chunk(&world.chunk(0, 0).lock().unwrap());
        let world = World::with_loader(
            Box::new(FlatGenerator::new().unwrap()),
            Box::new(Saved(saved)),
        );
        world.chunk(0, 0);
        for _ in 0..49 {
            world.tick_furnaces(|_, _| true);
        }
        assert_eq!(cook_time(&world, 0), 199);
        world.tick_furnaces(|_, _| true);
        let ingot = item_id_of_name("minecraft:iron_ingot").unwrap();
        assert_eq!(
            world.block_entity_slots(0, -60, 0).unwrap()[..3],
            [ItemStack::Empty, ItemStack::Empty, item(1, ingot)]
        );
        assert_eq!(cook_time(&world, 0), 0);
    }
}
