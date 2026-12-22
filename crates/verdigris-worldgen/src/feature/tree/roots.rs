use serde_json::Value;

use crate::feature::directions::{Direction, above, below, walk};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::features::{NamedProviders, StateProvider, float_of, int_of};
use crate::feature::lakes::{block_set, field};
use crate::feature::numbers::IntProvider;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::states::StateSet;
use crate::feature::tree::growth::{Growth, soaked};
use crate::feature::tree::kinds::Kinds;
use crate::feature::tree::object_of;

const SKEW_BAND: i32 = 3;

#[derive(Clone, Debug)]
pub(crate) struct RootPlacer {
    pub(crate) trunk_offset_y: IntProvider,
    root: StateProvider,
    above_root: Option<(StateProvider, f32)>,
    free: StateSet,
    muddy_in: StateSet,
    muddy_root: StateProvider,
    max_width: i32,
    max_length: i32,
    skew_chance: f32,
}

impl RootPlacer {
    pub(crate) fn compile(config: &Value, named: &NamedProviders) -> Result<Self, FeatureError> {
        let ty = field(config, "type")?.as_str().map(strip_ns);
        if ty != Some("mangrove_root_placer") {
            return Err(FeatureError::UnknownType {
                namespace: "root_placer".to_string(),
                name: ty.unwrap_or_default().to_string(),
            });
        }
        let provider = |of: &Value, key: &str| StateProvider::compile_named(field(of, key)?, named);
        let mangrove = field(config, "mangrove_root_placement")?;
        let numbers = object_of(mangrove, "mangrove_root_placement")?;
        let above_root = match config.get("above_root_placement") {
            Some(above) => {
                let fields = object_of(above, "above_root_placement")?;
                Some((
                    provider(above, "above_root_provider")?,
                    float_of(fields, "above_root_placement_chance")?,
                ))
            }
            None => None,
        };
        Ok(Self {
            trunk_offset_y: IntProvider::parse(field(config, "trunk_offset_y")?)?,
            root: provider(config, "root_provider")?,
            above_root,
            free: block_set(field(mangrove, "can_grow_through")?)?.or(&Kinds::get()?.free),
            muddy_in: block_set(field(mangrove, "muddy_roots_in")?)?,
            muddy_root: provider(mangrove, "muddy_roots_provider")?,
            max_width: int_of(numbers, "max_root_width")?,
            max_length: int_of(numbers, "max_root_length")?,
            skew_chance: float_of(numbers, "random_skew_chance")?,
        })
    }

    pub(crate) fn grow<R: Region>(
        &self,
        g: &mut Growth<R>,
        origin: Pos,
        foot: Pos,
    ) -> Result<bool, FeatureError> {
        for y in origin.1..foot.1 {
            if !g.holds(&self.free, (origin.0, y, origin.2))? {
                return Ok(false);
            }
        }
        let mut roots = vec![below(foot)];
        for side in Direction::HORIZONTAL {
            let start = side.from(foot);
            let mut found = Vec::new();
            if !self.push(g, start, side, foot, &mut found, 0)? {
                return Ok(false);
            }
            roots.append(&mut found);
            roots.push(start);
        }
        for pos in roots {
            self.place(g, pos)?;
        }
        Ok(true)
    }

    fn push<R: Region>(
        &self,
        g: &mut Growth<R>,
        from: Pos,
        side: Direction,
        foot: Pos,
        found: &mut Vec<Pos>,
        depth: i32,
    ) -> Result<bool, FeatureError> {
        if depth == self.max_length || found.len() > self.max_length as usize {
            return Ok(false);
        }
        for next in self.candidates(g, from, side, foot).into_iter().flatten() {
            if g.holds(&self.free, next)? {
                found.push(next);
                if !self.push(g, next, side, foot, found, depth + 1)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn candidates<R: Region>(
        &self,
        g: &mut Growth<R>,
        from: Pos,
        side: Direction,
        foot: Pos,
    ) -> [Option<Pos>; 2] {
        let down = below(from);
        let out = side.from(from);
        let width = walk(from, foot);
        if width > self.max_width {
            [Some(down), None]
        } else if width > self.max_width - SKEW_BAND {
            let skewed = g.chance(self.skew_chance);
            [Some(down), skewed.then(|| below(out))]
        } else if g.chance(self.skew_chance) {
            [Some(down), None]
        } else if g.rng.next_boolean() {
            [Some(out), None]
        } else {
            [Some(down), None]
        }
    }

    fn place<R: Region>(&self, g: &mut Growth<R>, pos: Pos) -> Result<(), FeatureError> {
        let here = g.read(pos)?;
        let wet = g.kinds.wet.contains(here);
        if self.muddy_in.contains(here) {
            let state = g.state(&self.muddy_root, pos)?;
            g.roots.insert(pos);
            return g.put(pos, soaked(state, wet));
        }
        if !self.free.contains(here) {
            return Ok(());
        }
        let state = g.state(&self.root, pos)?;
        g.put(pos, soaked(state, wet))?;
        g.roots.insert(pos);
        if let Some((provider, chance)) = &self.above_root {
            let top = above(pos);
            if g.chance(*chance) && g.is_air(top)? {
                let wet = g.holds(&g.kinds.wet, top)?;
                let state = g.state(provider, top)?;
                g.put(top, soaked(state, wet))?;
                g.roots.insert(top);
            }
        }
        Ok(())
    }
}
