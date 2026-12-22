use std::sync::LazyLock;

use verdigris_protocol::physics_tables::{FluidState, fluid_state};
use verdigris_protocol::{AIR_STATE, BlockPos, WORLD_MAX_Y, block_of_state};

use super::features::{self, AS_TREE};
use super::kinds::{Kinds, aged, named, number, text, with};
use crate::simulation::level::{CLIENTS, FIXED_SHAPES, Level, QUIET, SILENT_SHAPES, UNSEEN};
use crate::simulation::light::Reading;

const GROWING_LIGHT: u8 = 9;
const GROWTH_ODDS: i32 = 7;
const FERTILE_ODDS: f32 = 0.45;
const LAST_HANGING_AGE: i32 = 4;
const WITHDRAWN: u16 = CLIENTS | FIXED_SHAPES | SILENT_SHAPES | UNSEEN;
const SQUARE: [(i32, i32); 4] = [(0, 0), (1, 0), (0, 1), (1, 1)];
const CORNERS: [(i32, i32); 4] = [(0, 0), (0, -1), (-1, 0), (-1, -1)];

type Trees = &'static [(&'static str, i32)];

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Sapling {
    plain: Trees,
    near_flowers: Trees,
    giant: Trees,
    shortest_trunk: i32,
}

const BARREN: Sapling = Sapling {
    plain: &[],
    near_flowers: &[],
    giant: &[],
    shortest_trunk: 0,
};

static OAK: Sapling = Sapling {
    plain: &[("oak", 9), ("fancy_oak", 1)],
    near_flowers: &[("oak_bees_005", 9), ("fancy_oak_bees_005", 1)],
    shortest_trunk: 4,
    ..BARREN
};
static SPRUCE: Sapling = Sapling {
    plain: &[("spruce", 1)],
    giant: &[("mega_spruce", 1), ("mega_pine", 1)],
    shortest_trunk: 5,
    ..BARREN
};
static BIRCH: Sapling = Sapling {
    plain: &[("birch", 1)],
    near_flowers: &[("birch_bees_005", 1)],
    shortest_trunk: 5,
    ..BARREN
};
static JUNGLE: Sapling = Sapling {
    plain: &[("jungle_tree_no_vine", 1)],
    giant: &[("mega_jungle_tree", 1)],
    shortest_trunk: 4,
    ..BARREN
};
static ACACIA: Sapling = Sapling {
    plain: &[("acacia", 1)],
    shortest_trunk: 5,
    ..BARREN
};
static CHERRY: Sapling = Sapling {
    plain: &[("cherry", 1)],
    near_flowers: &[("cherry_bees_005", 1)],
    shortest_trunk: 7,
    ..BARREN
};
static DARK_OAK: Sapling = Sapling {
    giant: &[("dark_oak", 1)],
    ..BARREN
};
static PALE_OAK: Sapling = Sapling {
    giant: &[("pale_oak_bonemeal", 1)],
    ..BARREN
};
static POPLAR: Sapling = Sapling {
    plain: &[
        ("red_poplar", 1),
        ("orange_poplar", 1),
        ("yellow_poplar", 1),
    ],
    shortest_trunk: 7,
    ..BARREN
};
static MANGROVE: Sapling = Sapling {
    plain: &[("mangrove", 15), ("tall_mangrove", 85)],
    shortest_trunk: 2,
    ..BARREN
};
static AZALEA: Sapling = Sapling {
    plain: &[("azalea_tree", 1)],
    shortest_trunk: 4,
    ..BARREN
};

static FLOWERS: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#flowers"]));

fn draw(level: &mut Level<'_>, trees: Trees) -> Option<&'static str> {
    let total: i32 = trees.iter().map(|(_, weight)| weight).sum();
    if total == 0 {
        return None;
    }
    let mut roll = level.rng.next_int_bounded(total);
    let drawn = trees.iter().find(|(_, weight)| {
        roll -= weight;
        roll < 0
    });
    drawn.map(|(name, _)| *name)
}

fn near_flowers(level: &mut Level<'_>, pos: BlockPos) -> bool {
    (-1..=1).any(|dy| {
        (-2..=2).any(|dz| (-2..=2).any(|dx| FLOWERS.has(level.state(pos.offset(dx, dy, dz)))))
    })
}

fn square_corner(level: &mut Level<'_>, pos: BlockPos, state: u16) -> Option<BlockPos> {
    let block = block_of_state(i32::from(state));
    CORNERS
        .into_iter()
        .map(|(dx, dz)| pos.offset(dx, 0, dz))
        .find(|corner| {
            SQUARE.into_iter().all(|(dx, dz)| {
                let there = level.state(corner.offset(dx, 0, dz));
                block_of_state(i32::from(there)) == block
            })
        })
}

fn withdraw(level: &mut Level<'_>, pos: BlockPos) -> u16 {
    let state = level.state(pos);
    let left = fluid_state(i32::from(state)).map_or(AIR_STATE, FluidState::block_state);
    level.set_block(pos, left, WITHDRAWN);
    state
}

impl Sapling {
    pub(super) fn named(name: &str) -> Option<&'static Sapling> {
        Some(match name {
            "acacia_sapling" => &ACACIA,
            "azalea" | "flowering_azalea" => &AZALEA,
            "birch_sapling" => &BIRCH,
            "cherry_sapling" => &CHERRY,
            "dark_oak_sapling" => &DARK_OAK,
            "jungle_sapling" => &JUNGLE,
            "mangrove_propagule" => &MANGROVE,
            "oak_sapling" => &OAK,
            "pale_oak_sapling" => &PALE_OAK,
            "poplar_sapling" => &POPLAR,
            "spruce_sapling" => &SPRUCE,
            _ => return None,
        })
    }

    fn is_azalea(&self) -> bool {
        *self == AZALEA
    }

    pub(super) fn random_tick(&self, level: &mut Level<'_>, pos: BlockPos, state: u16) {
        if self.is_azalea() {
            return;
        }
        if hangs(state) {
            ripen(level, pos, state);
            return;
        }
        let shaded =
            *self != MANGROVE && !level.lit(pos.offset(0, 1, 0), Reading::Local, GROWING_LIGHT);
        if !shaded && level.rng.next_int_bounded(GROWTH_ODDS) == 0 {
            self.advance(level, pos, state);
        }
    }

    fn advance(&self, level: &mut Level<'_>, pos: BlockPos, state: u16) {
        if text(state, "stage") == "0" {
            level.set_block(pos, with(state, "stage", "1"), QUIET);
        } else {
            self.grow_tree(level, pos, state);
        }
    }

    fn grow_tree(&self, level: &mut Level<'_>, pos: BlockPos, state: u16) {
        if let Some(tree) = draw(level, self.giant)
            && let Some(corner) = square_corner(level, pos, state)
        {
            let cells = SQUARE.map(|(dx, dz)| corner.offset(dx, 0, dz));
            let saplings = cells.map(|cell| withdraw(level, cell));
            if !features::place(level, tree, corner, AS_TREE) {
                for (cell, sapling) in cells.into_iter().zip(saplings) {
                    level.set_block(cell, sapling, QUIET);
                }
            }
            return;
        }
        let trees = self.trees_around(level, pos);
        let Some(tree) = draw(level, trees) else {
            return;
        };
        withdraw(level, pos);
        if !features::place(level, tree, pos, AS_TREE) {
            level.set_block(pos, state, QUIET);
        }
    }

    fn trees_around(&self, level: &mut Level<'_>, pos: BlockPos) -> Trees {
        if !self.near_flowers.is_empty() && near_flowers(level, pos) {
            self.near_flowers
        } else {
            self.plain
        }
    }

    pub(super) fn accepts_bone_meal(
        &self,
        level: &mut Level<'_>,
        pos: BlockPos,
        state: u16,
    ) -> bool {
        if self.is_azalea() {
            let above = level.state(pos.offset(0, 1, 0));
            return pos.y + self.shortest_trunk + 2 <= WORLD_MAX_Y
                && fluid_state(i32::from(above)).is_none();
        }
        if *self == MANGROVE {
            return !hangs(state) || number(state, "age") < LAST_HANGING_AGE;
        }
        pos.y + self.shortest_trunk <= WORLD_MAX_Y
            && !(self.plain.is_empty() && square_corner(level, pos, state).is_none())
    }

    pub(super) fn fertilize(&self, level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
        if *self != MANGROVE && !self.is_azalea() {
            let trees = self.trees_around(level, pos);
            draw(level, trees);
            draw(level, self.giant);
        }
        if !self.accepts_bone_meal(level, pos, state) {
            return false;
        }
        if hangs(state) {
            ripen(level, pos, state);
        } else if level.rng.next_float() < FERTILE_ODDS {
            if self.is_azalea() {
                self.grow_tree(level, pos, state);
            } else {
                self.advance(level, pos, state);
            }
        }
        true
    }
}

fn hangs(state: u16) -> bool {
    text(state, "hanging") == "true"
}

fn ripen(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let age = number(state, "age");
    if age < LAST_HANGING_AGE {
        level.set_block(pos, aged(state, age + 1), CLIENTS);
    }
}

pub(super) fn hang_propagule(level: &mut Level<'_>, pos: BlockPos) {
    let propagule = with(named("mangrove_propagule"), "hanging", "true");
    level.set_block(pos, aged(propagule, 0), CLIENTS);
}
