use verdigris_protocol::survival::{
    DATA_INDEX_AIR, DATA_INDEX_HEALTH, DATA_INDEX_SHARED_FLAGS, SHARED_FLAG_ON_FIRE,
};
use verdigris_protocol::{EntityDataValue, Pose};

use super::creature::Creature;
use crate::vitals::MAX_AIR;

const POSE_INDEX: u8 = 6;
const YOUNG_INDEX: u8 = 16;
const UNSET_HEALTH: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Guise {
    alight: bool,
    air: i32,
    dying: bool,
    health: f32,
    young: bool,
}

impl Guise {
    pub(crate) const PLAIN: Guise = Guise {
        alight: false,
        air: MAX_AIR,
        dying: false,
        health: UNSET_HEALTH,
        young: false,
    };

    pub(crate) fn of(creature: &Creature) -> Self {
        Guise {
            alight: creature.burning > 0,
            air: creature.air,
            dying: !creature.is_alive(),
            health: creature.health,
            young: creature.is_young(),
        }
    }

    pub(crate) fn changes(&self, before: &Guise) -> Vec<(u8, EntityDataValue)> {
        let flags = if self.alight { SHARED_FLAG_ON_FIRE } else { 0 };
        let pose = if self.dying {
            Pose::Dying
        } else {
            Pose::Standing
        };
        [
            (
                self.alight != before.alight,
                DATA_INDEX_SHARED_FLAGS,
                EntityDataValue::Byte(flags as i8),
            ),
            (
                self.air != before.air,
                DATA_INDEX_AIR,
                EntityDataValue::VarInt(self.air),
            ),
            (
                self.dying != before.dying,
                POSE_INDEX,
                EntityDataValue::Pose(pose),
            ),
            (
                self.health != before.health,
                DATA_INDEX_HEALTH,
                EntityDataValue::Float(self.health),
            ),
            (
                self.young != before.young,
                YOUNG_INDEX,
                EntityDataValue::Bool(self.young),
            ),
        ]
        .into_iter()
        .filter_map(|(changed, index, value)| changed.then_some((index, value)))
        .collect()
    }
}
