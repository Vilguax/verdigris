use std::sync::LazyLock;

use verdigris_protocol::collision::{FluidKind, is_full_collision};
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{fluid_state, is_face_sturdy, light_dampening};
use verdigris_protocol::{
    AIR_STATE, BlockPos, ItemStack, block_of_state, blocks_data, item_id_of_name,
};
use verdigris_worldgen::feature::living::{climbing_carpet, lichen_can_spread, spread_lichen};

use super::crops::{Crop, pitcher_can_grow};
use super::features::{self, LevelRegion, cell, with_lent_rng};
use super::kinds::{aged, is_a, named, number, text, with};
use super::saplings::{Sapling, hang_propagule};
use super::{HORIZONTAL, empty, meadow, sea, survives};
use crate::simulation::level::{CLIENTS, Level, PLACE, beside};

const GROWTH_EVENT: i32 = 1505;
const GROWTH_PARTICLES: i32 = 15;
const MUSHROOM_ODDS: f32 = 0.4;
const MOST_PETALS: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fertile {
    BigDripleaf,
    Bush,
    Crop(Crop),
    Doubling(&'static str),
    Fungus {
        soil: &'static str,
        feature: &'static str,
    },
    Grass,
    HangingMoss,
    Lichen,
    MangroveLeaves,
    MossCarpet,
    Mushroom(&'static str),
    Netherrack,
    Patch(&'static str),
    Petals,
    RootedDirt,
    Sapling(&'static Sapling),
    SeaPickle,
    Seagrass,
    ShelfMushroom,
    ShortDryGrass,
    SmallDripleaf,
    TallDryGrass,
    TallFlower,
}

fn fertile_named(name: &str) -> Option<Fertile> {
    Some(match name {
        "big_dripleaf" | "big_dripleaf_stem" => Fertile::BigDripleaf,
        "brown_mushroom" => Fertile::Mushroom("huge_brown_mushroom"),
        "bush" | "firefly_bush" | "red_shrub" => Fertile::Bush,
        "crimson_fungus" => Fertile::Fungus {
            soil: "crimson_nylium",
            feature: "crimson_fungus_planted",
        },
        "crimson_nylium" | "warped_nylium" => Fertile::Patch("nylium_bonemeal"),
        "fern" => Fertile::Doubling("large_fern"),
        "glow_lichen" => Fertile::Lichen,
        "grass_block" => Fertile::Grass,
        "lilac" | "peony" | "rose_bush" | "sunflower" => Fertile::TallFlower,
        "mangrove_leaves" => Fertile::MangroveLeaves,
        "moss_block" => Fertile::Patch("moss_patch_bonemeal"),
        "netherrack" => Fertile::Netherrack,
        "pale_hanging_moss" => Fertile::HangingMoss,
        "pale_moss_block" => Fertile::Patch("pale_moss_patch_bonemeal"),
        "pale_moss_carpet" => Fertile::MossCarpet,
        "pink_petals" | "wildflowers" => Fertile::Petals,
        "red_mushroom" => Fertile::Mushroom("huge_red_mushroom"),
        "rooted_dirt" => Fertile::RootedDirt,
        "sea_pickle" => Fertile::SeaPickle,
        "seagrass" => Fertile::Seagrass,
        "shelf_mushroom" => Fertile::ShelfMushroom,
        "short_dry_grass" => Fertile::ShortDryGrass,
        "short_grass" => Fertile::Doubling("tall_grass"),
        "small_dripleaf" => Fertile::SmallDripleaf,
        "tall_dry_grass" => Fertile::TallDryGrass,
        "warped_fungus" => Fertile::Fungus {
            soil: "warped_nylium",
            feature: "warped_fungus_planted",
        },
        _ => match (Crop::named(name), Sapling::named(name)) {
            (Some(crop), _) => Fertile::Crop(crop),
            (None, sapling) => Fertile::Sapling(sapling?),
        },
    })
}

fn fertile(state: u16) -> Option<Fertile> {
    static FERTILE: LazyLock<Vec<Option<Fertile>>> =
        LazyLock::new(|| super::by_state(fertile_named));
    FERTILE.get(usize::from(state)).copied().flatten()
}

fn above(pos: BlockPos) -> BlockPos {
    pos.offset(0, 1, 0)
}

fn below(pos: BlockPos) -> BlockPos {
    pos.offset(0, -1, 0)
}

fn lower_half(pos: BlockPos, state: u16) -> BlockPos {
    if text(state, "half") == "upper" {
        below(pos)
    } else {
        pos
    }
}

fn dripleaf_fits(level: &mut Level<'_>, pos: BlockPos) -> bool {
    let state = level.state(pos);
    level.is_loaded(pos) && (empty(state) || is_a(state, "water") || is_a(state, "small_dripleaf"))
}

fn dripleaf_head(level: &mut Level<'_>, pos: BlockPos) -> Option<BlockPos> {
    let mut at = pos;
    while is_a(level.state(at), "big_dripleaf_stem") {
        at = above(at);
    }
    is_a(level.state(at), "big_dripleaf").then_some(at)
}

fn moss_tip(level: &mut Level<'_>, pos: BlockPos) -> BlockPos {
    let mut at = pos;
    while is_a(level.state(below(at)), "pale_hanging_moss") {
        at = below(at);
    }
    at
}

fn nyliums_around(level: &mut Level<'_>, pos: BlockPos) -> (bool, bool) {
    let mut found = (false, false);
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let state = level.state(pos.offset(dx, dy, dz));
                found.0 |= is_a(state, "crimson_nylium");
                found.1 |= is_a(state, "warped_nylium");
            }
        }
    }
    found
}

fn beside_fits(level: &mut Level<'_>, pos: BlockPos, side: Direction, state: u16) -> bool {
    let at = beside(pos, side);
    empty(level.state(at)) && survives(level, at, state)
}

fn climbs(level: &mut Level<'_>, pos: BlockPos, state: u16) -> Option<u16> {
    if text(state, "bottom") != "true" {
        return None;
    }
    let region = LevelRegion::around(level, pos, CLIENTS);
    climbing_carpet(&region, cell(pos)).ok().flatten()
}

impl Fertile {
    fn accepts(self, level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
        match self {
            Fertile::BigDripleaf => {
                dripleaf_head(level, pos).is_some_and(|head| dripleaf_fits(level, above(head)))
            }
            Fertile::Bush => HORIZONTAL
                .into_iter()
                .any(|side| beside_fits(level, pos, side, state)),
            Fertile::Crop(Crop::Field { ripe }) => number(state, "age") < ripe,
            Fertile::Crop(Crop::Torchflower)
            | Fertile::Mushroom(_)
            | Fertile::Petals
            | Fertile::ShortDryGrass
            | Fertile::SmallDripleaf
            | Fertile::TallFlower => true,
            Fertile::Crop(Crop::Pitcher) => {
                let foot = lower_half(pos, state);
                let state = level.state(foot);
                is_a(state, "pitcher_crop") && pitcher_can_grow(level, foot, state)
            }
            Fertile::Doubling(_) | Fertile::Grass | Fertile::Patch(_) => {
                level.is_loaded(above(pos)) && empty(level.state(above(pos)))
            }
            Fertile::Fungus { soil, .. } => is_a(level.state(below(pos)), soil),
            Fertile::HangingMoss => {
                let next = below(moss_tip(level, pos));
                level.is_loaded(next) && empty(level.state(next))
            }
            Fertile::Lichen => {
                lichen_can_spread(&LevelRegion::around(level, pos, CLIENTS), cell(pos))
                    .unwrap_or(false)
            }
            Fertile::MangroveLeaves | Fertile::RootedDirt => {
                level.is_loaded(below(pos)) && empty(level.state(below(pos)))
            }
            Fertile::MossCarpet => climbs(level, pos, state).is_some(),
            Fertile::Netherrack => {
                let roof = i32::from(level.state(above(pos)));
                light_dampening(roof) == 0
                    && fluid_state(roof).is_none()
                    && nyliums_around(level, pos) != (false, false)
            }
            Fertile::Sapling(sapling) => sapling.accepts_bone_meal(level, pos, state),
            Fertile::SeaPickle => {
                text(state, "waterlogged") == "true" && sea::is_coral(level.state(below(pos)))
            }
            Fertile::Seagrass => is_a(level.state(above(pos)), "water"),
            Fertile::ShelfMushroom => number(state, "age") == 0,
            Fertile::TallDryGrass => {
                let sprout = named("short_dry_grass");
                HORIZONTAL
                    .into_iter()
                    .any(|side| beside_fits(level, pos, side, sprout))
            }
        }
    }

    fn fertilize(self, level: &mut Level<'_>, pos: BlockPos, state: u16) -> bool {
        if let Fertile::Sapling(sapling) = self {
            return sapling.fertilize(level, pos, state);
        }
        if !self.accepts(level, pos, state) {
            return false;
        }
        match self {
            Fertile::BigDripleaf => raise_dripleaf(level, pos),
            Fertile::Bush => sprout_beside(level, pos, state),
            Fertile::Crop(crop) => fertilize_crop(level, crop, pos, state),
            Fertile::Doubling(tall) => meadow::place_tall(level, pos, tall),
            Fertile::Fungus { feature, .. } => grow_mushroom(level, pos, state, feature, CLIENTS),
            Fertile::Grass => meadow::fertilize(level, above(pos)),
            Fertile::HangingMoss => {
                let tip = with(named("pale_hanging_moss"), "tip", "true");
                let next = below(moss_tip(level, pos));
                level.set_block(next, tip, PLACE);
            }
            Fertile::Lichen => {
                with_lent_rng(level, pos, CLIENTS, |region, rng| {
                    spread_lichen(region, rng, cell(pos))
                });
            }
            Fertile::MangroveLeaves => hang_propagule(level, below(pos)),
            Fertile::MossCarpet => {
                if let Some(wall) = climbs(level, pos, state) {
                    level.set_block(above(pos), wall, PLACE);
                }
            }
            Fertile::Mushroom(feature) => grow_mushroom(level, pos, state, feature, PLACE),
            Fertile::Netherrack => {
                let (crimson, warped) = nyliums_around(level, pos);
                let warped = if crimson && warped {
                    level.rng.next_boolean()
                } else {
                    warped
                };
                let nylium = if warped {
                    "warped_nylium"
                } else {
                    "crimson_nylium"
                };
                level.set_block(pos, named(nylium), PLACE);
            }
            Fertile::Patch(feature) => {
                features::place(level, feature, above(pos), CLIENTS);
            }
            Fertile::Petals => {
                let petals = number(state, "flower_amount");
                if petals < MOST_PETALS {
                    let more = with(state, "flower_amount", &(petals + 1).to_string());
                    level.set_block(pos, more, CLIENTS);
                } else {
                    drop_itself(level, pos, state);
                }
            }
            Fertile::RootedDirt => {
                level.set_block(below(pos), named("hanging_roots"), PLACE);
            }
            Fertile::Sapling(_) => {}
            Fertile::SeaPickle => sea::spread_pickles(level, pos, state),
            Fertile::Seagrass => meadow::place_tall(level, pos, "tall_seagrass"),
            Fertile::ShelfMushroom => {
                level.set_block(pos, aged(state, 1), CLIENTS);
            }
            Fertile::ShortDryGrass => {
                level.set_block(pos, named("tall_dry_grass"), PLACE);
            }
            Fertile::SmallDripleaf => open_dripleaf(level, lower_half(pos, state), state),
            Fertile::TallDryGrass => sprout_beside(level, pos, named("short_dry_grass")),
            Fertile::TallFlower => drop_itself(level, pos, state),
        }
        true
    }
}

fn fertilize_crop(level: &mut Level<'_>, crop: Crop, pos: BlockPos, state: u16) {
    match crop {
        Crop::Field { ripe } => {
            let ages = 2 + level.rng.next_int_bounded(4);
            let ages = if ripe == 3 { ages / 3 } else { ages };
            crop.grow(level, pos, state, ages);
        }
        Crop::Torchflower => crop.grow(level, pos, state, 1),
        Crop::Pitcher => {
            let foot = lower_half(pos, state);
            let state = level.state(foot);
            crop.grow(level, foot, state, 1);
        }
    }
}

fn grow_mushroom(level: &mut Level<'_>, pos: BlockPos, state: u16, feature: &str, flags: u16) {
    if level.rng.next_float() >= MUSHROOM_ODDS {
        return;
    }
    level.set_block(pos, AIR_STATE, PLACE);
    if !features::place(level, feature, pos, flags) {
        level.set_block(pos, state, PLACE);
    }
}

fn sprout_beside(level: &mut Level<'_>, pos: BlockPos, sprout: u16) {
    let mut sides = HORIZONTAL;
    for i in (2..=sides.len()).rev() {
        let drawn = level.rng.next_int_bounded(i as i32) as usize;
        sides.swap(i - 1, drawn);
    }
    let free = sides
        .into_iter()
        .find(|side| beside_fits(level, pos, *side, sprout));
    if let Some(side) = free {
        level.set_block(beside(pos, side), sprout, PLACE);
    }
}

fn drop_itself(level: &mut Level<'_>, pos: BlockPos, state: u16) {
    let block = block_of_state(i32::from(state));
    let name = blocks_data().blocks.iter().find(|entry| entry.id == block);
    if let Some(item) = name.and_then(|entry| item_id_of_name(&entry.name)) {
        level.pop_item(pos, ItemStack::new(item, 1));
    }
}

fn soaked(level: &mut Level<'_>, pos: BlockPos, state: u16) -> u16 {
    let wet = level
        .fluid_of(pos, FluidKind::Water)
        .is_some_and(|water| water.source);
    with(state, "waterlogged", if wet { "true" } else { "false" })
}

fn put_dripleaf(level: &mut Level<'_>, pos: BlockPos, name: &str, facing: &str) {
    let leaf = with(named(name), "facing", facing);
    let leaf = soaked(level, pos, leaf);
    level.set_block(pos, leaf, PLACE);
}

fn raise_dripleaf(level: &mut Level<'_>, pos: BlockPos) {
    let Some(head) = dripleaf_head(level, pos) else {
        return;
    };
    let facing = text(level.state(head), "facing");
    put_dripleaf(level, head, "big_dripleaf_stem", facing);
    put_dripleaf(level, above(head), "big_dripleaf", facing);
}

fn open_dripleaf(level: &mut Level<'_>, foot: BlockPos, state: u16) {
    let facing = text(state, "facing");
    let wanted = 2 + level.rng.next_int_bounded(4);
    let room = (0..wanted)
        .take_while(|&up| dripleaf_fits(level, foot.offset(0, up, 0)))
        .count() as i32;
    for up in 0..room {
        let name = if up + 1 == room {
            "big_dripleaf"
        } else {
            "big_dripleaf_stem"
        };
        put_dripleaf(level, foot.offset(0, up, 0), name, facing);
    }
}

fn soaks(level: &mut Level<'_>, pos: BlockPos, face: Direction) -> Option<BlockPos> {
    let next = beside(pos, face);
    let clicked = i32::from(level.state(pos));
    let open = is_face_sturdy(clicked, face) && sea::is_deep(level, next);
    open.then_some(next)
}

pub(crate) fn accepts(level: &mut Level<'_>, pos: BlockPos, face: Direction) -> bool {
    let state = level.state(pos);
    fertile(state).is_some_and(|fertile| fertile.accepts(level, pos, state))
        || soaks(level, pos, face).is_some()
}

pub(super) fn fertilize(level: &mut Level<'_>, pos: BlockPos) -> bool {
    let state = level.state(pos);
    fertile(state).is_some_and(|fertile| fertile.fertilize(level, pos, state))
}

pub(super) fn apply(level: &mut Level<'_>, pos: BlockPos, face: Direction) {
    let grown = if fertilize(level, pos) {
        Some(pos)
    } else {
        soaks(level, pos, face).inspect(|water| sea::fertilize(level, *water, face))
    };
    if let Some(at) = grown {
        level.level_event(GROWTH_EVENT, at, GROWTH_PARTICLES);
    }
}

pub(super) fn fills_cube(state: u16) -> bool {
    is_full_collision(i32::from(state))
}
