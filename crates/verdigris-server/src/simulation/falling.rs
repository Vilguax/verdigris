use std::sync::OnceLock;

use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::damage::{FALLING_ANVIL, FALLING_STALACTITE};
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{
    FluidState, block_has_tag, fluid_state, is_face_sturdy, is_replaceable,
};
use verdigris_protocol::{
    AIR_STATE, BlockPos, ItemStack, WORLD_MAX_Y, WORLD_MIN_Y, block_id_of_name,
    block_item_of_state, block_of_state, blocks_data, default_state_of_name, is_air,
    is_liquid_block, property_of, with_property,
};

use super::bodies::{Arrival, Fate, Nature, at_rest, glide, middle_of, slowed};
use super::level::{Crush, Effect, Level, PLACE, beside};
use crate::item_physics::{Body, cell};
use crate::presence::unit;
use crate::rules::Rule;

const FALL_DELAY: i64 = 2;
const EGG_DELAY: i64 = 5;
const SNAP_DELAY: i64 = 1;
const PATIENCE: i32 = 600;
const SHORT_PATIENCE: i32 = 100;
const HARDEST_BLOW: i32 = 40;
const ANVIL_WEIGHT: f32 = 2.0;
const LIGHTEST_SPIKE: i32 = 6;

const BREAK_EVENT: i32 = 2001;
const ANVIL_BROKEN: i32 = 1029;
const ANVIL_LANDED: i32 = 1031;
const SPIKE_BROKEN: i32 = 1045;

const ASIDE: [Direction; 5] = [
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Weight {
    #[default]
    Held,
    Sand,
    Powder,
    Brittle,
    Anvil,
    Egg,
    Spike,
}

fn weights() -> &'static [Weight] {
    static WEIGHTS: OnceLock<Vec<Weight>> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        let mut weights = vec![Weight::Held; blocks_data().blocks.len()];
        for block in &blocks_data().blocks {
            let weight = match block.name.trim_start_matches("minecraft:") {
                "sand" | "red_sand" | "gravel" => Weight::Sand,
                "suspicious_sand" | "suspicious_gravel" => Weight::Brittle,
                "dragon_egg" => Weight::Egg,
                "pointed_dripstone" | "sulfur_spike" => Weight::Spike,
                _ if block_has_tag(block.id, "minecraft:concrete_powders") => Weight::Powder,
                _ if block_has_tag(block.id, "minecraft:anvil") => Weight::Anvil,
                _ => Weight::Held,
            };
            weights[block.id as usize] = weight;
        }
        weights
    })
}

fn weight(state: u16) -> Weight {
    let block = block_of_state(i32::from(state)) as usize;
    weights().get(block).copied().unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Harm {
    kind: i32,
    per_block: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FallingBlock {
    pub(crate) state: u16,
    pub(crate) from: BlockPos,
    age: i32,
    crumbles: bool,
    harm: Option<Harm>,
}

fn is_free(state: u16) -> bool {
    let state = i32::from(state);
    is_air(state) || is_liquid_block(state) || is_replaceable(state)
}

fn gives_way(state: u16) -> bool {
    let layers = property_of(i32::from(state), "layers");
    is_free(state) && layers.is_none_or(|layers| layers == "1")
}

fn is_water(state: u16) -> bool {
    fluid_state(i32::from(state)).is_some_and(|fluid| fluid.kind == FluidKind::Water)
}

fn dry(state: u16) -> u16 {
    with_property(i32::from(state), "waterlogged", "false").map_or(state, |dry| dry as u16)
}

fn hardened(
    level: &mut Level<'_>,
    pos: BlockPos,
    state: u16,
    replaced: Option<u16>,
) -> Option<u16> {
    if weight(state) != Weight::Powder {
        return None;
    }
    let soaked = replaced.is_some_and(is_water)
        || ASIDE.into_iter().any(|side| {
            let near = level.state(beside(pos, side));
            is_water(near) && !is_face_sturdy(i32::from(near), side.opposite())
        });
    let name = blocks_data()
        .blocks
        .iter()
        .find(|block| block.id == block_of_state(i32::from(state)))
        .and_then(|block| block.name.strip_suffix("_powder"));
    soaked
        .then(|| default_state_of_name(name?))
        .flatten()
        .map(|solid| solid as u16)
}

fn points_down(state: u16) -> bool {
    property_of(i32::from(state), "vertical_direction") == Some("down")
}

fn same_spike(state: u16, other: u16) -> bool {
    block_of_state(i32::from(state)) == block_of_state(i32::from(other))
        && points_down(state) == points_down(other)
}

fn is_tip(state: u16) -> bool {
    matches!(
        property_of(i32::from(state), "thickness"),
        Some("tip" | "tip_merge")
    )
}

fn hangs(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    let base = if points_down(state) {
        Direction::Up
    } else {
        Direction::Down
    };
    let holder = level.state(beside(pos, base));
    same_spike(state, holder) || is_face_sturdy(i32::from(holder), base.opposite())
}

fn stays(level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
    weight(state) != Weight::Spike || hangs(level, pos, state)
}

fn schedule(level: &mut Level<'_>, pos: BlockPos, state: u16, delay: i64) {
    let block = block_of_state(i32::from(state)) as u16;
    level.schedule_block(pos, block, delay, 0);
}

fn plan_fall(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    match weight(state) {
        Weight::Held | Weight::Spike => {}
        Weight::Egg => schedule(level, pos, state, EGG_DELAY),
        _ => schedule(level, pos, state, FALL_DELAY),
    }
}

pub(super) fn placed(level: &mut Level<'_>, pos: BlockPos, before: u16, state: u16) {
    if let Some(solid) = hardened(level, pos, state, Some(before)) {
        level.set_block(pos, solid, PLACE);
    } else {
        plan_fall(level, pos, state);
    }
}

pub(super) fn reshaped(level: &mut Level<'_>, pos: BlockPos, state: u16, side: Direction) -> u16 {
    match weight(state) {
        Weight::Held => {}
        Weight::Spike => {
            let down = points_down(state);
            let base = if down { Direction::Up } else { Direction::Down };
            if side == base && !hangs(level, pos, state) {
                let delay = if down { FALL_DELAY } else { SNAP_DELAY };
                schedule(level, pos, state, delay);
            }
        }
        _ => {
            if let Some(solid) = hardened(level, pos, state, None) {
                return solid;
            }
            plan_fall(level, pos, state);
        }
    }
    state
}

pub(super) fn tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    match weight(state) {
        Weight::Held => {}
        Weight::Spike if hangs(level, pos, state) => {}
        Weight::Spike if points_down(state) => drop_spikes(level, pos),
        Weight::Spike => level.destroy(pos),
        weight => {
            let below = level.state(beside(pos, Direction::Down));
            if is_free(below) && pos.y >= WORLD_MIN_Y {
                let harm = (weight == Weight::Anvil).then_some(Harm {
                    kind: FALLING_ANVIL,
                    per_block: ANVIL_WEIGHT,
                });
                release(level, pos, state, harm);
            }
        }
    }
}

fn drop_spikes(level: &mut Level<'_>, top: BlockPos) {
    let mut pos = top;
    loop {
        let state = level.state(pos);
        if weight(state) != Weight::Spike || !points_down(state) {
            return;
        }
        let tip = is_tip(state);
        let harm = tip.then_some(Harm {
            kind: FALLING_STALACTITE,
            per_block: LIGHTEST_SPIKE.max(1 + top.y - pos.y) as f32,
        });
        release(level, pos, state, harm);
        if tip {
            return;
        }
        pos = beside(pos, Direction::Down);
    }
}

fn release(level: &mut Level<'_>, pos: BlockPos, state: u16, harm: Option<Harm>) {
    level.arrivals.push(Arrival {
        nature: Nature::Block(FallingBlock {
            state: dry(state),
            from: pos,
            age: 0,
            crumbles: weight(state) == Weight::Brittle,
            harm,
        }),
        pos: middle_of(pos),
        velocity: [0.0; 3],
    });
    let left = fluid_state(i32::from(state)).map_or(AIR_STATE, FluidState::block_state);
    level.set_block(pos, left, PLACE);
}

fn block_at(pos: [f64; 3]) -> BlockPos {
    let [x, y, z] = pos.map(cell);
    BlockPos { x, y, z }
}

fn first_source(level: &mut Level<'_>, from: [f64; 3], to: [f64; 3]) -> Option<BlockPos> {
    let (start, end) = (block_at(from), block_at(to));
    (end.y..=start.y)
        .rev()
        .map(|y| BlockPos { y, ..end })
        .find(|&pos| {
            let fluid = level.fluid_of(pos, FluidKind::Water);
            let deep = level.fluid_of(beside(pos, Direction::Up), FluidKind::Water);
            fluid.is_some_and(|fluid| {
                let height = if deep.is_some() {
                    1.0
                } else {
                    fluid.own_height()
                };
                fluid.source && to[1] < f64::from(pos.y) + f64::from(height)
            })
        })
}

impl FallingBlock {
    fn item(&self) -> ItemStack {
        block_item_of_state(i32::from(self.state))
            .map_or(ItemStack::Empty, |item| ItemStack::new(item, 1))
    }

    fn let_go(&self, level: &mut Level<'_>, at: [f64; 3]) -> Fate {
        let stack = self.item();
        if stack != ItemStack::Empty && level.allows(Rule::EntityDrops) {
            level.effects.push(Effect::Drop { at, stack });
        }
        Fate::Gone
    }

    fn shatter(&self, level: &mut Level<'_>, pos: BlockPos) {
        match weight(self.state) {
            Weight::Brittle => level.level_event(BREAK_EVENT, pos, i32::from(self.state)),
            Weight::Anvil => level.level_event(ANVIL_BROKEN, pos, 0),
            Weight::Spike => level.level_event(SPIKE_BROKEN, pos, 0),
            _ => {}
        }
    }

    fn strike(&mut self, level: &mut Level<'_>, body: &Body, id: i32, luck: &mut u64) {
        let Some(harm) = self.harm else {
            return;
        };
        let blocks = (body.fallen - 1.0).ceil() as i32;
        if blocks < 0 {
            return;
        }
        let amount = ((blocks as f32 * harm.per_block).floor() as i32).min(HARDEST_BLOW);
        if amount <= 0 {
            return;
        }
        level.effects.push(Effect::Crush(Crush {
            by: id,
            kind: harm.kind,
            amount: amount as f32,
            area: body.bounds(),
        }));
        let wears = weight(self.state) == Weight::Anvil;
        if wears && (unit(luck) as f32) < 0.05f32 + blocks as f32 * 0.05f32 {
            match worn(self.state) {
                Some(state) => self.state = state,
                None => self.crumbles = true,
            }
        }
    }

    pub(super) fn tick(
        &mut self,
        level: &mut Level<'_>,
        body: &mut Body,
        id: i32,
        luck: &mut u64,
    ) -> Fate {
        self.age += 1;
        let from = body.pos;
        glide(level, body);
        if body.on_ground && body.fallen > 0.0 {
            self.strike(level, body, id, luck);
        }

        let mut pos = block_at(body.pos);
        let powder = weight(self.state) == Weight::Powder;
        let mut soaked = powder && is_water(level.state(pos));
        let speed: f64 = body.velocity.iter().map(|part| part * part).sum();
        if powder
            && speed > 1.0
            && let Some(source) = first_source(level, from, body.pos)
        {
            pos = source;
            soaked = true;
        }
        if !body.on_ground && !soaked {
            let lost = pos.y <= WORLD_MIN_Y || pos.y > WORLD_MAX_Y;
            if self.age > PATIENCE || self.age > SHORT_PATIENCE && lost {
                return self.let_go(level, body.pos);
            }
            body.velocity = slowed(body.velocity);
            return Fate::Moving;
        }
        body.velocity = at_rest(body.velocity);
        let there = level.state(pos);
        if Some(block_of_state(i32::from(there))) == moving_piston() {
            body.velocity = slowed(body.velocity);
            return Fate::Moving;
        }
        if self.crumbles {
            self.shatter(level, pos);
            return Fate::Gone;
        }
        let floating = !soaked && is_free(level.state(beside(pos, Direction::Down)));
        if !gives_way(there) || floating || !stays(level, pos, self.state) {
            self.shatter(level, pos);
            return self.let_go(level, body.pos);
        }
        let filled = fluid_state(i32::from(there)) == Some(FluidState::source(FluidKind::Water));
        let state = with_property(i32::from(self.state), "waterlogged", "true")
            .filter(|_| filled)
            .map_or(self.state, |wet| wet as u16);
        if !level.set_block(pos, state, PLACE) {
            return self.let_go(level, body.pos);
        }
        if weight(state) == Weight::Anvil {
            level.level_event(ANVIL_LANDED, pos, 0);
        }
        Fate::Settled {
            pos,
            state: level.state(pos),
        }
    }
}

fn moving_piston() -> Option<i32> {
    static PISTON: OnceLock<Option<i32>> = OnceLock::new();
    *PISTON.get_or_init(|| block_id_of_name("minecraft:moving_piston"))
}

fn worn(anvil: u16) -> Option<u16> {
    let anvil = i32::from(anvil);
    let whole = block_id_of_name("minecraft:anvil");
    let next = if Some(block_of_state(anvil)) == whole {
        "minecraft:chipped_anvil"
    } else if Some(block_of_state(anvil)) == block_id_of_name("minecraft:chipped_anvil") {
        "minecraft:damaged_anvil"
    } else {
        return None;
    };
    let facing = property_of(anvil, "facing")?;
    with_property(default_state_of_name(next)?, "facing", facing).map(|state| state as u16)
}
