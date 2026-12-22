use std::collections::BTreeSet;

use serde_json::Value;

use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::state_id_of;
use crate::feature::ground::{Ground, ground, put, text};
use crate::feature::lakes::{block_set, field};
use crate::feature::lichen::{UP, WALLS, read, step};
use crate::feature::numbers::weighted_pick;
use crate::feature::placement::Pos;
use crate::feature::reactions::settle;
use crate::feature::region::{GeneratedEntity, Heightmap, Region, WORLD_MIN_Y};
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, has_property, property, with_property};
use crate::feature::template::{Template, processor_list, template};
use crate::hash::hash_position;
use crate::lcg::Lcg;

const ROTATIONS: [&str; 4] = ["none", "clockwise_90", "180", "counterclockwise_90"];
const FOSSIL_DEPTH: i32 = 15;
const FOSSIL_LOWEST: i32 = WORLD_MIN_Y + 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rotation(usize);

impl Rotation {
    fn turn(self, (x, y, z): Pos) -> Pos {
        match self.0 {
            1 => (-z, y, x),
            2 => (-x, y, -z),
            3 => (z, y, -x),
            _ => (x, y, z),
        }
    }

    fn turn_state(self, state: u32) -> u32 {
        if let Some(facing) = property(state, "facing") {
            const SIDES: [&str; 4] = ["north", "east", "south", "west"];
            return SIDES
                .iter()
                .position(|side| *side == facing)
                .and_then(|i| with_property(state, "facing", SIDES[(i + self.0) % 4]))
                .unwrap_or(state);
        }
        let other = match property(state, "axis") {
            Some("x") if self.0 % 2 == 1 => "z",
            Some("z") if self.0 % 2 == 1 => "x",
            _ => return state,
        };
        with_property(state, "axis", other).unwrap_or(state)
    }
}

#[derive(Clone, Debug)]
struct Replacement {
    input: StateSet,
    output: u32,
    loot: Option<String>,
}

#[derive(Clone, Debug)]
enum Processor {
    Rot(f32),
    Protect(StateSet),
    Replace(Vec<Replacement>),
}

fn kind<'a>(value: &'a Value, key: &str) -> Result<&'a str, FeatureError> {
    text(value, key).map(strip_ns)
}

fn unknown<T>(namespace: &str, name: &str) -> Result<T, FeatureError> {
    Err(FeatureError::UnknownType {
        namespace: namespace.to_string(),
        name: name.to_string(),
    })
}

impl Replacement {
    fn compile(rule: &Value) -> Result<Self, FeatureError> {
        let input = field(rule, "input_predicate")?;
        match kind(input, "predicate_type")? {
            "block_match" => {}
            other => return unknown("input_predicate", other),
        }
        match kind(field(rule, "location_predicate")?, "predicate_type")? {
            "always_true" => {}
            other => return unknown("location_predicate", other),
        }
        let loot = match rule.get("block_entity_modifier") {
            Some(modifier) => match kind(modifier, "type")? {
                "append_loot" => Some(text(modifier, "loot_table")?.to_string()),
                other => return unknown("block_entity_modifier", other),
            },
            None => None,
        };
        Ok(Self {
            input: block_set(field(input, "block")?)?,
            output: state_id_of(field(rule, "output_state")?)?,
            loot,
        })
    }
}

fn compile_processors(value: Option<&Value>) -> Result<Vec<Processor>, FeatureError> {
    let bad = || FeatureError::BadField("processors".to_string());
    let list = match value {
        None => return Ok(Vec::new()),
        Some(Value::String(name)) => processor_list(name)?,
        Some(Value::Object(inline)) => inline.get("processors").ok_or_else(bad)?,
        Some(list) => list,
    };
    list.as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|entry| match kind(entry, "processor_type")? {
            "block_rot" => field(entry, "integrity")?
                .as_f64()
                .map(|v| Processor::Rot(v as f32))
                .ok_or_else(bad),
            "protected_blocks" => Ok(Processor::Protect(block_set(field(entry, "value")?)?)),
            "rule" => field(entry, "rules")?
                .as_array()
                .ok_or_else(bad)?
                .iter()
                .map(Replacement::compile)
                .collect::<Result<_, _>>()
                .map(Processor::Replace),
            other => unknown("processor", other),
        })
        .collect()
}

struct Piece {
    at: Pos,
    state: u32,
    loot: Option<String>,
}

fn process<R: Region>(
    region: &R,
    rng: &mut FeatureRng,
    processors: &[Processor],
    mut piece: Piece,
) -> Result<Option<Piece>, FeatureError> {
    for processor in processors {
        match processor {
            Processor::Rot(integrity) => {
                if rng.next_float() > *integrity {
                    return Ok(None);
                }
            }
            Processor::Protect(blocks) => {
                if blocks.contains(read(region, piece.at)?) {
                    return Ok(None);
                }
            }
            Processor::Replace(rules) => {
                if let Some(rule) = rules.iter().find(|r| r.input.contains(piece.state)) {
                    piece.state = rule.output;
                    piece.loot = rule.loot.clone();
                }
            }
        }
    }
    Ok(Some(piece))
}

fn stamp<R: Region>(
    region: &mut R,
    rng: &mut FeatureRng,
    ground: &Ground,
    template: &Template,
    processors: &[Processor],
    corner: Pos,
    rotation: Rotation,
) -> Result<(), FeatureError> {
    rng.next_int_bounded(1);
    let mut pieces = Vec::with_capacity(template.blocks.len());
    for block in &template.blocks {
        let (dx, dy, dz) = rotation.turn(block.offset);
        let piece = Piece {
            at: (corner.0 + dx, corner.1 + dy, corner.2 + dz),
            state: block.state,
            loot: None,
        };
        pieces.extend(process(region, rng, processors, piece)?);
    }

    let mut placed = Vec::with_capacity(pieces.len());
    let mut locked = BTreeSet::new();
    let mut waiting = Vec::new();
    for piece in pieces {
        let flooded = ground.source.contains(read(region, piece.at)?);
        let state = rotation.turn_state(piece.state);
        if !put(region, piece.at, state)? {
            continue;
        }
        placed.push(piece.at);
        if let Some(table) = piece.loot {
            let (x, y, z) = piece.at;
            let seed = Lcg::from_seed(hash_position(x, y, z)).next_long();
            region.note_entity(piece.at, GeneratedEntity::Loot { table, seed });
        }
        if ground.source.contains(state) {
            locked.insert(piece.at);
        } else if has_property(state, "waterlogged") {
            if flooded {
                drench(region, piece.at)?;
            } else {
                waiting.push(piece.at);
            }
        }
    }
    flood(region, ground, &locked, waiting)?;
    settle(region, &placed)
}

fn drench<R: Region>(region: &mut R, at: Pos) -> Result<(), FeatureError> {
    if let Some(wet) = with_property(read(region, at)?, "waterlogged", "true") {
        put(region, at, wet)?;
    }
    Ok(())
}

fn flood<R: Region>(
    region: &mut R,
    ground: &Ground,
    locked: &BTreeSet<Pos>,
    mut waiting: Vec<Pos>,
) -> Result<(), FeatureError> {
    loop {
        let mut dry = Vec::with_capacity(waiting.len());
        for &at in &waiting {
            let mut reached = ground.source.contains(read(region, at)?);
            for direction in [UP].into_iter().chain(WALLS) {
                if reached {
                    break;
                }
                let beside = step(at, direction);
                reached =
                    !locked.contains(&beside) && ground.source.contains(read(region, beside)?);
            }
            if reached {
                drench(region, at)?;
            } else {
                dry.push(at);
            }
        }
        if dry.len() == waiting.len() {
            return Ok(());
        }
        waiting = dry;
    }
}

#[derive(Clone, Debug)]
pub struct TemplateFeature {
    templates: Vec<(i32, (&'static Template, Vec<Rotation>))>,
    processors: Vec<Processor>,
    ground: &'static Ground,
}

impl TemplateFeature {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let bad = |key: &str| FeatureError::BadField(key.to_string());
        let templates = field(config, "templates")?
            .as_array()
            .ok_or_else(|| bad("templates"))?
            .iter()
            .map(|entry| {
                let weight = field(entry, "weight")?
                    .as_i64()
                    .ok_or_else(|| bad("weight"))?;
                let data = field(entry, "data")?;
                let rotations = match data.get("rotations") {
                    None => (0..ROTATIONS.len()).map(Rotation).collect(),
                    Some(names) => names
                        .as_array()
                        .ok_or_else(|| bad("rotations"))?
                        .iter()
                        .map(|name| {
                            ROTATIONS
                                .iter()
                                .position(|r| name.as_str() == Some(r))
                                .map(Rotation)
                                .ok_or_else(|| bad("rotations"))
                        })
                        .collect::<Result<_, _>>()?,
                };
                Ok((weight as i32, (template(text(data, "id")?)?, rotations)))
            })
            .collect::<Result<_, FeatureError>>()?;
        Ok(Self {
            templates,
            processors: compile_processors(config.get("processors"))?,
            ground: ground()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let pick = weighted_pick(rng, &self.templates);
        let Some((_, (template, rotations))) = self.templates.get(pick) else {
            return Ok(false);
        };
        let turn = rng.next_int_bounded(rotations.len() as i32) as usize;
        let Some(&rotation) = rotations.get(turn) else {
            return Ok(false);
        };
        let (sx, _, sz) = template.size;
        let (dx, _, dz) = rotation.turn((-(sx / 2), 0, -(sz / 2)));
        let corner = (origin.0 + dx, origin.1, origin.2 + dz);
        stamp(
            region,
            rng,
            self.ground,
            template,
            &self.processors,
            corner,
            rotation,
        )?;
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub struct Fossil {
    bones: Vec<&'static Template>,
    overlays: Vec<&'static Template>,
    bone_processors: Vec<Processor>,
    overlay_processors: Vec<Processor>,
    empty_corners: usize,
    ground: &'static Ground,
}

impl Fossil {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let bad = |key: &str| FeatureError::BadField(key.to_string());
        let templates = |key: &str| {
            field(config, key)?
                .as_array()
                .ok_or_else(|| bad(key))?
                .iter()
                .map(|name| template(name.as_str().ok_or_else(|| bad(key))?))
                .collect::<Result<Vec<_>, _>>()
        };
        let bones = templates("fossil_structures")?;
        let overlays = templates("overlay_structures")?;
        if bones.is_empty() || bones.len() != overlays.len() {
            return Err(bad("overlay_structures"));
        }
        Ok(Self {
            bones,
            overlays,
            bone_processors: compile_processors(Some(field(config, "fossil_processors")?))?,
            overlay_processors: compile_processors(Some(field(config, "overlay_processors")?))?,
            empty_corners: field(config, "max_empty_corners_allowed")?
                .as_u64()
                .ok_or_else(|| bad("max_empty_corners_allowed"))?
                as usize,
            ground: ground()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let rotation = Rotation(rng.next_int_bounded(ROTATIONS.len() as i32) as usize);
        let pick = rng.next_int_bounded(self.bones.len() as i32) as usize;
        let (sx, sy, sz) = self.bones[pick].size;
        let (width, depth) = if rotation.0 % 2 == 1 {
            (sz, sx)
        } else {
            (sx, sz)
        };
        let (x0, z0) = (origin.0 - width / 2, origin.2 - depth / 2);
        let mut surface = origin.1;
        for x in x0..x0 + width {
            for z in z0..z0 + depth {
                surface = surface.min(region.read_heightmap(Heightmap::OceanFloorWg, x, z)?);
            }
        }
        let y0 = (surface - FOSSIL_DEPTH - rng.next_int_bounded(10)).max(FOSSIL_LOWEST);

        let mut empty = 0;
        for x in [x0, x0 + width - 1] {
            for y in [y0, y0 + sy - 1] {
                for z in [z0, z0 + depth - 1] {
                    empty += usize::from(self.ground.hollow.contains(read(region, (x, y, z))?));
                }
            }
        }
        if empty > self.empty_corners {
            return Ok(false);
        }
        let corner = match rotation.0 {
            1 => (x0 + sz - 1, y0, z0),
            2 => (x0 + sx - 1, y0, z0 + sz - 1),
            3 => (x0, y0, z0 + sx - 1),
            _ => (x0, y0, z0),
        };
        for (template, processors) in [
            (self.bones[pick], &self.bone_processors),
            (self.overlays[pick], &self.overlay_processors),
        ] {
            stamp(
                region,
                rng,
                self.ground,
                template,
                processors,
                corner,
                rotation,
            )?;
        }
        Ok(true)
    }
}
