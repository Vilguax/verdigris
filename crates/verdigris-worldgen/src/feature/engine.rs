use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde_json::Value;

use crate::biome::biome_names;
use crate::feature::caves::CaveFeature;
use crate::feature::climate::Climate;
use crate::feature::error::{FeatureError, full_key};
use crate::feature::features::{
    DiskConfig, OreConfig, OreScratch, run_disk, run_ore, run_scattered_ore,
};
use crate::feature::lakes::{Lake, Spring};
use crate::feature::lichen::MultifaceGrowth;
use crate::feature::numbers::HeightCtx;
use crate::feature::order::{GlobalOrder, build_order, overworld_biomes_from_features};
use crate::feature::palette::physics_of_state;
use crate::feature::placement::{BlockPredicate, Placement, Pos, biome_info_value};
use crate::feature::plants::{BlockColumn, SimpleBlock};
use crate::feature::region::{Heightmap, Region, WORLD_MAX_Y_EXCLUSIVE, WORLD_MIN_Y};
use crate::feature::registry::{
    ConfiguredFeature, FEATURES_JSON, FeatureRef, FeatureRegistry, PlacedFeature, PlacedRef,
};
use crate::feature::rng::FeatureRng;
use crate::feature::rocks::{BlockBlob, UnderwaterMagma};
use crate::feature::tall::TallFeature;
use crate::feature::zoom::biome_at_block;
use crate::material::zoom_seed;
use crate::xoroshiro::Xoroshiro;

const WORLD_CTX: HeightCtx = HeightCtx {
    min_y: -64,
    height: 384,
};

const MAX_COMPILE_DEPTH: usize = 64;

const REGION_RANDOM: &str = "minecraft:worldgen_region_random";

const BIOME_CELL_Y_MIN: i32 = -16;
const BIOME_CELL_Y_MAX_EXCLUSIVE: i32 = 80;

pub(crate) struct RunCtx<'a> {
    pub(crate) level_seed: i64,
    pub(crate) zoom_seed: i64,
    pub(crate) top_feature: Option<&'a BTreeSet<u16>>,
}

impl<'a> RunCtx<'a> {
    pub(crate) fn nested(&self) -> RunCtx<'a> {
        RunCtx {
            level_seed: self.level_seed,
            zoom_seed: self.zoom_seed,
            top_feature: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CompiledPlaced {
    placement: Vec<Placement>,
    feature: CompiledFeature,
}

impl CompiledPlaced {
    pub(crate) fn is_complete(&self) -> bool {
        self.feature.is_complete()
    }
}

#[derive(Clone, Debug)]
pub enum CompiledFeature {
    NoOp,
    Sequence(Vec<CompiledPlaced>),
    Overlay(Vec<CompiledPlaced>),
    SimpleRandomSelector(Vec<CompiledPlaced>),
    WeightedRandomSelector(Vec<(i32, CompiledPlaced)>),
    RandomBooleanSelector(Box<CompiledPlaced>, Box<CompiledPlaced>),
    RandomSelector(Box<CompiledPlaced>, Vec<(f32, CompiledPlaced)>),
    Ore(Box<OreConfig>),
    ScatteredOre(Box<OreConfig>),
    Disk(Box<DiskConfig>),
    SimpleBlock(Box<SimpleBlock>),
    BlockColumn(Box<BlockColumn>),
    Lake(Box<Lake>),
    Spring(Box<Spring>),
    MultifaceGrowth(Box<MultifaceGrowth>),
    UnderwaterMagma(Box<UnderwaterMagma>),
    BlockBlob(Box<BlockBlob>),
    FreezeTopLayer,
    Cave(CaveFeature),
    Tall(Box<TallFeature>),
    Unimplemented(String),
}

impl CompiledFeature {
    pub fn named(registry: &FeatureRegistry, name: &str) -> Result<Self, FeatureError> {
        compile_named_feature(registry, &full_key(name), 0)
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        ctx: &mut DecorationContext,
        level_seed: i64,
        pos: Pos,
    ) -> Result<bool, FeatureError> {
        let rc = RunCtx {
            level_seed,
            zoom_seed: zoom_seed(level_seed),
            top_feature: None,
        };
        place_feature(self, region, &rc, rng, ctx, pos)
    }

    fn is_complete(&self) -> bool {
        match self {
            Self::Unimplemented(_) => false,
            Self::Sequence(parts) | Self::Overlay(parts) | Self::SimpleRandomSelector(parts) => {
                parts.iter().all(CompiledPlaced::is_complete)
            }
            Self::WeightedRandomSelector(parts) => parts.iter().all(|(_, p)| p.is_complete()),
            Self::RandomBooleanSelector(a, b) => a.is_complete() && b.is_complete(),
            Self::RandomSelector(default, parts) => {
                default.is_complete() && parts.iter().all(|(_, p)| p.is_complete())
            }
            Self::Tall(tall) => tall.is_complete(),
            _ => true,
        }
    }
}

pub struct DecorationContext {
    placed: Vec<Pos>,
    unimplemented: usize,
    ore: OreScratch,
    region_rng: Option<Xoroshiro>,
}

impl Default for DecorationContext {
    fn default() -> Self {
        Self {
            placed: Vec::new(),
            unimplemented: 0,
            ore: OreScratch::default(),
            region_rng: Some(Xoroshiro::from_seed(0)),
        }
    }
}

impl DecorationContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn in_level() -> Self {
        Self {
            region_rng: None,
            ..Self::default()
        }
    }

    pub fn placed(&self) -> &[Pos] {
        &self.placed
    }

    pub fn placed_capacity(&self) -> usize {
        self.placed.capacity()
    }

    pub fn unimplemented_hits(&self) -> usize {
        self.unimplemented
    }

    fn reset(&mut self) {
        self.placed.clear();
        self.unimplemented = 0;
    }
}

pub struct Decoration {
    order: GlobalOrder,
    compiled: BTreeMap<String, CompiledPlaced>,
    allowed_biomes: BTreeMap<String, BTreeSet<u16>>,
}

impl Decoration {
    pub fn embedded() -> Result<Self, FeatureError> {
        let root: Value =
            serde_json::from_str(FEATURES_JSON).map_err(|e| FeatureError::Json(e.to_string()))?;
        let registry = FeatureRegistry::from_value(&root)?;
        Self::build(&registry, &root)
    }

    pub fn build(registry: &FeatureRegistry, root: &Value) -> Result<Self, FeatureError> {
        let biomes = overworld_biomes_from_features(root)?;
        let order = build_order(&biomes)?;

        let mut compiled = BTreeMap::new();
        for (name, pf) in &registry.placed {
            compiled.insert(name.clone(), compile_placed(registry, pf, 0)?);
        }

        let names = biome_names();
        let mut allowed_biomes: BTreeMap<String, BTreeSet<u16>> = BTreeMap::new();
        for (biome_name, steps) in &biomes {
            if let Some(id) = names.id_of(biome_name) {
                for step in steps {
                    for feat in step {
                        allowed_biomes.entry(feat.clone()).or_default().insert(id);
                    }
                }
            }
        }

        Ok(Decoration {
            order,
            compiled,
            allowed_biomes,
        })
    }

    pub fn order(&self) -> &GlobalOrder {
        &self.order
    }

    pub fn incomplete(&self) -> Vec<&str> {
        let unfinished = |name: &&str| self.compiled.get(*name).is_none_or(|p| !p.is_complete());
        let mut names: Vec<&str> = (self.order.steps().iter().flatten().map(String::as_str))
            .filter(unfinished)
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn decorate_chunk<R: Region>(
        &self,
        region: &mut R,
        ctx: &mut DecorationContext,
        level_seed: i64,
        cx: i32,
        cz: i32,
    ) -> Result<(), FeatureError> {
        self.decorate_chunk_filtered(region, ctx, level_seed, cx, cz, None)
    }

    pub fn decorate_chunk_filtered<R: Region>(
        &self,
        region: &mut R,
        ctx: &mut DecorationContext,
        level_seed: i64,
        cx: i32,
        cz: i32,
        enabled: Option<&BTreeSet<String>>,
    ) -> Result<(), FeatureError> {
        ctx.reset();
        let candidate = aggregate_stored_biomes(region, cx, cz)?;
        let seed = zoom_seed(level_seed);
        let min_x = cx.wrapping_mul(16);
        let min_z = cz.wrapping_mul(16);
        ctx.region_rng = Some(
            Xoroshiro::from_seed(level_seed)
                .fork_positional()
                .from_hash_of(REGION_RANDOM)
                .fork_positional()
                .at(min_x, 0, min_z),
        );
        let mut rng = FeatureRng::new(0);
        let decoration_seed = rng.set_decoration_seed(level_seed, min_x, min_z);
        let empty: BTreeSet<u16> = BTreeSet::new();

        for step in 0..self.order.steps().len() {
            for (i, name) in self.order.step(step).iter().enumerate() {
                if let Some(filter) = enabled
                    && !filter.contains(name)
                {
                    continue;
                }
                if !self.is_active(name, &candidate) {
                    continue;
                }
                let Some(compiled) = self.compiled.get(name) else {
                    continue;
                };
                rng.set_feature_seed(decoration_seed, i as i32, step as i32);
                let rc = RunCtx {
                    level_seed,
                    zoom_seed: seed,
                    top_feature: Some(self.allowed_biomes.get(name).unwrap_or(&empty)),
                };
                run_placed(
                    compiled,
                    region,
                    &rc,
                    &mut rng,
                    ctx,
                    (min_x, WORLD_MIN_Y, min_z),
                )?;
            }
        }
        Ok(())
    }

    fn is_active(&self, name: &str, candidate: &BTreeSet<u16>) -> bool {
        match self.allowed_biomes.get(name) {
            Some(set) => set.iter().any(|b| candidate.contains(b)),
            None => false,
        }
    }
}

fn aggregate_stored_biomes<R: Region>(
    region: &R,
    cx: i32,
    cz: i32,
) -> Result<BTreeSet<u16>, FeatureError> {
    let mut set = BTreeSet::new();
    for dz in -1i32..=1 {
        for dx in -1i32..=1 {
            let base_cx = cx.wrapping_add(dx).wrapping_mul(4);
            let base_cz = cz.wrapping_add(dz).wrapping_mul(4);
            for gx in 0..4 {
                for gz in 0..4 {
                    for qy in BIOME_CELL_Y_MIN..BIOME_CELL_Y_MAX_EXCLUSIVE {
                        set.insert(region.stored_biome(base_cx + gx, qy, base_cz + gz)?);
                    }
                }
            }
        }
    }
    Ok(set)
}

fn compile_placed(
    registry: &FeatureRegistry,
    pf: &PlacedFeature,
    depth: usize,
) -> Result<CompiledPlaced, FeatureError> {
    let mut placement = Vec::with_capacity(pf.placement.len());
    for spec in &pf.placement {
        placement.push(Placement::compile(&spec.ty, &spec.config, &WORLD_CTX)?);
    }
    let feature = compile_feature_ref(registry, &pf.feature, depth)?;
    Ok(CompiledPlaced { placement, feature })
}

fn compile_feature_ref(
    registry: &FeatureRegistry,
    r: &FeatureRef,
    depth: usize,
) -> Result<CompiledFeature, FeatureError> {
    if depth >= MAX_COMPILE_DEPTH {
        return Err(FeatureError::DepthLimit("feature".to_string()));
    }
    match r {
        FeatureRef::Named(n) => {
            let cf = registry
                .features
                .get(n)
                .ok_or_else(|| FeatureError::UnknownReference(n.clone()))?;
            compile_configured(registry, cf, depth + 1)
        }
        FeatureRef::Inline(cf) => compile_configured(registry, cf, depth + 1),
    }
}

fn compile_placed_ref(
    registry: &FeatureRegistry,
    r: &PlacedRef,
    depth: usize,
) -> Result<CompiledPlaced, FeatureError> {
    if depth >= MAX_COMPILE_DEPTH {
        return Err(FeatureError::DepthLimit("placed_feature".to_string()));
    }
    match r {
        PlacedRef::Named(n) => {
            let pf = registry
                .placed
                .get(n)
                .ok_or_else(|| FeatureError::UnknownReference(n.clone()))?;
            compile_placed(registry, pf, depth + 1)
        }
        PlacedRef::Inline(pf) => compile_placed(registry, pf, depth + 1),
    }
}

fn compile_configured(
    registry: &FeatureRegistry,
    cf: &ConfiguredFeature,
    depth: usize,
) -> Result<CompiledFeature, FeatureError> {
    match cf {
        ConfiguredFeature::NoOp => Ok(CompiledFeature::NoOp),
        ConfiguredFeature::Leaf { ty, config } => match ty.as_str() {
            "ore" => Ok(CompiledFeature::Ore(Box::new(OreConfig::compile(config)?))),
            "scattered_ore" => Ok(CompiledFeature::ScatteredOre(Box::new(OreConfig::compile(
                config,
            )?))),
            "disk" => Ok(CompiledFeature::Disk(Box::new(DiskConfig::compile_named(
                config,
                &registry.providers,
            )?))),
            "simple_block" => Ok(match SimpleBlock::compile(config, &registry.providers)? {
                Some(block) => CompiledFeature::SimpleBlock(Box::new(block)),
                None => CompiledFeature::Unimplemented(ty.clone()),
            }),
            "block_column" => Ok(CompiledFeature::BlockColumn(Box::new(
                BlockColumn::compile(config, &registry.providers)?,
            ))),
            "lake" => Ok(CompiledFeature::Lake(Box::new(Lake::compile(
                config,
                &registry.providers,
            )?))),
            "spring_feature" => Ok(CompiledFeature::Spring(Box::new(Spring::compile(config)?))),
            "multiface_growth" => Ok(CompiledFeature::MultifaceGrowth(Box::new(
                MultifaceGrowth::compile(config)?,
            ))),
            "underwater_magma" => Ok(CompiledFeature::UnderwaterMagma(Box::new(
                UnderwaterMagma::compile(config)?,
            ))),
            "block_blob" => Ok(CompiledFeature::BlockBlob(Box::new(BlockBlob::compile(
                config,
            )?))),
            "freeze_top_layer" => Climate::embedded().map(|_| CompiledFeature::FreezeTopLayer),
            _ => Ok(
                if let Some(cave) = CaveFeature::compile(ty, config, &registry.providers)? {
                    CompiledFeature::Cave(cave)
                } else if let Some(tall) = TallFeature::compile(ty, config, registry, depth)? {
                    CompiledFeature::Tall(Box::new(tall))
                } else {
                    CompiledFeature::Unimplemented(ty.clone())
                },
            ),
        },
        ConfiguredFeature::Sequence(v) => {
            Ok(CompiledFeature::Sequence(compile_refs(registry, v, depth)?))
        }
        ConfiguredFeature::Overlay(v) => {
            Ok(CompiledFeature::Overlay(compile_refs(registry, v, depth)?))
        }
        ConfiguredFeature::SimpleRandomSelector(v) => Ok(CompiledFeature::SimpleRandomSelector(
            compile_refs(registry, v, depth)?,
        )),
        ConfiguredFeature::WeightedRandomSelector(v) => {
            let mut out = Vec::with_capacity(v.len());
            for (w, r) in v {
                out.push((*w, compile_placed_ref(registry, r, depth)?));
            }
            Ok(CompiledFeature::WeightedRandomSelector(out))
        }
        ConfiguredFeature::RandomBooleanSelector { if_true, if_false } => {
            Ok(CompiledFeature::RandomBooleanSelector(
                Box::new(compile_placed_ref(registry, if_true, depth)?),
                Box::new(compile_placed_ref(registry, if_false, depth)?),
            ))
        }
        ConfiguredFeature::RandomSelector { default, entries } => {
            let def = Box::new(compile_placed_ref(registry, default, depth)?);
            let mut out = Vec::with_capacity(entries.len());
            for (c, r) in entries {
                out.push((*c, compile_placed_ref(registry, r, depth)?));
            }
            Ok(CompiledFeature::RandomSelector(def, out))
        }
    }
}

pub(crate) fn compile_named_feature(
    registry: &FeatureRegistry,
    name: &str,
    depth: usize,
) -> Result<CompiledFeature, FeatureError> {
    compile_feature_ref(registry, &FeatureRef::Named(name.to_string()), depth)
}

pub(crate) fn compile_placed_value(
    registry: &FeatureRegistry,
    placed: &Value,
    depth: usize,
) -> Result<CompiledPlaced, FeatureError> {
    let placed = FeatureRegistry::default().parse_placed_ref(placed)?;
    compile_placed_ref(registry, &placed, depth)
}

fn compile_refs(
    registry: &FeatureRegistry,
    refs: &[PlacedRef],
    depth: usize,
) -> Result<Vec<CompiledPlaced>, FeatureError> {
    let mut out = Vec::with_capacity(refs.len());
    for r in refs {
        out.push(compile_placed_ref(registry, r, depth)?);
    }
    Ok(out)
}

pub(crate) fn run_placed<R: Region>(
    pf: &CompiledPlaced,
    region: &mut R,
    rc: &RunCtx,
    rng: &mut FeatureRng,
    ctx: &mut DecorationContext,
    origin: Pos,
) -> Result<bool, FeatureError> {
    run_modifiers(&pf.placement, &pf.feature, region, rc, rng, ctx, origin)
}

#[allow(clippy::too_many_arguments)]
fn run_modifiers<R: Region>(
    mods: &[Placement],
    feature: &CompiledFeature,
    region: &mut R,
    rc: &RunCtx,
    rng: &mut FeatureRng,
    ctx: &mut DecorationContext,
    pos: Pos,
) -> Result<bool, FeatureError> {
    match mods.split_first() {
        None => place_feature(feature, region, rc, rng, ctx, pos),
        Some((head, tail)) => step(head, tail, feature, region, rc, rng, ctx, pos),
    }
}

#[allow(clippy::too_many_arguments)]
fn step<R: Region>(
    head: &Placement,
    tail: &[Placement],
    feature: &CompiledFeature,
    region: &mut R,
    rc: &RunCtx,
    rng: &mut FeatureRng,
    ctx: &mut DecorationContext,
    pos: Pos,
) -> Result<bool, FeatureError> {
    let mut any = false;
    match head {
        Placement::Count(p) => {
            let n = p.sample(rng).max(0);
            for _ in 0..n {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::CountOnEveryLayer(p) => {
            let mut layer = 0i32;
            loop {
                let mut placed_any = false;
                let mut i = 0i32;
                while i < p.sample(rng) {
                    let x = pos.0.wrapping_add(rng.next_int_bounded(16));
                    let z = pos.2.wrapping_add(rng.next_int_bounded(16));
                    if let Some(y) = find_on_ground(region, x, z, layer)? {
                        any |= run_modifiers(tail, feature, region, rc, rng, ctx, (x, y, z))?;
                        placed_any = true;
                    }
                    i += 1;
                }
                if !placed_any {
                    break;
                }
                layer += 1;
            }
        }
        Placement::NoiseThresholdCount {
            noise_level,
            below,
            above,
        } => {
            let noise = biome_info_value(pos.0, pos.2, 200.0);
            let count = if noise < *noise_level { *below } else { *above };
            for _ in 0..count.max(0) {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::NoiseBasedCount {
            noise_factor,
            noise_offset,
            ratio,
        } => {
            let noise = biome_info_value(pos.0, pos.2, *noise_factor);
            let count = ((noise + noise_offset) * f64::from(*ratio)).ceil() as i32;
            for _ in 0..count.max(0) {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::RarityFilter(chance) => {
            if rng.next_float() < 1.0 / (*chance as f32) {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::RandomChance(prob) => {
            if rng.next_float() < *prob {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::InSquare => {
            let x = pos.0.wrapping_add(rng.next_int_bounded(16));
            let z = pos.2.wrapping_add(rng.next_int_bounded(16));
            any |= run_modifiers(tail, feature, region, rc, rng, ctx, (x, pos.1, z))?;
        }
        Placement::HeightRange(h) => {
            let y = h.sample(rng);
            any |= run_modifiers(tail, feature, region, rc, rng, ctx, (pos.0, y, pos.2))?;
        }
        Placement::Heightmap(map) => {
            let y = region.read_heightmap(*map, pos.0, pos.2)?;
            if y > WORLD_MIN_Y {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, (pos.0, y, pos.2))?;
            }
        }
        Placement::Offset(x, y, z) => {
            let dx = x.sample(rng);
            let dy = y.sample(rng);
            let dz = z.sample(rng);
            let np = (
                pos.0.wrapping_add(dx),
                pos.1.wrapping_add(dy),
                pos.2.wrapping_add(dz),
            );
            any |= run_modifiers(tail, feature, region, rc, rng, ctx, np)?;
        }
        Placement::Biome => {
            if biome_allows(region, rc, pos)? {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::BlockPredicateFilter(pred) => {
            if pred.test(region, pos.0, pos.1, pos.2)? {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::SurfaceRelativeThresholdFilter {
            heightmap,
            min,
            max,
        } => {
            let surface = i64::from(region.read_heightmap(*heightmap, pos.0, pos.2)?);
            let lo = surface + i64::from(*min);
            let hi = surface + i64::from(*max);
            if (lo..=hi).contains(&i64::from(pos.1)) {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::SurfaceWaterDepthFilter { max_depth } => {
            let floor = region.read_heightmap(Heightmap::OceanFloor, pos.0, pos.2)?;
            let surface = region.read_heightmap(Heightmap::WorldSurface, pos.0, pos.2)?;
            if surface - floor <= *max_depth {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::EnvironmentScan {
            up,
            target,
            allowed,
            max_steps,
        } => {
            let found = scan_column(region, pos, *up, target, allowed.as_ref(), *max_steps)?;
            if let Some(found) = found {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, found)?;
            }
        }
        Placement::RandomlySelected(list) => {
            if !list.is_empty() {
                let pick = rng.next_int_bounded(list.len() as i32) as usize;
                any |= step(&list[pick], tail, feature, region, rc, rng, ctx, pos)?;
            }
        }
        Placement::FixedPlacement(positions) => {
            for p in positions {
                any |= run_modifiers(tail, feature, region, rc, rng, ctx, *p)?;
            }
        }
        Placement::Cuboid {
            include_edges,
            include_interior,
            xz_size,
            y_size,
        } => {
            let sy = y_size.sample(rng);
            let sx = xz_size.sample(rng);
            let sz = xz_size.sample(rng);
            for dx in 0..=sx {
                for dy in 0..=sy {
                    for dz in 0..=sz {
                        let faces = [(dx, sx), (dy, sy), (dz, sz)]
                            .into_iter()
                            .filter(|(at, end)| *at == 0 || at == end)
                            .count();
                        if (faces < 2 || *include_edges) && (faces > 0 || *include_interior) {
                            let np = (
                                pos.0.wrapping_add(dx),
                                pos.1.wrapping_add(dy),
                                pos.2.wrapping_add(dz),
                            );
                            any |= run_modifiers(tail, feature, region, rc, rng, ctx, np)?;
                        }
                    }
                }
            }
        }
    }
    Ok(any)
}

fn scan_column<R: Region>(
    region: &R,
    (x, start, z): Pos,
    up: bool,
    target: &BlockPredicate,
    allowed: Option<&BlockPredicate>,
    max_steps: i32,
) -> Result<Option<Pos>, FeatureError> {
    let searchable = |y: i32| match allowed {
        Some(predicate) => predicate.test(region, x, y, z),
        None => Ok(true),
    };
    if !searchable(start)? {
        return Ok(None);
    }
    let mut y = start;
    for _ in 0..max_steps {
        if target.test(region, x, y, z)? {
            return Ok(Some((x, y, z)));
        }
        y += if up { 1 } else { -1 };
        if !(WORLD_MIN_Y..WORLD_MAX_Y_EXCLUSIVE).contains(&y) {
            return Ok(None);
        }
        if !searchable(y)? {
            break;
        }
    }
    Ok(target.test(region, x, y, z)?.then_some((x, y, z)))
}

fn biome_allows<R: Region>(region: &R, rc: &RunCtx, pos: Pos) -> Result<bool, FeatureError> {
    let set = rc.top_feature.ok_or_else(|| {
        FeatureError::Region("biome filter without top-level feature context".to_string())
    })?;
    let b = biome_at_block(region, rc.zoom_seed, pos.0, pos.1, pos.2)?;
    Ok(set.contains(&b))
}

fn find_on_ground<R: Region>(
    region: &R,
    x: i32,
    z: i32,
    target_layer: i32,
) -> Result<Option<i32>, FeatureError> {
    let top = region.read_heightmap(Heightmap::OceanFloorWg, x, z)?;
    let mut found = 0i32;
    let mut y = top;
    while y > WORLD_MIN_Y {
        let here = physics_of_state(u32::from(region.read_block(x, y, z)?));
        let below = physics_of_state(u32::from(region.read_block(x, y - 1, z)?));
        if (here.is_air() || here.is_replaceable()) && below.is_legacy_solid() {
            if found == target_layer {
                return Ok(Some(y));
            }
            found += 1;
        }
        y -= 1;
    }
    Ok(None)
}

pub(crate) fn place_feature<R: Region>(
    feature: &CompiledFeature,
    region: &mut R,
    rc: &RunCtx,
    rng: &mut FeatureRng,
    ctx: &mut DecorationContext,
    pos: Pos,
) -> Result<bool, FeatureError> {
    let nested = rc.nested();
    match feature {
        CompiledFeature::NoOp => Ok(true),
        CompiledFeature::Unimplemented(_) => {
            ctx.placed.push(pos);
            ctx.unimplemented += 1;
            Ok(false)
        }
        CompiledFeature::Ore(cfg) => run_ore(cfg, region, rng, &mut ctx.ore, pos.0, pos.1, pos.2),
        CompiledFeature::ScatteredOre(cfg) => {
            run_scattered_ore(cfg, region, rng, pos.0, pos.1, pos.2)
        }
        CompiledFeature::Disk(cfg) => run_disk(cfg, region, rng, pos.0, pos.1, pos.2),
        CompiledFeature::SimpleBlock(cfg) => cfg.run(region, rng, ctx.region_rng.as_mut(), pos),
        CompiledFeature::BlockColumn(cfg) => cfg.run(region, rng, pos),
        CompiledFeature::Lake(cfg) => cfg.run(region, rng, rc.zoom_seed, pos),
        CompiledFeature::Spring(cfg) => cfg.run(region, pos),
        CompiledFeature::MultifaceGrowth(cfg) => cfg.run(region, rng, pos),
        CompiledFeature::UnderwaterMagma(cfg) => cfg.run(region, rng, pos),
        CompiledFeature::BlockBlob(cfg) => cfg.run(region, rng, pos),
        CompiledFeature::Tall(cfg) => cfg.run(region, rc, rng, ctx, pos),
        CompiledFeature::FreezeTopLayer => {
            Climate::embedded()?.freeze_top_layer(region, rc.zoom_seed, pos)
        }
        CompiledFeature::Cave(cfg) => cfg.run(region, rng, rc.level_seed, pos),
        CompiledFeature::Sequence(children) => {
            for child in children {
                if !run_placed(child, region, &nested, rng, ctx, pos)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        CompiledFeature::Overlay(children) => {
            let mut any = false;
            for child in children {
                any |= run_placed(child, region, &nested, rng, ctx, pos)?;
            }
            Ok(any)
        }
        CompiledFeature::SimpleRandomSelector(children) => {
            if children.is_empty() {
                return Ok(false);
            }
            let pick = rng.next_int_bounded(children.len() as i32) as usize;
            run_placed(&children[pick], region, &nested, rng, ctx, pos)
        }
        CompiledFeature::WeightedRandomSelector(children) => {
            if children.is_empty() {
                return Ok(false);
            }
            let total: i32 = children.iter().map(|(w, _)| *w).sum();
            if total <= 0 {
                return Ok(false);
            }
            let mut roll = rng.next_int_bounded(total);
            for (w, child) in children {
                roll -= *w;
                if roll < 0 {
                    return run_placed(child, region, &nested, rng, ctx, pos);
                }
            }
            run_placed(
                &children[children.len() - 1].1,
                region,
                &nested,
                rng,
                ctx,
                pos,
            )
        }
        CompiledFeature::RandomBooleanSelector(if_true, if_false) => {
            if rng.next_boolean() {
                run_placed(if_true, region, &nested, rng, ctx, pos)
            } else {
                run_placed(if_false, region, &nested, rng, ctx, pos)
            }
        }
        CompiledFeature::RandomSelector(default, entries) => {
            for (chance, child) in entries {
                if rng.next_float() < *chance {
                    return run_placed(child, region, &nested, rng, ctx, pos);
                }
            }
            run_placed(default, region, &nested, rng, ctx, pos)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::numbers::IntProvider;
    use crate::feature::region::TestRegion;
    use std::collections::BTreeSet;

    fn load() -> Decoration {
        Decoration::embedded().expect("decoration loads")
    }

    fn leaf(count: i32) -> CompiledPlaced {
        CompiledPlaced {
            placement: vec![Placement::Count(IntProvider::Constant(count))],
            feature: CompiledFeature::Unimplemented("test".to_string()),
        }
    }

    #[test]
    fn sequence_stops_at_first_failure_overlay_runs_all() {
        let mut region = TestRegion::new((0, 0));
        let seq = CompiledPlaced {
            placement: Vec::new(),
            feature: CompiledFeature::Sequence(vec![leaf(2), leaf(3)]),
        };
        let ovl = CompiledPlaced {
            placement: Vec::new(),
            feature: CompiledFeature::Overlay(vec![leaf(2), leaf(3)]),
        };
        let fb = BTreeSet::new();
        let rc = RunCtx {
            level_seed: 0,
            zoom_seed: 0,
            top_feature: Some(&fb),
        };
        let mut rng = FeatureRng::new(1);
        let mut ctx = DecorationContext::new();
        run_placed(&seq, &mut region, &rc, &mut rng, &mut ctx, (0, 0, 0)).unwrap();
        assert_eq!(
            ctx.placed().len(),
            2,
            "sequence stops after first child fails"
        );

        let mut rng2 = FeatureRng::new(1);
        let mut ctx2 = DecorationContext::new();
        run_placed(&ovl, &mut region, &rc, &mut rng2, &mut ctx2, (0, 0, 0)).unwrap();
        assert_eq!(ctx2.placed().len(), 5, "overlay runs every child");
    }

    #[test]
    fn in_square_consumes_two_int_draws() {
        let mut region = TestRegion::new((0, 0));
        let pf = CompiledPlaced {
            placement: vec![Placement::InSquare],
            feature: CompiledFeature::Unimplemented("test".to_string()),
        };
        let fb = BTreeSet::new();
        let rc = RunCtx {
            level_seed: 0,
            zoom_seed: 0,
            top_feature: Some(&fb),
        };
        let mut rng = FeatureRng::new(5);
        let probe = rng.clone();
        let mut ctx = DecorationContext::new();
        run_placed(&pf, &mut region, &rc, &mut rng, &mut ctx, (0, 64, 0)).unwrap();
        assert_eq!(ctx.placed().len(), 1);
        let mut check = probe;
        check.next_int_bounded(16);
        check.next_int_bounded(16);
        assert_eq!(rng.next_bits(32), check.next_bits(32));
    }

    #[test]
    fn decoration_builds() {
        let dec = load();
        assert_eq!(dec.order().steps().len(), 11);
        assert!(dec.compiled.contains_key("minecraft:ore_coal_upper"));
    }

    #[test]
    fn decoration_seed_is_world_seed_at_origin() {
        let mut rng = FeatureRng::new(0);
        let d = rng.set_decoration_seed(123456789, 0, 0);
        assert_eq!(d, 123456789);
    }

    #[test]
    fn decorate_chunk_runs_and_reuses_buffers() {
        let dec = load();
        let fresh = || {
            let mut region = TestRegion::new((0, 0));
            region.set_default_biome(0);
            for cx in -8..=8 {
                for cz in -8..=8 {
                    region.set_terrain_ready(cx, cz, true);
                }
            }
            region
        };
        let mut ctx = DecorationContext::new();
        let mut region = fresh();
        dec.decorate_chunk(&mut region, &mut ctx, 20261029, 0, 0)
            .expect("decorates");
        let cap_after_first = ctx.placed_capacity();
        let mut region = fresh();
        dec.decorate_chunk(&mut region, &mut ctx, 20261029, 0, 0)
            .expect("decorates again");
        assert_eq!(ctx.placed_capacity(), cap_after_first);
    }

    #[test]
    fn fixed_placement_emits_configured_positions() {
        let mut region = TestRegion::new((0, 0));
        let pf = CompiledPlaced {
            placement: vec![Placement::FixedPlacement(vec![(1, 2, 3), (4, 5, 6)])],
            feature: CompiledFeature::Unimplemented("test".to_string()),
        };
        let fb = BTreeSet::new();
        let rc = RunCtx {
            level_seed: 0,
            zoom_seed: 0,
            top_feature: Some(&fb),
        };
        let mut rng = FeatureRng::new(1);
        let mut ctx = DecorationContext::new();
        run_placed(&pf, &mut region, &rc, &mut rng, &mut ctx, (0, 0, 0)).unwrap();
        assert_eq!(ctx.placed(), &[(1, 2, 3), (4, 5, 6)]);
    }

    #[test]
    fn count_on_every_layer_without_ground_emits_nothing() {
        let mut region = TestRegion::new((0, 0));
        let pf = CompiledPlaced {
            placement: vec![Placement::CountOnEveryLayer(IntProvider::Constant(6))],
            feature: CompiledFeature::Unimplemented("test".to_string()),
        };
        let fb = BTreeSet::new();
        let rc = RunCtx {
            level_seed: 0,
            zoom_seed: 0,
            top_feature: Some(&fb),
        };
        let mut rng = FeatureRng::new(1);
        let mut ctx = DecorationContext::new();
        run_placed(&pf, &mut region, &rc, &mut rng, &mut ctx, (0, 0, 0)).unwrap();
        assert!(ctx.placed().is_empty());
    }

    #[test]
    fn randomly_selected_picks_then_applies_offset() {
        let mut region = TestRegion::new((0, 0));
        let pf = CompiledPlaced {
            placement: vec![Placement::RandomlySelected(vec![Placement::Offset(
                IntProvider::Constant(1),
                IntProvider::Constant(-1),
                IntProvider::Constant(2),
            )])],
            feature: CompiledFeature::Unimplemented("test".to_string()),
        };
        let fb = BTreeSet::new();
        let rc = RunCtx {
            level_seed: 0,
            zoom_seed: 0,
            top_feature: Some(&fb),
        };
        let mut rng = FeatureRng::new(1);
        let mut ctx = DecorationContext::new();
        run_placed(&pf, &mut region, &rc, &mut rng, &mut ctx, (10, 20, 30)).unwrap();
        assert_eq!(ctx.placed(), &[(11, 19, 32)]);
        assert_eq!(ctx.unimplemented_hits(), 1);
    }
}
