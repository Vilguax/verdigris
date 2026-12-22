use std::sync::OnceLock;

use crate::feature::carpet;
use crate::feature::directions::{Direction, above, below};
use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::lichen::holding_states;
use crate::feature::palette::state_count;
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::states::{StateSet, block_name, property, with_property};
use crate::feature::survival::survives;
use crate::feature::tree::kinds::Kinds;
use crate::feature::tree::leaves::Outline;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaction {
    Still,
    Vine,
    Plant,
    HalfPlant,
    HeldBy(Direction),
    SnowyTop,
    HangingMoss,
    Carpet,
}

const PLANTS: &[&str] = &[
    "acacia_sapling",
    "allium",
    "azalea",
    "azure_bluet",
    "birch_sapling",
    "blue_orchid",
    "brown_mushroom",
    "bush",
    "cactus_flower",
    "cherry_sapling",
    "closed_eyeblossom",
    "cornflower",
    "dandelion",
    "dark_oak_sapling",
    "dead_bush",
    "fern",
    "firefly_bush",
    "flowering_azalea",
    "jungle_sapling",
    "leaf_litter",
    "lily_of_the_valley",
    "lily_pad",
    "mangrove_propagule",
    "moss_carpet",
    "oak_sapling",
    "orange_tulip",
    "oxeye_daisy",
    "pale_oak_sapling",
    "pink_petals",
    "pink_tulip",
    "poplar_sapling",
    "poppy",
    "red_mushroom",
    "red_shrub",
    "red_tulip",
    "sea_pickle",
    "seagrass",
    "short_dry_grass",
    "short_grass",
    "snow",
    "spruce_sapling",
    "sweet_berry_bush",
    "tall_dry_grass",
    "white_tulip",
    "wildflowers",
];

const HALF_PLANTS: &[&str] = &[
    "large_fern",
    "lilac",
    "peony",
    "rose_bush",
    "small_dripleaf",
    "sunflower",
    "tall_grass",
    "tall_seagrass",
];

const SNOWY_TOPS: &[&str] = &["grass_block", "mycelium", "podzol"];

struct Reactions {
    by_state: Vec<Reaction>,
    snow: StateSet,
    hanging_moss: StateSet,
}

impl Reactions {
    fn get() -> Result<&'static Reactions, FeatureError> {
        static R: OnceLock<Result<Reactions, FeatureError>> = OnceLock::new();
        R.get_or_init(|| {
            Ok(Reactions {
                by_state: (0..state_count() as u32).map(reaction_of).collect(),
                snow: StateSet::blocks(&["#snow"])?,
                hanging_moss: StateSet::blocks(&["pale_hanging_moss"])?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn of(&self, state: u32) -> Reaction {
        let reaction = self.by_state.get(state as usize);
        reaction.copied().unwrap_or(Reaction::Still)
    }
}

fn reaction_of(state: u32) -> Reaction {
    let facing = || property(state, "facing").and_then(Direction::parse);
    match strip_ns(block_name(state)) {
        "vine" => Reaction::Vine,
        "pale_hanging_moss" => Reaction::HangingMoss,
        "pale_moss_carpet" => Reaction::Carpet,
        "cocoa" => facing().map_or(Reaction::Still, Reaction::HeldBy),
        "shelf_mushroom" => facing().map_or(Reaction::Still, |facing| {
            Reaction::HeldBy(facing.opposite())
        }),
        "hanging_roots" | "spore_blossom" => Reaction::HeldBy(Direction::Up),
        name if SNOWY_TOPS.contains(&name) => Reaction::SnowyTop,
        name if PLANTS.contains(&name) => Reaction::Plant,
        name if HALF_PLANTS.contains(&name) => Reaction::HalfPlant,
        _ => Reaction::Still,
    }
}

fn flag(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn read<R: Region>(region: &R, (x, y, z): Pos) -> Result<u32, FeatureError> {
    Ok(region.read_block(x, y, z)?.into())
}

fn vine_after<R: Region>(region: &R, vine: u32, pos: Pos) -> Result<u32, FeatureError> {
    let faces = holding_states();
    let kinds = Kinds::get()?;
    let top = read(region, above(pos))?;
    let mut state = vine;
    let mut held = false;
    for side in [
        Direction::Up,
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ] {
        if property(state, side.name()) != Some("true") {
            continue;
        }
        let kept = if side == Direction::Up {
            faces[Direction::Down as usize].contains(top)
        } else {
            faces[side as usize].contains(read(region, side.from(pos))?)
                || kinds.vine.contains(top) && property(top, side.name()) == Some("true")
        };
        held |= kept;
        state = with_property(state, side.name(), flag(kept)).unwrap_or(state);
    }
    Ok(if held { state } else { 0 })
}

fn lost_its_half<R: Region>(
    region: &R,
    state: u32,
    pos: Pos,
    from: Direction,
) -> Result<bool, FeatureError> {
    let lower = property(state, "half") == Some("lower");
    let other = if lower {
        Direction::Up
    } else {
        Direction::Down
    };
    if from != other {
        return Ok(false);
    }
    let half = read(region, other.from(pos))?;
    let paired = block_name(half) == block_name(state)
        && property(half, "half") == Some(if lower { "upper" } else { "lower" });
    Ok(!paired)
}

fn after_change<R: Region>(
    region: &R,
    reactions: &Reactions,
    state: u32,
    pos: Pos,
    from: Direction,
) -> Result<u32, FeatureError> {
    let alive = |lives: bool| if lives { state } else { 0 };
    Ok(match reactions.of(state) {
        Reaction::Vine if from != Direction::Down => vine_after(region, state, pos)?,
        Reaction::Plant => alive(survives(region, state, pos)?),
        Reaction::HalfPlant => {
            alive(!lost_its_half(region, state, pos, from)? && survives(region, state, pos)?)
        }
        Reaction::HeldBy(support) if from == support => alive(survives(region, state, pos)?),
        Reaction::SnowyTop if from == Direction::Up => {
            let snowy = reactions.snow.contains(read(region, above(pos))?);
            with_property(state, "snowy", flag(snowy)).unwrap_or(state)
        }
        Reaction::HangingMoss => {
            let tip = !reactions.hanging_moss.contains(read(region, below(pos))?);
            with_property(state, "tip", flag(tip)).unwrap_or(state)
        }
        Reaction::Carpet => carpet::after_change(region, state, pos)?,
        _ => state,
    })
}

pub(crate) fn reacts(state: u32) -> Result<bool, FeatureError> {
    Ok(Reactions::get()?.of(state) != Reaction::Still)
}

pub(crate) fn next_state<R: Region>(
    region: &R,
    state: u32,
    pos: Pos,
    from: Direction,
) -> Result<u32, FeatureError> {
    after_change(region, Reactions::get()?, state, pos, from)
}

fn react<R: Region>(
    region: &mut R,
    reactions: &Reactions,
    pos: Pos,
    from: Direction,
) -> Result<(), FeatureError> {
    let state = read(region, pos)?;
    let after = after_change(region, reactions, state, pos, from)?;
    if after != state {
        region.settle_block(pos.0, pos.1, pos.2, after as u16)?;
    }
    let neighbor = read(region, from.from(pos))?;
    region.note_change_beside(pos, after as u16, neighbor as u16);
    Ok(())
}

struct Sweep {
    outer: i32,
    middle: i32,
    along: i32,
    at: fn(i32, i32, i32) -> Pos,
    towards_end: Direction,
}

fn sweep<R: Region>(
    region: &mut R,
    outline: &Outline,
    reactions: &Reactions,
    pass: Sweep,
) -> Result<(), FeatureError> {
    let (x0, y0, z0) = outline.min;
    let end = pass.towards_end;
    for outer in 0..pass.outer {
        for middle in 0..pass.middle {
            let mut inside = false;
            for along in 0..=pass.along {
                let (x, y, z) = (pass.at)(outer, middle, along);
                let pos = (x0 + x, y0 + y, z0 + z);
                let full = outline.is_full(pos);
                if full == inside {
                    continue;
                }
                inside = full;
                let before = end.opposite().from(pos);
                let (own, side) = if full {
                    (pos, end.opposite())
                } else {
                    (before, end)
                };
                react(region, reactions, own, side)?;
                react(region, reactions, side.from(own), side.opposite())?;
            }
        }
    }
    Ok(())
}

pub(crate) fn settle<R: Region>(region: &mut R, outline: &Outline) -> Result<(), FeatureError> {
    let reactions = Reactions::get()?;
    let (x, y, z) = outline.size;
    for pass in [
        Sweep {
            outer: x,
            middle: y,
            along: z,
            at: |x, y, z| (x, y, z),
            towards_end: Direction::South,
        },
        Sweep {
            outer: z,
            middle: x,
            along: y,
            at: |z, x, y| (x, y, z),
            towards_end: Direction::Up,
        },
        Sweep {
            outer: y,
            middle: z,
            along: x,
            at: |y, z, x| (x, y, z),
            towards_end: Direction::East,
        },
    ] {
        sweep(region, outline, reactions, pass)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use flate2::Crc;
    use serde_json::Value;

    use super::*;
    use crate::feature::region::TestRegion;

    const ORIGIN: Pos = (0, 64, 0);
    const CASES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests-data/oracle-forme/index.json"
    ));

    fn number(v: &Value) -> u32 {
        v.as_u64().unwrap() as u32
    }

    #[test]
    fn reactions_match_the_probe_for_every_neighbour() {
        let cases: Value = serde_json::from_str(CASES).unwrap();
        let cases = cases.as_array().unwrap();
        let reactions = Reactions::get().unwrap();
        let mut wrong = Vec::new();
        for case in cases {
            let state = number(&case[0]);
            let from = Direction::ALL[number(&case[1]) as usize];
            let mut region = TestRegion::new((0, 0));
            region.set_block_preset(ORIGIN.0, ORIGIN.1, ORIGIN.2, state as u16);
            for placed in case[2].as_array().unwrap() {
                let (x, y, z) = Direction::ALL[number(&placed[0]) as usize].from(ORIGIN);
                region.set_block_preset(x, y, z, number(&placed[1]) as u16);
            }
            let (x, y, z) = from.from(ORIGIN);
            let mut crc = Crc::new();
            let mut changed = 0;
            for neighbour in 0..state_count() as u16 {
                region.set_block_preset(x, y, z, neighbour);
                let after = after_change(&region, reactions, state, ORIGIN, from).unwrap();
                changed += u32::from(after != state);
                crc.update(&(after as u16).to_le_bytes());
            }
            if (changed, crc.sum()) != (number(&case[3]), number(&case[4])) {
                let name = block_name(state);
                wrong.push(format!("{name} {case}: {changed} changes"));
            }
        }
        let report = wrong.join("\n");
        assert!(
            wrong.is_empty(),
            "{} of {}\n{report}",
            wrong.len(),
            cases.len()
        );
    }
}
