use std::sync::OnceLock;

use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{
    block_has_tag, fire_odds, is_face_sturdy, is_ignited_by_lava,
};
use verdigris_protocol::{
    AIR_STATE, BlockPos, block_id_of_name, block_of_state, block_states_of_name,
    default_state_of_name, is_air, property_of, state_with, with_property,
};

use super::conditions::{is_humid, rains_around, rains_at};
use super::level::{Level, NEIGHBOR_ORDER, PLACE, beside};
use super::tnt;

const EXTINGUISH_EVENT: i32 = 1009;
const OLDEST: i32 = 15;
const AGING: u16 = 256 | 4;
const HUMID_MALUS: i32 = 50;

const SIDES: [(Direction, &str); 5] = [
    (Direction::North, "north"),
    (Direction::East, "east"),
    (Direction::South, "south"),
    (Direction::West, "west"),
    (Direction::Up, "up"),
];
const BURNING_ORDER: [(Direction, i32); 6] = [
    (Direction::East, 300),
    (Direction::West, 300),
    (Direction::Down, 250),
    (Direction::Up, 250),
    (Direction::North, 300),
    (Direction::South, 300),
];

struct Blocks {
    fire: i32,
    soul_fire: i32,
    soul_flame: u16,
    first: u16,
    ages: Vec<u8>,
    flames: Vec<[u16; 32]>,
}

fn blocks() -> &'static Blocks {
    static BLOCKS: OnceLock<Blocks> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let id =
            |name: &str| block_id_of_name(name).unwrap_or_else(|| panic!("bloc absent {name}"));
        let fire = id("minecraft:fire");
        let states = block_states_of_name("minecraft:fire").unwrap_or_default();
        let age = |state| property_of(state, "age").and_then(|age| age.parse().ok());
        let flame = |age: i32, sides: usize| {
            let age = age.to_string();
            let mut properties = vec![("age", age.as_str())];
            for (index, (_, name)) in SIDES.into_iter().enumerate() {
                let lit = sides & 1 << index != 0;
                properties.push((name, if lit { "true" } else { "false" }));
            }
            state_with(fire, &properties).unwrap_or_else(|| panic!("feu sans {properties:?}"))
                as u16
        };
        Blocks {
            fire,
            soul_fire: id("minecraft:soul_fire"),
            soul_flame: default_state_of_name("minecraft:soul_fire").unwrap_or_default() as u16,
            first: states.start as u16,
            ages: states.map(|state| age(state).unwrap_or(0)).collect(),
            flames: (0..=OLDEST)
                .map(|age| std::array::from_fn(|sides| flame(age, sides)))
                .collect(),
        }
    })
}

fn is_plain(state: u16) -> bool {
    block_of_state(i32::from(state)) == blocks().fire
}

pub(crate) fn is_fire(state: u16) -> bool {
    let block = block_of_state(i32::from(state));
    block == blocks().fire || block == blocks().soul_fire
}

fn age_of(state: u16) -> i32 {
    let offset = usize::from(state.saturating_sub(blocks().first));
    blocks().ages.get(offset).copied().map_or(0, i32::from)
}

fn ignites(state: u16) -> bool {
    fire_odds(i32::from(state)).ignite > 0
}

fn is_soul_base(state: u16) -> bool {
    block_has_tag(
        block_of_state(i32::from(state)),
        "minecraft:soul_fire_base_blocks",
    )
}

pub(crate) fn flame_at(read: &mut impl FnMut(BlockPos) -> u16, pos: BlockPos, age: i32) -> u16 {
    let below = read(beside(pos, Direction::Down));
    if is_soul_base(below) {
        return blocks().soul_flame;
    }
    let mut sides = 0;
    if !ignites(below) && !is_face_sturdy(i32::from(below), Direction::Up) {
        for (index, (side, _)) in SIDES.into_iter().enumerate() {
            sides |= usize::from(ignites(read(beside(pos, side)))) << index;
        }
    }
    blocks().flames[age.clamp(0, OLDEST) as usize][sides]
}

pub(crate) fn holds(read: &mut impl FnMut(BlockPos) -> u16, pos: BlockPos, flame: u16) -> bool {
    let below = read(beside(pos, Direction::Down));
    if !is_plain(flame) {
        return is_soul_base(below);
    }
    is_face_sturdy(i32::from(below), Direction::Up)
        || NEIGHBOR_ORDER
            .into_iter()
            .any(|side| ignites(read(beside(pos, side))))
}

fn survives(level: &mut Level<'_>, pos: BlockPos, flame: u16) -> bool {
    holds(&mut |at| level.state(at), pos, flame)
}

fn kindle(level: &mut Level<'_>, pos: BlockPos, age: i32) {
    let flame = flame_at(&mut |at| level.state(at), pos, age);
    level.set_block(pos, flame, PLACE);
}

fn put_out(level: &mut Level<'_>, pos: BlockPos) {
    level.set_block(pos, AIR_STATE, PLACE);
}

fn schedule(level: &mut Level<'_>, pos: BlockPos) {
    let delay = 30 + level.rng.next_int_bounded(10);
    level.schedule_block(pos, blocks().fire as u16, i64::from(delay), 0);
}

pub(super) fn edited(level: &mut Level<'_>, pos: BlockPos, before: u16, after: u16) {
    if is_fire(before) && is_air(i32::from(after)) {
        level.level_event(EXTINGUISH_EVENT, pos, 0);
    }
}

pub(super) fn placed(level: &mut Level<'_>, pos: BlockPos, before: u16, state: u16) {
    if !is_fire(state) {
        return;
    }
    let same = block_of_state(i32::from(before)) == block_of_state(i32::from(state));
    if !same && !survives(level, pos, state) {
        put_out(level, pos);
    }
    if is_plain(state) {
        schedule(level, pos);
    }
}

pub(super) fn reshaped(level: &mut Level<'_>, pos: BlockPos, state: u16) -> u16 {
    if !survives(level, pos, state) {
        AIR_STATE
    } else if is_plain(state) {
        flame_at(&mut |at| level.state(at), pos, age_of(state))
    } else {
        state
    }
}

pub(super) fn tick(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    if !is_plain(state) {
        return;
    }
    schedule(level, pos);
    if !level.conditions.fire_spreads_at(pos) {
        return;
    }
    if !survives(level, pos, state) {
        put_out(level, pos);
    }
    let below = level.state(beside(pos, Direction::Down));
    let eternal = block_has_tag(
        block_of_state(i32::from(below)),
        "minecraft:infiniburn_overworld",
    );
    let age = age_of(state);
    if !eternal
        && rains_around(level, pos)
        && level.rng.next_float() < 0.2f32 + age as f32 * 0.03f32
    {
        put_out(level, pos);
        return;
    }
    let older = OLDEST.min(age + level.rng.next_int_bounded(3) / 2);
    if older != age {
        let aged = with_property(i32::from(state), "age", &older.to_string());
        level.set_block(pos, aged.unwrap_or_default() as u16, AGING);
    }
    if !eternal {
        let fed = NEIGHBOR_ORDER
            .into_iter()
            .any(|side| ignites(level.state(beside(pos, side))));
        if !fed {
            if age > 3 || !is_face_sturdy(i32::from(below), Direction::Up) {
                put_out(level, pos);
            }
            return;
        }
        if age == OLDEST && level.rng.next_int_bounded(4) == 0 && !ignites(below) {
            put_out(level, pos);
            return;
        }
    }
    let humid = is_humid(level, pos);
    let malus = if humid { HUMID_MALUS } else { 0 };
    for (side, bound) in BURNING_ORDER {
        consume(level, beside(pos, side), bound - malus, age);
    }
    spread(level, pos, age, humid);
}

fn consume(level: &mut Level<'_>, pos: BlockPos, bound: i32, age: i32) {
    let fuel = level.state(pos);
    if level.rng.next_int_bounded(bound) >= fire_odds(i32::from(fuel)).burn {
        return;
    }
    if level.rng.next_int_bounded(age + 10) < 5 && !rains_at(level, pos) {
        let older = age + level.rng.next_int_bounded(5) / 4;
        kindle(level, pos, older.min(OLDEST));
    } else {
        put_out(level, pos);
    }
    if tnt::is_tnt(fuel) {
        tnt::prime(level, pos, None);
    }
}

fn spread(level: &mut Level<'_>, pos: BlockPos, age: i32, humid: bool) {
    let eagerness = 40 + level.conditions.difficulty * 7;
    for dx in -1..=1 {
        for dz in -1..=1 {
            for dy in -1..=4 {
                let near = pos.offset(dx, dy, dz);
                if near == pos || !is_air(i32::from(level.state(near))) {
                    continue;
                }
                let best = NEIGHBOR_ORDER
                    .into_iter()
                    .map(|side| fire_odds(i32::from(level.state(beside(near, side)))).ignite)
                    .fold(0, i32::max);
                if best == 0 {
                    continue;
                }
                let bound = 100 + 100 * (dy - 1).max(0);
                let mut chance = (best + eagerness) / (age + 30);
                if humid {
                    chance /= 2;
                }
                if chance > 0
                    && level.rng.next_int_bounded(bound) <= chance
                    && !rains_around(level, near)
                {
                    let older = age + level.rng.next_int_bounded(5) / 4;
                    kindle(level, near, older.min(OLDEST));
                }
            }
        }
    }
}

pub(super) fn lava_tick(level: &mut Level<'_>, pos: BlockPos) {
    if !level.conditions.fire_spreads_at(pos) {
        return;
    }
    let climbs = level.rng.next_int_bounded(3);
    let mut at = pos;
    for _ in 0..climbs {
        at = wander(level, at).offset(0, 1, 0);
        if !level.is_loaded(at) {
            return;
        }
        let state = i32::from(level.state(at));
        if !is_air(state) {
            if block_has_tag(block_of_state(state), "minecraft:blocks_lava_fire_spread") {
                return;
            }
            continue;
        }
        let fed = NEIGHBOR_ORDER
            .into_iter()
            .any(|side| is_ignited_by_lava(i32::from(level.state(beside(at, side)))));
        if fed {
            kindle(level, at, 0);
            return;
        }
    }
    if climbs > 0 {
        return;
    }
    for _ in 0..3 {
        let fuel = wander(level, pos);
        if !level.is_loaded(fuel) {
            return;
        }
        let above = beside(fuel, Direction::Up);
        if is_air(i32::from(level.state(above))) && is_ignited_by_lava(i32::from(level.state(fuel)))
        {
            let flame = flame_at(&mut |at| level.state(at), fuel, 0);
            level.set_block(above, flame, PLACE);
        }
    }
}

fn wander(level: &mut Level<'_>, from: BlockPos) -> BlockPos {
    let dx = level.rng.next_int_bounded(3) - 1;
    let dz = level.rng.next_int_bounded(3) - 1;
    from.offset(dx, 0, dz)
}
