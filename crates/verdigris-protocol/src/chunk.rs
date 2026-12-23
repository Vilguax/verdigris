use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use crate::blockentity::BlockEntity;
use crate::blocks::{is_air, is_fluid, state_to_block};
use crate::light::{compute_chunk_light, write_light};
use crate::network::network_data;
use crate::play::ItemStack;
use crate::primitives::{write_i16, write_i32, write_i64, write_u16};
use crate::ticks::SavedTicks;
use crate::varint::write_var_int;

pub const SECTION_COUNT: usize = 24;
pub const BLOCKS_PER_SECTION: usize = 4096;
pub const BIOMES_PER_SECTION: usize = 64;
pub const COLUMNS_PER_CHUNK: usize = 256;

pub const MIN_Y: i32 = -64;
pub const WORLD_HEIGHT: usize = SECTION_COUNT * 16;
pub const HEIGHTMAP_BITS: u8 = 9;

const NO_TAG: u8 = 0;
const EMPTY_TAG: [u8; 2] = [0x0A, 0];

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const BLOCK_TAG_REGISTRY: &str = "minecraft:block";
const MOTION_TAG: &str = "minecraft:blocks_motion_in_heightmap";
const MOTION_NO_LEAVES_TAG: &str = "minecraft:blocks_motion_in_heightmap_no_leaves";

const STATE_VALUES: usize = 1 << 16;
const SURFACE: u8 = 1;
const FLUID: u8 = 1 << 1;
const MOTION: u8 = 1 << 2;
const MOTION_NO_LEAVES: u8 = 1 << 3;

const HEIGHTMAP_WORLD_SURFACE: i32 = 1;
const HEIGHTMAP_MOTION_BLOCKING: i32 = 4;
const HEIGHTMAP_MOTION_BLOCKING_NO_LEAVES: i32 = 5;

pub fn bits_for(palette_len: usize) -> u8 {
    if palette_len <= 1 {
        return 0;
    }
    let mut bits = 0u8;
    let mut capacity = 1usize;
    while capacity < palette_len {
        capacity <<= 1;
        bits += 1;
    }
    bits
}

pub fn pack_longs(entries: &[u32], bits: u8) -> Vec<i64> {
    if bits == 0 {
        return Vec::new();
    }
    let values_per_long = 64 / bits as usize;
    let long_count = entries.len().div_ceil(values_per_long);
    let mask: u64 = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let mut longs = vec![0i64; long_count];
    for (index, &entry) in entries.iter().enumerate() {
        let long_index = index / values_per_long;
        let offset = (index % values_per_long) * bits as usize;
        longs[long_index] |= (((entry as u64) & mask) << offset) as i64;
    }
    longs
}

pub fn unpack_longs(data: &[i64], bits: u8, count: usize) -> Vec<u32> {
    if bits == 0 {
        return vec![0; count];
    }
    let values_per_long = 64 / bits as usize;
    let mask: u64 = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let mut out = Vec::with_capacity(count);
    for &long in data {
        let block = long as u64;
        for slot in 0..values_per_long {
            if out.len() == count {
                return out;
            }
            let offset = slot * bits as usize;
            out.push(((block >> offset) & mask) as u32);
        }
    }
    out.resize(count, 0);
    out
}

pub struct PaletteThresholds {
    pub min_indirect_bits: u8,
    pub max_indirect_bits: u8,
    pub global_bits: u8,
}

pub fn block_thresholds() -> PaletteThresholds {
    PaletteThresholds {
        min_indirect_bits: 4,
        max_indirect_bits: 8,
        global_bits: 16,
    }
}

pub fn biome_global_bits() -> u8 {
    let count = network_data()
        .registry(BIOME_REGISTRY)
        .map(|registry| registry.entries.len())
        .unwrap_or(0);
    bits_for(count)
}

pub fn biome_thresholds() -> PaletteThresholds {
    PaletteThresholds {
        min_indirect_bits: 1,
        max_indirect_bits: 3,
        global_bits: biome_global_bits(),
    }
}

pub fn write_paletted_container(
    entries: &[u32],
    thresholds: &PaletteThresholds,
    out: &mut Vec<u8>,
) {
    let mut palette: Vec<u32> = Vec::new();
    for &entry in entries {
        if !palette.contains(&entry) {
            palette.push(entry);
        }
    }

    if palette.len() <= 1 {
        out.push(0);
        write_var_int(palette.first().copied().unwrap_or(0) as i32, out);
        return;
    }

    let needed = bits_for(palette.len());
    if needed <= thresholds.max_indirect_bits {
        let storage = needed.max(thresholds.min_indirect_bits);
        out.push(storage);
        write_var_int(palette.len() as i32, out);
        for &id in &palette {
            write_var_int(id as i32, out);
        }
        let indices: Vec<u32> = entries
            .iter()
            .map(|entry| palette.iter().position(|value| value == entry).unwrap() as u32)
            .collect();
        for long in pack_longs(&indices, storage) {
            write_i64(long, out);
        }
    } else {
        out.push(thresholds.global_bits);
        for long in pack_longs(entries, thresholds.global_bits) {
            write_i64(long, out);
        }
    }
}

pub fn block_index(x: usize, y: usize, z: usize) -> usize {
    y * 256 + z * 16 + x
}

pub fn biome_index(x: usize, y: usize, z: usize) -> usize {
    y * 16 + z * 4 + x
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub states: [u16; BLOCKS_PER_SECTION],
    pub biomes: [u16; BIOMES_PER_SECTION],
}

impl Section {
    pub fn air(biome: u16) -> Self {
        Section {
            states: [0; BLOCKS_PER_SECTION],
            biomes: [biome; BIOMES_PER_SECTION],
        }
    }

    pub fn from_cells(
        states: &[u16; BLOCKS_PER_SECTION],
        biomes: &[u16; BIOMES_PER_SECTION],
    ) -> Self {
        Section {
            states: *states,
            biomes: *biomes,
        }
    }

    pub fn state_at(&self, x: usize, y: usize, z: usize) -> u16 {
        self.states[block_index(x, y, z)]
    }

    pub fn biome_at(&self, x: usize, y: usize, z: usize) -> u16 {
        self.biomes[biome_index(x, y, z)]
    }

    pub fn non_empty_block_count(&self) -> u16 {
        self.count_with(SURFACE)
    }

    pub fn fluid_count(&self) -> u16 {
        self.count_with(FLUID)
    }

    fn count_with(&self, wanted: u8) -> u16 {
        let traits = state_traits();
        self.states
            .iter()
            .filter(|&&state| traits[state as usize] & wanted != 0)
            .count() as u16
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkColumn {
    pub sections: Vec<Section>,
    pub(crate) block_entities: BTreeMap<(u8, u8, i32), BlockEntity>,
    pub ticks: SavedTicks,
    pub creatures: Vec<Vec<u8>>,
    pub inhabited: i64,
}

impl ChunkColumn {
    pub fn empty(biome: u16) -> Self {
        ChunkColumn {
            sections: (0..SECTION_COUNT).map(|_| Section::air(biome)).collect(),
            block_entities: BTreeMap::new(),
            ticks: SavedTicks::default(),
            creatures: Vec::new(),
            inhabited: 0,
        }
    }

    pub fn from_sections(sections: Vec<Section>) -> Self {
        ChunkColumn {
            sections,
            block_entities: BTreeMap::new(),
            ticks: SavedTicks::default(),
            creatures: Vec::new(),
            inhabited: 0,
        }
    }

    pub fn state_at(&self, x: usize, y: usize, z: usize) -> u16 {
        let section = &self.sections[y / 16];
        section.states[block_index(x, y % 16, z)]
    }

    pub fn is_all_air(&self) -> bool {
        self.sections
            .iter()
            .all(|section| section.states.iter().all(|&state| state == 0))
    }

    pub fn block_entities(&self) -> impl Iterator<Item = (u8, u8, i32, &BlockEntity)> + '_ {
        self.block_entities
            .iter()
            .map(|(&(x, z, y), entity)| (x, z, y, entity))
    }

    pub fn block_entity(&self, x: u8, y: i32, z: u8) -> Option<&BlockEntity> {
        self.block_entities.get(&(x, z, y))
    }

    pub fn insert_block_entity(&mut self, x: u8, y: i32, z: u8, entity: BlockEntity) {
        self.block_entities.insert((x, z, y), entity);
    }

    pub fn remove_block_entity(&mut self, x: u8, y: i32, z: u8) -> Option<BlockEntity> {
        self.block_entities.remove(&(x, z, y))
    }

    pub fn set_block_entity_slot(
        &mut self,
        x: u8,
        y: i32,
        z: u8,
        slot: usize,
        stack: ItemStack,
    ) -> bool {
        match self.block_entities.get_mut(&(x, z, y)) {
            Some(entity) => entity.set_slot(slot, stack),
            None => false,
        }
    }
}

pub fn write_section(section: &Section, out: &mut Vec<u8>) {
    write_u16(section.non_empty_block_count(), out);
    write_u16(section.fluid_count(), out);

    let block_entries: Vec<u32> = section.states.iter().map(|&state| state as u32).collect();
    write_paletted_container(&block_entries, &block_thresholds(), out);

    let biome_entries: Vec<u32> = section.biomes.iter().map(|&biome| biome as u32).collect();
    write_paletted_container(&biome_entries, &biome_thresholds(), out);
}

pub fn write_chunk_data(column: &ChunkColumn, out: &mut Vec<u8>) {
    for section in &column.sections {
        write_section(section, out);
    }
}

static STATE_TRAITS: OnceLock<Box<[u8; STATE_VALUES]>> = OnceLock::new();

fn state_traits() -> &'static [u8; STATE_VALUES] {
    STATE_TRAITS.get_or_init(|| {
        let tags = network_data()
            .tags
            .iter()
            .find(|registry| registry.registry == BLOCK_TAG_REGISTRY);
        let fetch = |name: &str| -> HashSet<i32> {
            tags.and_then(|registry| registry.tags.iter().find(|tag| tag.name == name))
                .map(|tag| tag.ids.iter().copied().collect())
                .unwrap_or_default()
        };
        let motion = fetch(MOTION_TAG);
        let motion_no_leaves = fetch(MOTION_NO_LEAVES_TAG);

        let mut traits = Box::new([0u8; STATE_VALUES]);
        for (state, entry) in traits.iter_mut().enumerate() {
            let state = state as i32;
            let block = state_to_block(state).id;
            let fluid = is_fluid(state);
            for (present, flag) in [
                (!is_air(state), SURFACE),
                (fluid, FLUID),
                (fluid || motion.contains(&block), MOTION),
                (fluid || motion_no_leaves.contains(&block), MOTION_NO_LEAVES),
            ] {
                if present {
                    *entry |= flag;
                }
            }
        }
        traits
    })
}

#[derive(Clone, Copy)]
enum HeightmapKind {
    WorldSurface,
    MotionBlocking,
    MotionBlockingNoLeaves,
}

impl HeightmapKind {
    fn wanted(self) -> u8 {
        match self {
            HeightmapKind::WorldSurface => SURFACE,
            HeightmapKind::MotionBlocking => MOTION,
            HeightmapKind::MotionBlockingNoLeaves => MOTION_NO_LEAVES,
        }
    }
}

fn heights_with(column: &ChunkColumn, wanted: u8) -> [u16; COLUMNS_PER_CHUNK] {
    let mut heights = [0u16; COLUMNS_PER_CHUNK];
    for z in 0..16 {
        for x in 0..16 {
            heights[x + z * 16] = height_with(column, wanted, x, z);
        }
    }
    heights
}

fn height_with(column: &ChunkColumn, wanted: u8, x: usize, z: usize) -> u16 {
    let traits = state_traits();
    (0..WORLD_HEIGHT)
        .rev()
        .find(|&y| traits[column.state_at(x, y, z) as usize] & wanted != 0)
        .map_or(0, |y| (y + 1) as u16)
}

pub fn surface_height(column: &ChunkColumn, x: usize, z: usize) -> u16 {
    height_with(column, SURFACE, x, z)
}

pub fn ground_height(column: &ChunkColumn, x: usize, z: usize) -> u16 {
    height_with(column, MOTION_NO_LEAVES, x, z)
}

pub fn blocks_rain(state: u16) -> bool {
    state_traits()
        .get(usize::from(state))
        .is_some_and(|traits| traits & MOTION != 0)
}

pub fn world_surface_heights(column: &ChunkColumn) -> [u16; COLUMNS_PER_CHUNK] {
    heights_with(column, SURFACE)
}

fn heightmap_values(column: &ChunkColumn, kind: HeightmapKind) -> Vec<u32> {
    heights_with(column, kind.wanted())
        .iter()
        .map(|&height| height as u32)
        .collect()
}

fn write_one_heightmap(type_id: i32, values: &[u32], out: &mut Vec<u8>) {
    write_var_int(type_id, out);
    let longs = pack_longs(values, HEIGHTMAP_BITS);
    write_var_int(longs.len() as i32, out);
    for long in longs {
        write_i64(long, out);
    }
}

pub fn write_heightmaps(column: &ChunkColumn, out: &mut Vec<u8>) {
    if column.is_all_air() {
        write_var_int(0, out);
        return;
    }

    let world_surface = heightmap_values(column, HeightmapKind::WorldSurface);
    let motion_blocking = heightmap_values(column, HeightmapKind::MotionBlocking);
    let motion_blocking_no_leaves = heightmap_values(column, HeightmapKind::MotionBlockingNoLeaves);

    write_var_int(3, out);
    write_one_heightmap(HEIGHTMAP_WORLD_SURFACE, &world_surface, out);
    write_one_heightmap(HEIGHTMAP_MOTION_BLOCKING, &motion_blocking, out);
    write_one_heightmap(
        HEIGHTMAP_MOTION_BLOCKING_NO_LEAVES,
        &motion_blocking_no_leaves,
        out,
    );
}

fn write_update_tag(entity: &BlockEntity, out: &mut Vec<u8>) {
    match entity.network_tag() {
        Some(encoded) if encoded != EMPTY_TAG => out.extend(encoded),
        _ => out.push(NO_TAG),
    }
}

pub fn write_chunk_payload(x: i32, z: i32, column: &ChunkColumn, out: &mut Vec<u8>) {
    write_i32(x, out);
    write_i32(z, out);

    write_heightmaps(column, out);

    let mut data = Vec::new();
    write_chunk_data(column, &mut data);
    write_var_int(data.len() as i32, out);
    out.extend_from_slice(&data);

    let entries: Vec<(u8, u8, i32, &BlockEntity)> = column.block_entities().collect();
    write_var_int(entries.len() as i32, out);
    for (x, z, y, entity) in entries {
        out.push((x & 15) << 4 | (z & 15));
        write_i16(y as i16, out);
        write_var_int(entity.kind(), out);
        write_update_tag(entity, out);
    }

    let light = compute_chunk_light(column);
    write_light(&light, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{EXPECTED_STATE_COUNT, default_state_of_name};
    use crate::nbtfile::decode_network_nbt;
    use crate::static_registries::static_registry_id;
    use crate::varint::read_var_int;

    const WATER_STATE: u16 = 89;
    const WATERLOGGED_OAK_STAIR_STATE: u16 = 5463;

    #[test]
    fn bits_for_ceil_log2() {
        assert_eq!(bits_for(1), 0);
        assert_eq!(bits_for(2), 1);
        assert_eq!(bits_for(3), 2);
        assert_eq!(bits_for(4), 2);
        assert_eq!(bits_for(16), 4);
        assert_eq!(bits_for(17), 5);
        assert_eq!(bits_for(256), 8);
        assert_eq!(bits_for(257), 9);
        assert_eq!(bits_for(67), 7);
    }

    #[test]
    fn state_traits_agree_with_the_block_table() {
        let traits = state_traits();
        for state in 0..EXPECTED_STATE_COUNT {
            let found = traits[state as usize];
            assert_eq!(found & SURFACE != 0, !is_air(state), "etat {state}");
            assert_eq!(found & FLUID != 0, is_fluid(state), "etat {state}");
        }
        let of = |name: &str| traits[default_state_of_name(name).unwrap() as usize];
        assert_eq!(of("minecraft:stone"), SURFACE | MOTION | MOTION_NO_LEAVES);
        assert_eq!(of("minecraft:oak_leaves"), SURFACE | MOTION);
        assert_eq!(of("minecraft:short_grass"), SURFACE);
        assert_eq!(
            of("minecraft:water"),
            SURFACE | FLUID | MOTION | MOTION_NO_LEAVES
        );
    }

    #[test]
    fn pack_long_counts_for_block_widths() {
        let entries = vec![0u32; 4096];
        assert_eq!(pack_longs(&entries, 4).len(), 256);
        assert_eq!(pack_longs(&entries, 5).len(), 342);
        assert_eq!(pack_longs(&entries, 6).len(), 410);
        assert_eq!(pack_longs(&entries, 7).len(), 456);
        assert_eq!(pack_longs(&entries, 8).len(), 512);
        assert_eq!(pack_longs(&entries, 16).len(), 1024);
    }

    #[test]
    fn pack_long_counts_for_biome_widths() {
        let entries = vec![0u32; 64];
        assert_eq!(pack_longs(&entries, 1).len(), 1);
        assert_eq!(pack_longs(&entries, 2).len(), 2);
        assert_eq!(pack_longs(&entries, 3).len(), 4);
        assert_eq!(pack_longs(&entries, 7).len(), 8);
    }

    #[test]
    fn packing_never_straddles_two_longs() {
        for bits in [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 16] {
            let values_per_long = 64 / bits as usize;
            let entries: Vec<u32> = (0..256).map(|i| (i % (1 << bits)) as u32).collect();
            let longs = pack_longs(&entries, bits);
            for (index, &entry) in entries.iter().enumerate() {
                let long_index = index / values_per_long;
                let offset = (index % values_per_long) * bits as usize;
                assert!(offset + bits as usize <= 64);
                let mask: u64 = (1u64 << bits) - 1;
                let stored = ((longs[long_index] as u64) >> offset) & mask;
                assert_eq!(stored as u32, entry);
            }
        }
    }

    fn storage_bits(entries: &[u32], thresholds: &PaletteThresholds) -> u8 {
        let mut buffer = Vec::new();
        write_paletted_container(entries, thresholds, &mut buffer);
        buffer[0]
    }

    fn distinct_block_entries(count: usize) -> Vec<u32> {
        let mut entries = vec![0u32; 4096];
        for (index, slot) in entries.iter_mut().take(count).enumerate() {
            *slot = index as u32;
        }
        entries
    }

    #[test]
    fn block_palette_storage_thresholds() {
        let thresholds = block_thresholds();
        assert_eq!(storage_bits(&distinct_block_entries(1), &thresholds), 0);
        assert_eq!(storage_bits(&distinct_block_entries(2), &thresholds), 4);
        assert_eq!(storage_bits(&distinct_block_entries(16), &thresholds), 4);
        assert_eq!(storage_bits(&distinct_block_entries(17), &thresholds), 5);
        assert_eq!(storage_bits(&distinct_block_entries(256), &thresholds), 8);
        assert_eq!(storage_bits(&distinct_block_entries(257), &thresholds), 16);
    }

    #[test]
    fn biome_palette_storage_thresholds() {
        let thresholds = biome_thresholds();
        let make = |count: usize| {
            let mut entries = vec![0u32; 64];
            for (index, slot) in entries.iter_mut().take(count).enumerate() {
                *slot = index as u32;
            }
            entries
        };
        assert_eq!(storage_bits(&make(1), &thresholds), 0);
        assert_eq!(storage_bits(&make(2), &thresholds), 1);
        assert_eq!(storage_bits(&make(5), &thresholds), 3);
    }

    #[test]
    fn biome_global_bits_from_registry() {
        assert_eq!(biome_global_bits(), 7);
    }

    #[test]
    fn real_biome_ids_round_trip_through_network_and_disk() {
        let mut biomes = [41u16; BIOMES_PER_SECTION];
        biomes[1] = 11;
        biomes[2] = 0;
        biomes[3] = 7;
        let entries: Vec<u32> = biomes.iter().map(|&b| b as u32).collect();

        let mut buffer = Vec::new();
        write_paletted_container(&entries, &biome_thresholds(), &mut buffer);
        assert_eq!(
            buffer[0], 2,
            "4 biomes distincts -> palette indirecte 2 bits"
        );
        let (len, consumed) = read_var_int(&buffer[1..]).unwrap().unwrap();
        assert_eq!(len, 4);
        let mut cursor = 1 + consumed;
        let mut palette = Vec::new();
        for _ in 0..4 {
            let (id, c) = read_var_int(&buffer[cursor..]).unwrap().unwrap();
            palette.push(id as u16);
            cursor += c;
        }
        assert_eq!(
            palette,
            vec![41, 11, 0, 7],
            "palette dans l'ordre de première apparition"
        );

        let states = [0u16; BLOCKS_PER_SECTION];
        let section = Section::from_cells(&states, &biomes);
        assert_eq!(section.biome_at(1, 0, 0), 11);
        assert_eq!(section.biome_at(2, 0, 0), 0);
        assert_eq!(section.biome_at(3, 0, 0), 7);
        let indices: Vec<u32> = entries
            .iter()
            .map(|e| palette.iter().position(|p| *p as u32 == *e).unwrap() as u32)
            .collect();
        let packed = pack_longs(&indices, 2);
        assert_eq!(unpack_longs(&packed, 2, 64), indices);
    }

    #[test]
    fn unique_container_has_no_data_longs() {
        let mut buffer = Vec::new();
        write_paletted_container(&vec![7u32; 4096], &block_thresholds(), &mut buffer);
        assert_eq!(buffer[0], 0);
        let (id, consumed) = read_var_int(&buffer[1..]).unwrap().unwrap();
        assert_eq!(id, 7);
        assert_eq!(1 + consumed, buffer.len());
    }

    #[test]
    fn global_container_has_no_length_prefix() {
        let entries = distinct_block_entries(257);
        let mut buffer = Vec::new();
        write_paletted_container(&entries, &block_thresholds(), &mut buffer);
        assert_eq!(buffer[0], 16);
        assert_eq!(buffer.len(), 1 + 1024 * 8);
    }

    #[test]
    fn empty_section_is_eight_bytes() {
        let mut buffer = Vec::new();
        write_section(&Section::air(41), &mut buffer);
        assert_eq!(buffer, vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x29]);
    }

    #[test]
    fn fluid_count_includes_water_and_waterlogged() {
        let mut section = Section::air(41);
        section.states[0] = WATER_STATE;
        section.states[1] = WATERLOGGED_OAK_STAIR_STATE;
        assert_eq!(section.fluid_count(), 2);
        assert_eq!(section.non_empty_block_count(), 2);
    }

    #[test]
    fn heightmap_top_block_value() {
        let mut column = ChunkColumn::empty(41);
        let y = (63 - MIN_Y) as usize;
        column.sections[y / 16].states[block_index(0, y % 16, 0)] = 1;

        let values = heightmap_values(&column, HeightmapKind::WorldSurface);
        assert_eq!(values[0], 128);

        let longs = pack_longs(&values, HEIGHTMAP_BITS);
        assert_eq!(longs.len(), 37);
    }

    #[test]
    fn heightmaps_of_empty_column_are_absent() {
        let mut buffer = Vec::new();
        write_heightmaps(&ChunkColumn::empty(41), &mut buffer);
        assert_eq!(buffer, vec![0x00]);
    }

    #[test]
    fn non_empty_heightmaps_have_three_entries() {
        let mut column = ChunkColumn::empty(41);
        let y = (63 - MIN_Y) as usize;
        column.sections[y / 16].states[block_index(0, y % 16, 0)] = 1;

        let mut buffer = Vec::new();
        write_heightmaps(&column, &mut buffer);
        let (count, consumed) = read_var_int(&buffer).unwrap().unwrap();
        assert_eq!(count, 3);

        let mut cursor = &buffer[consumed..];
        for expected_type in [1, 4, 5] {
            let (type_id, used) = read_var_int(cursor).unwrap().unwrap();
            assert_eq!(type_id, expected_type);
            cursor = &cursor[used..];
            let (long_count, used) = read_var_int(cursor).unwrap().unwrap();
            assert_eq!(long_count, 37);
            cursor = &cursor[used..];
            cursor = &cursor[long_count as usize * 8..];
        }
        assert!(cursor.is_empty());
    }

    fn take_bitset(cursor: &mut &[u8]) -> u64 {
        let (len, c) = read_var_int(cursor).unwrap().unwrap();
        *cursor = &cursor[c..];
        let len = len as usize;
        assert!(len <= 8);
        let mut bytes = [0u8; 8];
        bytes[..len].copy_from_slice(&cursor[..len]);
        *cursor = &cursor[len..];
        u64::from_le_bytes(bytes)
    }

    #[test]
    fn empty_column_payload_carries_full_sky_light() {
        let mut buffer = Vec::new();
        write_chunk_payload(0, 0, &ChunkColumn::empty(41), &mut buffer);

        let mut cursor = &buffer[8..];
        let (heightmaps, c) = read_var_int(cursor).unwrap().unwrap();
        assert_eq!(heightmaps, 0);
        cursor = &cursor[c..];

        let (data_len, c) = read_var_int(cursor).unwrap().unwrap();
        assert_eq!(data_len, 192);
        cursor = &cursor[c..];
        cursor = &cursor[data_len as usize..];

        let (block_entities, c) = read_var_int(cursor).unwrap().unwrap();
        assert_eq!(block_entities, 0);
        cursor = &cursor[c..];

        assert_eq!(take_bitset(&mut cursor), 0x3FF_FFFE);
        assert_eq!(take_bitset(&mut cursor), 0);
        assert_eq!(take_bitset(&mut cursor), 0x1);
        assert_eq!(take_bitset(&mut cursor), 0x3FF_FFFF);

        let (sky_count, c) = read_var_int(cursor).unwrap().unwrap();
        assert_eq!(sky_count, 25);
        cursor = &cursor[c..];
        for _ in 0..sky_count {
            let (len, c) = read_var_int(cursor).unwrap().unwrap();
            assert_eq!(len, 2048);
            cursor = &cursor[c..];
            cursor = &cursor[len as usize..];
        }

        let (block_count, c) = read_var_int(cursor).unwrap().unwrap();
        assert_eq!(block_count, 0);
        cursor = &cursor[c..];

        assert!(cursor.is_empty());
    }

    #[test]
    fn index_formulas() {
        assert_eq!(block_index(0, 0, 0), 0);
        assert_eq!(block_index(1, 0, 0), 1);
        assert_eq!(block_index(0, 0, 1), 16);
        assert_eq!(block_index(0, 1, 0), 256);
        assert_eq!(biome_index(0, 0, 0), 0);
        assert_eq!(biome_index(1, 0, 0), 1);
        assert_eq!(biome_index(0, 0, 1), 4);
        assert_eq!(biome_index(0, 1, 0), 16);
    }

    fn block_entity_list(buffer: &[u8]) -> Vec<(u8, i16, i32)> {
        let mut cursor = &buffer[8..];
        let (heightmaps, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        for _ in 0..heightmaps {
            let (_type, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            let (longs, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            cursor = &cursor[longs as usize * 8..];
        }
        let (data_len, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        cursor = &cursor[data_len as usize..];
        let (count, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let mut out = Vec::new();
        for _ in 0..count {
            let xz = cursor[0];
            let y = i16::from_be_bytes([cursor[1], cursor[2]]);
            cursor = &cursor[3..];
            let (ty, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            assert_eq!(cursor[0], 0x00, "octet de contenu NBT attendu nul");
            cursor = &cursor[1..];
            out.push((xz, y, ty));
        }
        out
    }

    #[test]
    fn furnaces_are_listed_with_an_empty_tag() {
        for ty in [0, 27, 28] {
            let mut column = ChunkColumn::empty(41);
            column.insert_block_entity(2, -60, 13, BlockEntity::empty(ty));
            let mut buffer = Vec::new();
            write_chunk_payload(0, -1, &column, &mut buffer);
            assert_eq!(block_entity_list(&buffer), vec![(0x2D, -60, ty)]);
        }
    }

    #[test]
    fn a_spawner_carries_its_creature_like_vanilla() {
        const MEASURED: &str = "0a0200114d61784e6561726279456e746974696573000602001352657175697265\
            64506c6179657252616e6765001002000a537061776e436f756e7400040a0009537061776e4461746\
            10a0006656e74697479080002696400106d696e6563726166743a737069646572000002000d4d6178\
            537061776e44656c6179032002000a537061776e52616e6765000402000544656c6179001402000d4\
            d696e537061776e44656c617900c800";
        let bytes: Vec<u8> = (0..MEASURED.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&MEASURED[at..at + 2], 16).unwrap())
            .collect();
        let sorted = |bytes: &[u8]| {
            let tag = decode_network_nbt(&mut &bytes[..]).unwrap();
            let fields = tag.as_compound().unwrap().iter();
            fields
                .map(|(name, tag)| (name.to_text().unwrap(), format!("{tag:?}")))
                .collect::<BTreeMap<_, _>>()
        };
        let mut spawner = BlockEntity::empty(9);
        let mut written = Vec::new();
        write_update_tag(&spawner, &mut written);
        let empty = sorted(&written);
        assert_ne!(empty, sorted(&bytes));
        assert_eq!(empty.len(), 8);
        let spider = static_registry_id("minecraft:entity_type", "minecraft:spider").unwrap();
        assert!(spawner.set_creature(spider));
        written.clear();
        write_update_tag(&spawner, &mut written);
        assert_eq!(sorted(&written), sorted(&bytes));
        assert!(!spawner.set_creature(100_000));

        for kind in [0, 1, 2, 26, 40] {
            written.clear();
            write_update_tag(&BlockEntity::empty(kind), &mut written);
            assert_eq!(written, [NO_TAG]);
        }
    }

    #[test]
    fn u6_payload_block_entity_list_is_local_and_ordered() {
        let mut column = ChunkColumn::empty(41);
        column.insert_block_entity(2, -60, 0, BlockEntity::empty(1));
        let mut buffer = Vec::new();
        write_chunk_payload(0, 0, &column, &mut buffer);
        assert_eq!(block_entity_list(&buffer), vec![(0x20, -60, 1)]);

        let mut far = ChunkColumn::empty(41);
        far.insert_block_entity(15, -60, 0, BlockEntity::empty(1));
        let mut far_buffer = Vec::new();
        write_chunk_payload(-1, 0, &far, &mut far_buffer);
        assert_eq!(block_entity_list(&far_buffer), vec![(0xF0, -60, 1)]);

        let mut six = ChunkColumn::empty(41);
        six.insert_block_entity(0, -60, 0, BlockEntity::empty(1));
        six.insert_block_entity(0, -59, 0, BlockEntity::empty(1));
        six.insert_block_entity(0, -60, 1, BlockEntity::empty(2));
        six.insert_block_entity(1, -60, 0, BlockEntity::empty(26));
        six.insert_block_entity(1, -60, 2, BlockEntity::empty(1));
        six.insert_block_entity(2, -60, 0, BlockEntity::empty(1));
        let mut buffer = Vec::new();
        write_chunk_payload(0, 0, &six, &mut buffer);
        let list = block_entity_list(&buffer);
        assert_eq!(
            list,
            vec![
                (0x00, -60, 1),
                (0x00, -59, 1),
                (0x01, -60, 2),
                (0x10, -60, 26),
                (0x12, -60, 1),
                (0x20, -60, 1),
            ]
        );

        six.set_block_entity_slot(0, -60, 0, 3, ItemStack::new(1, 5));
        let mut after_content = Vec::new();
        write_chunk_payload(0, 0, &six, &mut after_content);
        assert_eq!(block_entity_list(&after_content), list);

        six.remove_block_entity(1, -60, 2);
        let mut after_remove = Vec::new();
        write_chunk_payload(0, 0, &six, &mut after_remove);
        assert_eq!(block_entity_list(&after_remove).len(), 5);
    }
}
