use std::collections::BTreeSet;
use std::sync::OnceLock;

use crate::feature::directions::Direction;
use crate::feature::error::FeatureError;
use crate::feature::ground::{Ground, ground, put};
use crate::feature::lichen::{DOWN, UP, has_face, holding_states, opposite, read, step};
use crate::feature::palette::{DIRECTIONS, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::{AIR, Region};
use crate::feature::states::{StateSet, block_name, property, with_property};
use crate::feature::tree::shape::next_state;

const WEST: usize = 4;
const EAST: usize = 5;
const NORTH: usize = 2;
const SOUTH: usize = 3;
const INSIDE_ORDER: [usize; 6] = [WEST, EAST, NORTH, SOUTH, DOWN, UP];
const GONE: u32 = AIR as u32;

struct Reactive {
    spikes: StateSet,
    sulfur: StateSet,
    clinging: StateSet,
    crystals: StateSet,
    magma: StateSet,
    ground: &'static Ground,
}

impl Reactive {
    fn build() -> Result<Self, FeatureError> {
        Ok(Self {
            spikes: StateSet::blocks(&["pointed_dripstone", "sulfur_spike"])?,
            sulfur: StateSet::blocks(&["potent_sulfur"])?,
            clinging: StateSet::blocks(&["glow_lichen", "sculk_vein"])?,
            crystals: StateSet::blocks(&[
                "small_amethyst_bud",
                "medium_amethyst_bud",
                "large_amethyst_bud",
                "amethyst_cluster",
            ])?,
            magma: StateSet::blocks(&["magma_block"])?,
            ground: ground()?,
        })
    }
}

fn reactive() -> Result<&'static Reactive, FeatureError> {
    static R: OnceLock<Result<Reactive, FeatureError>> = OnceLock::new();
    R.get_or_init(Reactive::build)
        .as_ref()
        .map_err(Clone::clone)
}

fn tip_of(state: u32) -> usize {
    if property(state, "vertical_direction") == Some("down") {
        DOWN
    } else {
        UP
    }
}

struct Settling<'a, R: Region> {
    region: &'a mut R,
    table: &'static Reactive,
    ticking: BTreeSet<Pos>,
}

impl<R: Region> Settling<'_, R> {
    fn beside(&self, at: Pos, direction: usize) -> Result<u32, FeatureError> {
        read(self.region, step(at, direction))
    }

    fn react(&mut self, state: u32, at: Pos, from: usize) -> Result<u32, FeatureError> {
        let table = self.table;
        if table.spikes.contains(state) {
            self.react_spike(state, at, from)
        } else if table.sulfur.contains(state) {
            self.react_sulfur(state, at)
        } else if table.clinging.contains(state) {
            self.react_clinging(state, at, from)
        } else if table.crystals.contains(state) {
            let back = DIRECTIONS[opposite(from)];
            let loose = property(state, "facing") == Some(back)
                && !physics_of_state(self.beside(at, from)?).sturdy_full(back);
            Ok(if loose { GONE } else { state })
        } else {
            next_state(self.region, state, at, Direction::ALL[from])
        }
    }

    fn react_clinging(&self, state: u32, at: Pos, from: usize) -> Result<u32, FeatureError> {
        if !has_face(state, from) || holding_states()[from].contains(self.beside(at, from)?) {
            return Ok(state);
        }
        let bare = with_property(state, DIRECTIONS[from], "false").unwrap_or(state);
        let clings = (0..DIRECTIONS.len()).any(|face| has_face(bare, face));
        Ok(if clings { bare } else { GONE })
    }

    fn react_spike(&mut self, state: u32, at: Pos, from: usize) -> Result<u32, FeatureError> {
        let tip = tip_of(state);
        let root = opposite(tip);
        if from != tip && from != root || tip == DOWN && self.ticking.contains(&at) {
            return Ok(state);
        }
        let spike = |other: u32, direction: usize| {
            block_name(other) == block_name(state) && tip_of(other) == direction
        };
        let along = |other: u32| property(other, "vertical_direction") == Some(DIRECTIONS[tip]);
        let behind = self.beside(at, root)?;
        let rooted = spike(behind, tip) || physics_of_state(behind).sturdy_full(DIRECTIONS[tip]);
        if from == root && !rooted {
            self.ticking.insert(at);
            return Ok(state);
        }
        let ahead = self.beside(at, tip)?;
        let thickness = |s: u32| property(s, "thickness").unwrap_or("tip");
        let next = if spike(ahead, root) {
            if thickness(state) == "tip_merge" || thickness(ahead) == "tip_merge" {
                "tip_merge"
            } else {
                "tip"
            }
        } else if !along(ahead) {
            "tip"
        } else if matches!(thickness(ahead), "tip" | "tip_merge") {
            "frustum"
        } else if along(behind) {
            "middle"
        } else {
            "base"
        };
        Ok(with_property(state, "thickness", next).unwrap_or(state))
    }

    fn react_sulfur(&self, state: u32, at: Pos) -> Result<u32, FeatureError> {
        const STATE: &str = "potent_sulfur_state";
        let ground = self.table.ground;
        let below = self.beside(at, DOWN)?;
        let next = if !ground.source.contains(self.beside(at, UP)?) {
            "dry"
        } else if ground.lava_source.contains(below) {
            "continuous"
        } else if !self.table.magma.contains(below) {
            "wet"
        } else if property(state, STATE) == Some("erupting") {
            "erupting"
        } else {
            "dormant"
        };
        Ok(with_property(state, STATE, next).unwrap_or(state))
    }

    fn react_and_write(&mut self, state: u32, at: Pos, from: usize) -> Result<(), FeatureError> {
        let next = self.react(state, at, from)?;
        if next != state {
            put(self.region, at, next)?;
        }
        Ok(())
    }

    fn face(&mut self, at: Pos, direction: usize) -> Result<(), FeatureError> {
        let beyond = step(at, direction);
        let (inner, outer) = (read(self.region, at)?, read(self.region, beyond)?);
        self.react_and_write(inner, at, direction)?;
        self.react_and_write(outer, beyond, opposite(direction))
    }

    fn outline(&mut self, filled: &BTreeSet<Pos>) -> Result<(), FeatureError> {
        let bounds = |axis: fn(&Pos) -> i32| {
            let values = filled.iter().map(axis);
            values.clone().min().zip(values.max())
        };
        let (Some(xs), Some(ys), Some(zs)) = (bounds(|p| p.0), bounds(|p| p.1), bounds(|p| p.2))
        else {
            return Ok(());
        };
        type Span = (i32, i32);
        type Pass = ([Span; 3], fn(i32, i32, i32) -> Pos, usize);
        let passes: [Pass; 3] = [
            ([xs, ys, zs], |x, y, z| (x, y, z), NORTH),
            ([zs, xs, ys], |z, x, y| (x, y, z), DOWN),
            ([ys, zs, xs], |y, z, x| (x, y, z), WEST),
        ];
        for ([outer, middle, inner], place, before) in passes {
            for a in outer.0..=outer.1 {
                for b in middle.0..=middle.1 {
                    let mut previous = false;
                    for c in inner.0..=inner.1 + 1 {
                        let current = filled.contains(&place(a, b, c));
                        if current && !previous {
                            self.face(place(a, b, c), before)?;
                        } else if previous && !current {
                            self.face(place(a, b, c - 1), opposite(before))?;
                        }
                        previous = current;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn settle<R: Region>(region: &mut R, placed: &[Pos]) -> Result<(), FeatureError> {
    let mut settling = Settling {
        region,
        table: reactive()?,
        ticking: BTreeSet::new(),
    };
    settling.outline(&placed.iter().copied().collect())?;
    for &at in placed {
        let before = read(settling.region, at)?;
        let mut state = before;
        for from in INSIDE_ORDER {
            state = settling.react(state, at, from)?;
        }
        if state != before {
            put(settling.region, at, state)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::palette::default_state_id;
    use crate::feature::region::TestRegion;

    const THICKNESSES: [&str; 5] = ["tip_merge", "tip", "frustum", "middle", "base"];
    const SPECIES: [&str; 2] = ["pointed_dripstone", "sulfur_spike"];
    const HELD_BY_STONE: usize = 0;
    const MEASURED: [(usize, usize, [&str; 2]); 4] = [
        (0, UP, ["20214141412121414141", "20213131312121313131"]),
        (0, DOWN, ["02121414141212141414", "02121313131212131313"]),
        (1, UP, ["21214141412021414141", "21213131312021313131"]),
        (1, DOWN, ["12121414140212141414", "12121313130212131313"]),
    ];

    fn spike(species: usize, thickness: &str, tip: usize) -> u32 {
        let first = default_state_id(SPECIES[species]).unwrap();
        let thick = with_property(first, "thickness", thickness).unwrap();
        with_property(thick, "vertical_direction", DIRECTIONS[tip]).unwrap()
    }

    #[test]
    fn spikes_of_both_species_shape_each_other() {
        let at = (0, 64, 0);
        for (species, tip, rows) in MEASURED {
            for held in 0..3 {
                let behind = match held {
                    HELD_BY_STONE => 1,
                    other => spike(other - 1, "base", tip),
                };
                let row = rows[held.min(1)];
                let mut region = TestRegion::new((0, 0));
                put(&mut region, at, spike(species, "tip", tip)).unwrap();
                put(&mut region, step(at, opposite(tip)), behind).unwrap();
                for (index, expected) in row.bytes().enumerate() {
                    let ahead = spike(
                        index / 10,
                        THICKNESSES[index % 10 / 2],
                        [UP, DOWN][index % 2],
                    );
                    put(&mut region, step(at, tip), ahead).unwrap();
                    let mut settling = Settling {
                        region: &mut region,
                        table: reactive().unwrap(),
                        ticking: BTreeSet::new(),
                    };
                    let after = settling.react(spike(species, "tip", tip), at, tip).unwrap();
                    let wanted = spike(species, THICKNESSES[usize::from(expected - b'0')], tip);
                    assert_eq!(after, wanted, "{species} {tip} {held} {index}");
                }
            }
        }
    }
}
