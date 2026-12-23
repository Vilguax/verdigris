use std::sync::OnceLock;

use verdigris_protocol::blocks::EXPECTED_STATE_COUNT;
use verdigris_protocol::collision::{FluidKind, collision_boxes, fluid_level};
use verdigris_protocol::physics_tables::block_has_tag;
use verdigris_protocol::walkable::is_walked_through;
use verdigris_protocol::{WORLD_MIN_Y, block_of_state, is_air, property_of, state_to_block};

use super::terrain::Terrain;

const COUNT: usize = 27;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Footing {
    Blocked,
    Open,
    Walkable,
    WalkableDoor,
    Trapdoor,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    StickyHoney,
    Cocoa,
    DamageCautious,
    OnTopOfTrapdoor,
    BigMobsCloseToDanger,
}

pub(crate) const FOOTINGS: [Footing; COUNT] = [
    Footing::Blocked,
    Footing::Open,
    Footing::Walkable,
    Footing::WalkableDoor,
    Footing::Trapdoor,
    Footing::PowderSnow,
    Footing::OnTopOfPowderSnow,
    Footing::Fence,
    Footing::Lava,
    Footing::Water,
    Footing::WaterBorder,
    Footing::Rail,
    Footing::UnpassableRail,
    Footing::FireInNeighbor,
    Footing::Fire,
    Footing::DamagingInNeighbor,
    Footing::Damaging,
    Footing::DoorOpen,
    Footing::DoorWoodClosed,
    Footing::DoorIronClosed,
    Footing::Breach,
    Footing::Leaves,
    Footing::StickyHoney,
    Footing::Cocoa,
    Footing::DamageCautious,
    Footing::OnTopOfTrapdoor,
    Footing::BigMobsCloseToDanger,
];

const FORBIDDEN: f32 = -1.0;

const COMMON: [f32; COUNT] = [
    FORBIDDEN, 0.0, 0.0, 0.0, 0.0, FORBIDDEN, 0.0, FORBIDDEN, FORBIDDEN, 8.0, 8.0, 0.0, FORBIDDEN,
    8.0, 16.0, 8.0, FORBIDDEN, 0.0, FORBIDDEN, FORBIDDEN, 4.0, FORBIDDEN, 8.0, 0.0, 0.0, 0.0, 4.0,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Reluctance([f32; COUNT]);

impl Reluctance {
    pub(crate) const COMMON: Reluctance = Reluctance(COMMON);

    pub(crate) const ANIMAL: Reluctance = Reluctance::COMMON
        .but(Footing::FireInNeighbor, 16.0)
        .but(Footing::Fire, FORBIDDEN);

    pub(crate) const fn but(mut self, footing: Footing, malus: f32) -> Self {
        self.0[footing as usize] = malus;
        self
    }

    pub(crate) fn of(&self, footing: Footing) -> f32 {
        self.0[footing as usize]
    }
}

fn door_of(state: i32, block: i32) -> Footing {
    if property_of(state, "open") == Some("true") {
        Footing::DoorOpen
    } else if block_has_tag(block, "minecraft:mob_interactable_doors") {
        Footing::DoorWoodClosed
    } else {
        Footing::DoorIronClosed
    }
}

fn is_burning(state: i32, block: i32, name: &str) -> bool {
    match name {
        "minecraft:magma_block" | "minecraft:lava_cauldron" => true,
        "minecraft:campfire" | "minecraft:soul_campfire" => {
            property_of(state, "lit") == Some("true")
        }
        _ => block_has_tag(block, "minecraft:fire"),
    }
}

fn read(state: i32) -> Footing {
    if is_air(state) {
        return Footing::Open;
    }
    let block = block_of_state(state);
    let name = state_to_block(state).name.as_str();
    let tagged = |tag: &str| block_has_tag(block, tag);
    let fluid = fluid_level(state).map(|level| level.kind);
    let shut_gate =
        || tagged("minecraft:fence_gates") && property_of(state, "open") != Some("true");
    match name {
        "minecraft:lily_pad" | "minecraft:big_dripleaf" => Footing::Trapdoor,
        "minecraft:powder_snow" => Footing::PowderSnow,
        "minecraft:cactus" | "minecraft:sweet_berry_bush" => Footing::Damaging,
        "minecraft:honey_block" => Footing::StickyHoney,
        "minecraft:cocoa" => Footing::Cocoa,
        "minecraft:wither_rose" => Footing::DamageCautious,
        _ if tagged("minecraft:trapdoors") => Footing::Trapdoor,
        _ if tagged("minecraft:speleothems") => Footing::DamageCautious,
        _ if fluid == Some(FluidKind::Lava) => Footing::Lava,
        _ if is_burning(state, block, name) => Footing::Fire,
        _ if tagged("minecraft:doors") => door_of(state, block),
        _ if tagged("minecraft:rails") => Footing::Rail,
        _ if tagged("minecraft:leaves") => Footing::Leaves,
        _ if tagged("minecraft:fences") || tagged("minecraft:walls") || shut_gate() => {
            Footing::Fence
        }
        _ if !is_walked_through(state) => Footing::Blocked,
        _ if fluid == Some(FluidKind::Water) => Footing::Water,
        _ => Footing::Open,
    }
}

#[derive(Debug, Clone, Copy)]
struct Tile {
    footing: Footing,
    top: f64,
}

fn tile(state: i32) -> &'static Tile {
    static TABLE: OnceLock<Vec<Tile>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let tile = |state: i32| Tile {
            footing: read(state),
            top: collision_boxes(state)
                .iter()
                .map(|part| part.max[1])
                .fold(0.0, f64::max),
        };
        (0..EXPECTED_STATE_COUNT).map(tile).collect()
    });
    usize::try_from(state)
        .ok()
        .and_then(|index| table.get(index))
        .unwrap_or(&table[0])
}

pub(crate) fn footing_of(state: i32) -> Footing {
    tile(state).footing
}

pub(crate) fn top_of(state: i32) -> f64 {
    tile(state).top
}

pub(crate) fn below([x, y, z]: [i32; 3]) -> [i32; 3] {
    [x, y - 1, z]
}

pub(crate) fn above([x, y, z]: [i32; 3]) -> [i32; 3] {
    [x, y + 1, z]
}

pub(crate) fn floor_of(terrain: &impl Terrain, at: [i32; 3]) -> f64 {
    let under = below(at);
    f64::from(under[1]) + top_of(terrain.state(under))
}

pub(crate) fn footing_at(terrain: &impl Terrain, at: [i32; 3]) -> Footing {
    let here = footing_of(terrain.state(at));
    if here != Footing::Open || at[1] <= WORLD_MIN_Y {
        return here;
    }
    match footing_of(terrain.state(below(at))) {
        Footing::Open | Footing::Water | Footing::Lava | Footing::Walkable => Footing::Open,
        under @ (Footing::Fire
        | Footing::Damaging
        | Footing::StickyHoney
        | Footing::DamageCautious) => under,
        Footing::PowderSnow => Footing::OnTopOfPowderSnow,
        Footing::Trapdoor => Footing::OnTopOfTrapdoor,
        _ => danger_around(terrain, at).unwrap_or(Footing::Walkable),
    }
}

fn danger_around(terrain: &impl Terrain, [x, y, z]: [i32; 3]) -> Option<Footing> {
    let around =
        (-1..=1).flat_map(|dx| (-1..=1).flat_map(move |dy| (-1..=1).map(move |dz| (dx, dy, dz))));
    around
        .filter(|&(dx, _, dz)| dx != 0 || dz != 0)
        .find_map(
            |(dx, dy, dz)| match footing_of(terrain.state([x + dx, y + dy, z + dz])) {
                Footing::Damaging => Some(Footing::DamagingInNeighbor),
                Footing::Fire | Footing::Lava => Some(Footing::FireInNeighbor),
                Footing::Water => Some(Footing::WaterBorder),
                Footing::DamageCautious => Some(Footing::DamageCautious),
                _ => None,
            },
        )
}
