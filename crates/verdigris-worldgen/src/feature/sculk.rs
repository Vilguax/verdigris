use std::sync::OnceLock;

use serde_json::Value;

use crate::feature::error::FeatureError;
use crate::feature::features::int_of;
use crate::feature::ground::{Ground, ground, put, state_named};
use crate::feature::lichen::{
    FaceBlock, STEPS, UP, has_face, holding_states, opposite, read, step,
};
use crate::feature::palette::{DIRECTIONS, physics_of_state, state_count};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};

const SIDES: usize = STEPS.len();
const EVERY_FACE: u8 = (1 << SIDES) - 1;
const MOST_CHARGES: i32 = 32;
const FARTHEST: i32 = 144;
const GROWTH_COST: i32 = 50;
const GROWTH_NEIGHBORS: usize = 2;
const QUIET_AREA: f32 = 529.0;

#[derive(Debug)]
struct Blocks {
    sculk: u32,
    vein: FaceBlock,
    vein_faces: Vec<u8>,
    family: StateSet,
    grown: StateSet,
    unveinable: StateSet,
    veinable: StateSet,
    convertible: StateSet,
    stopping: StateSet,
    cubes: StateSet,
    sensor: u32,
    shrieker: u32,
    air: u32,
    water: u32,
    bare_vein: u32,
    moves: Vec<Pos>,
    ground: &'static Ground,
}

impl Blocks {
    fn build() -> Result<Self, FeatureError> {
        let ground = ground()?;
        let vein = FaceBlock::of("sculk_vein")?;
        let family = StateSet::blocks(&["sculk", "sculk_vein"])?;
        let still_or_none = StateSet::of(|s| physics_of_state(s).fluid == 0).or(&ground.source);
        let faces = |s: u32| {
            (0..SIDES)
                .filter(|face| has_face(s, *face))
                .fold(0, |mask, face| mask | 1 << face)
        };
        let vein_faces = (0..state_count() as u32)
            .map(|s| if vein.own.contains(s) { faces(s) } else { 0 })
            .collect();
        let veinable = StateSet::of(|s| {
            let physics = physics_of_state(s);
            (physics.is_replaceable() || physics.is_air() || vein.own.contains(s))
                && still_or_none.contains(s)
        })
        .without(&StateSet::blocks(&["fire", "soul_fire"])?);
        let shrieker = state_named("sculk_shrieker")?;
        Ok(Self {
            sculk: state_named("sculk")?,
            vein_faces,
            veinable,
            vein,
            family,
            grown: StateSet::blocks(&["sculk_sensor", "sculk_shrieker"])?,
            unveinable: StateSet::blocks(&["sculk", "sculk_catalyst", "moving_piston"])?,
            convertible: StateSet::blocks(&["#sculk_replaceable_world_gen"])?,
            stopping: StateSet::blocks(&["#sculk_replaceable"])?,
            cubes: StateSet::of(|s| physics_of_state(s).is_full_block()),
            sensor: state_named("sculk_sensor")?,
            shrieker: with_property(shrieker, "can_summon", "true").unwrap_or(shrieker),
            air: state_named("air")?,
            water: state_named("water")?,
            bare_vein: state_named("sculk_vein")?,
            moves: moves(),
            ground,
        })
    }

    fn embedded() -> Result<&'static Self, FeatureError> {
        static B: OnceLock<Result<Blocks, FeatureError>> = OnceLock::new();
        B.get_or_init(Self::build).as_ref().map_err(Clone::clone)
    }

    fn faces(&self, state: u32) -> u8 {
        self.vein_faces.get(state as usize).copied().unwrap_or(0)
    }

    fn is_vein(&self, state: u32) -> bool {
        self.vein.own.contains(state)
    }

    fn is_source(&self, state: u32) -> bool {
        self.ground.water.contains(state) && self.ground.source.contains(state)
    }
}

fn moves() -> Vec<Pos> {
    let mut out = Vec::new();
    for z in -1i32..=1 {
        for y in -1i32..=1 {
            for x in -1i32..=1 {
                if (1..=2).contains(&(x.abs() + y.abs() + z.abs())) {
                    out.push((x, y, z));
                }
            }
        }
    }
    out
}

fn sturdy(state: u32, direction: usize) -> bool {
    physics_of_state(state).sturdy_full(DIRECTIONS[direction])
}

fn directions_of(faces: u8) -> impl Iterator<Item = usize> {
    (0..SIDES).filter(move |face| faces >> face & 1 != 0)
}

struct Charge {
    at: Pos,
    amount: i32,
    endurance: i32,
    delay: i32,
    faces: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct SculkPatch {
    charges: i32,
    amount: i32,
    attempts: i32,
    spread_rounds: i32,
    growth_rounds: i32,
    blocks: &'static Blocks,
}

struct Spread<'a, R: Region> {
    region: &'a mut R,
    rng: &'a mut FeatureRng,
    blocks: &'static Blocks,
    origin: Pos,
}

impl SculkPatch {
    pub fn compile(config: &Value) -> Result<Self, FeatureError> {
        let fields = config
            .as_object()
            .ok_or_else(|| FeatureError::BadField("sculk_patch".to_string()))?;
        Ok(Self {
            charges: int_of(fields, "charge_count")?,
            amount: int_of(fields, "amount_per_charge")?,
            attempts: int_of(fields, "spread_attempts")?,
            spread_rounds: int_of(fields, "spread_rounds")?,
            growth_rounds: int_of(fields, "growth_rounds")?,
            blocks: Blocks::embedded()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        if !self.takes_root(region, origin)? {
            return Ok(false);
        }
        let mut spread = Spread {
            region,
            rng,
            blocks: self.blocks,
            origin,
        };
        for round in 0..self.spread_rounds + self.growth_rounds {
            let mut charges: Vec<Charge> = (0..self.charges.min(MOST_CHARGES))
                .map(|_| Charge {
                    at: origin,
                    amount: self.amount,
                    endurance: 1,
                    delay: 0,
                    faces: None,
                })
                .collect();
            for _ in 0..self.attempts {
                for charge in &mut charges {
                    spread.advance(charge, round < self.spread_rounds)?;
                }
                charges.retain(|charge| charge.amount > 0);
            }
        }
        Ok(true)
    }

    fn takes_root<R: Region>(&self, region: &R, origin: Pos) -> Result<bool, FeatureError> {
        let here = read(region, origin)?;
        if self.blocks.family.contains(here) {
            return Ok(true);
        }
        if !self.blocks.ground.air.contains(here) && !self.blocks.is_source(here) {
            return Ok(false);
        }
        for direction in 0..SIDES {
            if self
                .blocks
                .cubes
                .contains(read(region, step(origin, direction))?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl<R: Region> Spread<'_, R> {
    fn read(&self, at: Pos) -> Result<u32, FeatureError> {
        read(self.region, at)
    }

    fn put(&mut self, at: Pos, state: u32) -> Result<bool, FeatureError> {
        put(self.region, at, state)
    }

    fn wet(&self, at: Pos) -> Result<bool, FeatureError> {
        Ok(self.blocks.ground.wet.contains(self.read(at)?))
    }

    fn vein_state(
        &self,
        from: Pos,
        at: Pos,
        face: usize,
        diagonal: bool,
    ) -> Result<Option<u32>, FeatureError> {
        let support = self.read(step(at, face))?;
        if self.blocks.unveinable.contains(support) {
            return Ok(None);
        }
        if diagonal && sturdy(self.read(step(from, opposite(face)))?, face) {
            return Ok(None);
        }
        let old = self.read(at)?;
        if !self.blocks.veinable.contains(old) {
            return Ok(None);
        }
        self.blocks.vein.with_face(self.region, old, at, face)
    }

    fn propagate(&mut self, at: Pos, state: u32, in_place: bool) -> Result<bool, FeatureError> {
        let own = self.blocks.faces(state);
        let (from, towards) = if self.blocks.is_vein(state) {
            (own, EVERY_FACE & !own)
        } else {
            (EVERY_FACE, EVERY_FACE)
        };
        let mut any = false;
        for face in directions_of(from) {
            for side in directions_of(towards) {
                if side / 2 == face / 2 {
                    continue;
                }
                let beside = step(at, side);
                let candidates = [
                    (at, side, false),
                    (beside, face, false),
                    (step(beside, face), opposite(side), true),
                ];
                let tried = if in_place { 1 } else { candidates.len() };
                for &(target, on, diagonal) in &candidates[..tried] {
                    if let Some(vein) = self.vein_state(at, target, on, diagonal)? {
                        any |= self.put(target, vein)?;
                        break;
                    }
                }
            }
        }
        Ok(any)
    }

    fn purge(&mut self, at: Pos, state: u32) -> Result<(), FeatureError> {
        if !self.blocks.is_vein(state) {
            return Ok(());
        }
        let mut left = state;
        let mut faces = self.blocks.faces(state);
        for face in directions_of(faces) {
            if self.read(step(at, face))? == self.blocks.sculk {
                left = with_property(left, DIRECTIONS[face], "false").unwrap_or(left);
                faces &= !(1 << face);
            }
        }
        if faces == 0 {
            left = if self.wet(at)? {
                self.blocks.water
            } else {
                self.blocks.air
            };
        }
        self.put(at, left)?;
        Ok(())
    }

    fn regrow(&mut self, at: Pos, state: u32, faces: u8) -> Result<bool, FeatureError> {
        let ground = self.blocks.ground;
        if !ground.air.contains(state) && !ground.source.contains(state) {
            return Ok(false);
        }
        let mut vein = self.blocks.bare_vein;
        for face in directions_of(faces) {
            if holding_states()[face].contains(self.read(step(at, face))?) {
                vein = with_property(vein, DIRECTIONS[face], "true").unwrap_or(vein);
            }
        }
        if vein == self.blocks.bare_vein {
            return Ok(false);
        }
        if self.wet(at)? {
            vein = with_property(vein, "waterlogged", "true").unwrap_or(vein);
        }
        self.put(at, vein)
    }

    fn advance(&mut self, charge: &mut Charge, spreading: bool) -> Result<(), FeatureError> {
        if charge.amount <= 0 {
            return Ok(());
        }
        if charge.delay > 0 {
            charge.delay -= 1;
            return Ok(());
        }
        let at = charge.at;
        let mut state = self.read(at)?;
        if spreading {
            let grew = match charge.faces {
                _ if self.blocks.family.contains(state) => self.propagate(at, state, false)?,
                None => self.propagate(at, state, true)?,
                Some(0) => self.propagate(at, state, false)?,
                Some(faces) => self.regrow(at, state, faces)?,
            };
            if grew && state != self.blocks.sculk {
                state = self.read(at)?;
            }
        }
        charge.amount = if state == self.blocks.sculk {
            self.feed_sculk(at, charge.amount)?
        } else if self.blocks.is_vein(state) {
            self.feed_vein(at, charge.amount, spreading)?
        } else if charge.endurance > 0 {
            charge.amount
        } else {
            0
        };
        if charge.amount <= 0 {
            return self.purge(at, state);
        }
        let next = self.next_place(at)?;
        self.purge(at, state)?;
        let Some(next) = next else {
            charge.amount = 0;
            return Ok(());
        };
        charge.at = next;
        charge.faces = Some(self.blocks.faces(self.read(next)?));
        charge.endurance = if self.blocks.family.contains(state) {
            1
        } else {
            (charge.endurance - 1).max(0)
        };
        charge.delay = 1;
        Ok(())
    }

    fn feed_sculk(&mut self, at: Pos, amount: i32) -> Result<i32, FeatureError> {
        if self.rng.next_int_bounded(5) != 0 {
            return Ok(amount);
        }
        if at != self.origin && self.has_room_above(at)? {
            if self.rng.next_int_bounded(GROWTH_COST) < amount {
                let above = step(at, UP);
                let grown = if self.rng.next_int_bounded(11) == 0 {
                    self.blocks.shrieker
                } else {
                    self.blocks.sensor
                };
                let wet = if self.wet(above)? { "true" } else { "false" };
                let state = with_property(grown, "waterlogged", wet).unwrap_or(grown);
                self.put(above, state)?;
            }
            return Ok((amount - GROWTH_COST).max(0));
        }
        if self.rng.next_int_bounded(10) != 0 {
            return Ok(amount);
        }
        if at == self.origin {
            return Ok(amount - 1);
        }
        let (dx, dy, dz) = (
            at.0 - self.origin.0,
            at.1 - self.origin.1,
            at.2 - self.origin.2,
        );
        let away = f64::from(dx * dx + dy * dy + dz * dz).sqrt() as f32 - 1.0;
        let share = (away * away / QUIET_AREA).min(1.0);
        Ok(amount - ((amount as f32 * share * 0.5) as i32).max(1))
    }

    fn has_room_above(&self, (x, y, z): Pos) -> Result<bool, FeatureError> {
        let above = self.read((x, y + 1, z))?;
        if !self.blocks.ground.air.contains(above) && !self.blocks.is_source(above) {
            return Ok(false);
        }
        let mut grown = 0;
        for dx in -4..=4 {
            for dy in 0..=2 {
                for dz in -4..=4 {
                    let there = self.read((x + dx, y + dy, z + dz))?;
                    grown += usize::from(self.blocks.grown.contains(there));
                }
            }
        }
        Ok(grown <= GROWTH_NEIGHBORS)
    }

    fn feed_vein(&mut self, at: Pos, amount: i32, spreading: bool) -> Result<i32, FeatureError> {
        if spreading && self.convert(at)? {
            return Ok(amount - 1);
        }
        Ok(if self.rng.next_int_bounded(5) == 0 {
            amount / 2
        } else {
            amount
        })
    }

    fn convert(&mut self, at: Pos) -> Result<bool, FeatureError> {
        let faces = self.blocks.faces(self.read(at)?);
        let mut order = [0, 1, 2, 3, 4, 5];
        self.rng.shuffle(&mut order);
        for direction in order {
            let target = step(at, direction);
            if faces >> direction & 1 == 0 || !self.blocks.convertible.contains(self.read(target)?)
            {
                continue;
            }
            self.put(target, self.blocks.sculk)?;
            self.propagate(target, self.blocks.sculk, false)?;
            for side in (0..SIDES).filter(|side| *side != opposite(direction)) {
                let beside = step(target, side);
                let state = self.read(beside)?;
                self.purge(beside, state)?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn next_place(&mut self, at: Pos) -> Result<Option<Pos>, FeatureError> {
        let mut moves = self.blocks.moves.clone();
        self.rng.shuffle(&mut moves);
        let mut found = None;
        for (x, y, z) in moves {
            let next = (at.0 + x, at.1 + y, at.2 + z);
            let (dx, dz) = (next.0 - self.origin.0, next.2 - self.origin.2);
            if dx * dx + dz * dz > FARTHEST {
                continue;
            }
            let there = self.read(next)?;
            if !self.blocks.family.contains(there) || self.is_walled(at, (x, y, z))? {
                continue;
            }
            found = Some(next);
            for face in directions_of(self.blocks.faces(there)) {
                if self.blocks.stopping.contains(self.read(step(next, face))?) {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }

    fn is_walled(&self, at: Pos, (x, y, z): Pos) -> Result<bool, FeatureError> {
        if x.abs() + y.abs() + z.abs() < 2 {
            return Ok(false);
        }
        for (direction, (sx, sy, sz)) in STEPS.iter().enumerate() {
            if x * sx + y * sy + z * sz > 0
                && !sturdy(self.read(step(at, direction))?, opposite(direction))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
