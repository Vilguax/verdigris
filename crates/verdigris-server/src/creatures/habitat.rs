use std::sync::LazyLock;

use verdigris_protocol::collision::is_full_collision;
use verdigris_protocol::physics_tables::{fluid_state, is_face_sturdy, light_emission};
use verdigris_protocol::spawns::SpawnGroup;
use verdigris_protocol::{BlockPos, Direction};

use super::random::Dice;
use super::terrain::{Touch, traits};
use crate::simulation::growth::kinds::Kinds;
use crate::simulation::level::Level;
use crate::simulation::light::Reading;

const DAZZLING: u8 = 14;
const GRAZING_LIGHT: u8 = 9;
const SKY_VEIL: i32 = 32;
const DIMMEST: i32 = 8;

static BARRED: LazyLock<Kinds> = LazyLock::new(|| {
    Kinds::of(&[
        "#prevent_mob_spawning_inside",
        "#fire",
        "lava_cauldron",
        "magma_block",
        "wither_rose",
        "sweet_berry_bush",
        "cactus",
        "powder_snow",
        "redstone_wire",
        "redstone_torch",
        "redstone_wall_torch",
        "lever",
        "#buttons",
        "#pressure_plates",
        "repeater",
        "comparator",
        "daylight_detector",
        "tripwire_hook",
        "trapped_chest",
        "lectern",
        "sculk_sensor",
        "calibrated_sculk_sensor",
        "#lightning_rods",
    ])
});

static PASTURE: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#animals_spawnable_on"]));

fn is_free(state: u16) -> bool {
    let id = i32::from(state);
    !is_full_collision(id)
        && fluid_state(id).is_none()
        && !BARRED.has(state)
        && !matches!(traits(id).touch, Touch::Embers(_))
}

pub(crate) fn has_room(level: &mut Level<'_>, feet: BlockPos) -> bool {
    let below = i32::from(level.state(feet.offset(0, -1, 0)));
    is_face_sturdy(below, Direction::Up)
        && light_emission(below) < DAZZLING
        && is_free(level.state(feet))
        && is_free(level.state(feet.offset(0, 1, 0)))
}

pub(crate) fn is_pasture(level: &mut Level<'_>, feet: BlockPos) -> bool {
    PASTURE.has(level.state(feet.offset(0, -1, 0))) && level.lit(feet, Reading::Raw, GRAZING_LIGHT)
}

pub(crate) fn is_dark(
    level: &mut Level<'_>,
    feet: BlockPos,
    gloom: u8,
    dice: &mut impl Dice,
) -> bool {
    let veil = dice.bounded(SKY_VEIL) as u8;
    if level.lit(feet, Reading::Raw, veil + 1) || level.lit(feet, Reading::Block, 1) {
        return false;
    }
    let most = dice.bounded(DIMMEST) as u8;
    let usual = std::mem::replace(&mut level.sky.darkness, gloom);
    let lit = level.lit(feet, Reading::Local, most + 1);
    level.sky.darkness = usual;
    !lit
}

pub(crate) fn choose<'a>(groups: &'a [SpawnGroup], dice: &mut impl Dice) -> Option<&'a SpawnGroup> {
    let whole = groups.iter().map(|group| group.weight).sum::<i32>();
    if whole <= 0 {
        return None;
    }
    let mut left = dice.bounded(whole);
    groups.iter().find(|group| {
        left -= group.weight;
        left < 0
    })
}

pub(crate) fn head_count(group: &SpawnGroup, dice: &mut impl Dice) -> i32 {
    if group.least == group.most {
        group.least
    } else {
        group.least + dice.bounded(group.most - group.least + 1)
    }
}
