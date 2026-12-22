use std::cell::Cell;

use verdigris_worldgen::biome_names;
use verdigris_worldgen::feature::{
    Decoration, DecorationContext, FeatureError, Heightmap, Region, TestRegion,
};

const STONE: u16 = 1;
const GRASS_BLOCK: u16 = 9;

type Placed = Vec<((i32, i32, i32), u16)>;

struct CountingRegion {
    base: TestRegion,
    placed: Placed,
    neighbor_reads: Cell<usize>,
    center: (i32, i32),
}

impl CountingRegion {
    fn new(biome: u16) -> Self {
        let mut base = TestRegion::new((0, 0));
        base.set_default_biome(biome);
        for x in -16..32 {
            for z in -16..32 {
                base.set_heightmap(x, z, 64);
                base.set_block_preset(x, 63, z, GRASS_BLOCK);
                for y in 48..63 {
                    base.set_block_preset(x, y, z, STONE);
                }
            }
        }
        Self {
            base,
            placed: Vec::new(),
            neighbor_reads: Cell::new(0),
            center: (0, 0),
        }
    }
}

impl Region for CountingRegion {
    fn center(&self) -> (i32, i32) {
        self.base.center()
    }
    fn read_block(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        self.base.read_block(x, y, z)
    }
    fn read_heightmap(&self, map: Heightmap, x: i32, z: i32) -> Result<i32, FeatureError> {
        self.base.read_heightmap(map, x, z)
    }
    fn read_biome(&self, x: i32, y: i32, z: i32) -> Result<u16, FeatureError> {
        if (x >> 4, z >> 4) != self.center {
            self.neighbor_reads.set(self.neighbor_reads.get() + 1);
        }
        self.base.read_biome(x, y, z)
    }
    fn write_block(&mut self, x: i32, y: i32, z: i32, state: u16) -> Result<bool, FeatureError> {
        self.placed.push(((x, y, z), state));
        self.base.write_block(x, y, z, state)
    }
}

fn decorated(biome: u16) -> Placed {
    let mut region = CountingRegion::new(biome);
    Decoration::embedded()
        .unwrap()
        .decorate_chunk(&mut region, &mut DecorationContext::new(), 20261029, 0, 0)
        .unwrap();
    region.placed
}

#[test]
fn plains_activates_features_deterministically() {
    let plains = biome_names()
        .id_of("minecraft:plains")
        .expect("plains biome id");
    let placed = decorated(plains);
    assert!(
        !placed.is_empty(),
        "plains should activate block-placing features"
    );
    assert_eq!(
        decorated(plains),
        placed,
        "aggregation + biome gating must be deterministic"
    );
}

#[test]
fn biome_absent_from_overworld_activates_no_features() {
    assert_eq!(
        decorated(60000),
        [],
        "a biome in no overworld feature list activates nothing"
    );
}

#[test]
fn aggregation_reads_stored_biomes_of_the_nine_chunks() {
    let dec = Decoration::embedded().unwrap();
    let plains = biome_names()
        .id_of("minecraft:plains")
        .expect("plains biome id");
    let mut region = CountingRegion::new(plains);
    let mut ctx = DecorationContext::new();
    dec.decorate_chunk(&mut region, &mut ctx, 20261029, 0, 0)
        .unwrap();
    assert!(
        region.neighbor_reads.get() > 0,
        "decorate_chunk must read stored biomes from the 8 neighbor chunks, not only the center"
    );
}
