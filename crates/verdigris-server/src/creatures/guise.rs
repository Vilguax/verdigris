use verdigris_protocol::survival::{
    DATA_INDEX_AIR, DATA_INDEX_HEALTH, DATA_INDEX_LIVING_FLAGS, DATA_INDEX_SHARED_FLAGS,
    LIVING_FLAG_USING_ITEM, SHARED_FLAG_ON_FIRE,
};
use verdigris_protocol::{EntityDataValue, Pose};

use super::coat::{Attire, Coat};
use super::creature::Creature;
use super::fuse::Fuse;
use super::gear::Gear;
use super::species::Species;
use crate::vitals::MAX_AIR;

const POSE_INDEX: u8 = 6;
const HABIT_INDEX: u8 = 15;
const YOUNG_INDEX: u8 = 16;
const CLINGING_INDEX: u8 = 16;
const TREND_INDEX: u8 = 16;
const CHARGED_INDEX: u8 = 17;
const LIT_INDEX: u8 = 18;
const LOCKED_INDEX: u8 = 17;
const TURNING_INDEX: u8 = 18;
const LEFT_HANDED: i8 = 2;
const FIERCE: i8 = 4;
const CLINGING: i8 = 1;
const UNSET_HEALTH: f32 = 1.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Guise {
    alight: bool,
    air: i32,
    dying: bool,
    couched: bool,
    health: f32,
    young: bool,
    clings: bool,
    locked: bool,
    turning: bool,
    fuse: Fuse,
    pub(crate) gear: Gear,
    left_handed: bool,
    fierce: bool,
    attire: &'static Attire,
    coat: Coat,
}

impl Guise {
    pub(crate) fn plain(species: &'static Species) -> Self {
        Guise {
            alight: false,
            air: MAX_AIR,
            dying: false,
            couched: false,
            health: UNSET_HEALTH,
            young: false,
            clings: false,
            locked: false,
            turning: false,
            fuse: Fuse::default(),
            gear: Gear::default(),
            left_handed: false,
            fierce: false,
            attire: &species.attire,
            coat: species.attire.plain(),
        }
    }

    pub(crate) fn of(creature: &Creature) -> Self {
        Guise {
            alight: creature.burning > 0,
            air: creature.air,
            dying: !creature.is_alive(),
            couched: creature.hunt.lance.is_some(),
            health: creature.health,
            young: creature.is_young(),
            clings: creature.clings,
            locked: creature.care.locked,
            turning: creature.fiend.is_turning(),
            fuse: Fuse {
                swelling: 0,
                ..creature.fuse
            },
            gear: creature.gear.clone(),
            left_handed: creature.marks.left_handed,
            fierce: creature.hunt.fierce,
            attire: &creature.species.attire,
            coat: creature.marks.coat,
        }
    }

    fn habits(&self) -> i8 {
        let left = if self.left_handed { LEFT_HANDED } else { 0 };
        left | if self.fierce { FIERCE } else { 0 }
    }

    pub(crate) fn changes(&self, before: &Guise) -> Vec<(u8, EntityDataValue)> {
        let flags = if self.alight { SHARED_FLAG_ON_FIRE } else { 0 };
        let pose = if self.dying {
            Pose::Dying
        } else {
            Pose::Standing
        };
        let using = if self.couched {
            LIVING_FLAG_USING_ITEM
        } else {
            0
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
                self.couched != before.couched,
                DATA_INDEX_LIVING_FLAGS,
                EntityDataValue::Byte(using as i8),
            ),
            (
                self.health != before.health,
                DATA_INDEX_HEALTH,
                EntityDataValue::Float(self.health),
            ),
            (
                self.habits() != before.habits(),
                HABIT_INDEX,
                EntityDataValue::Byte(self.habits()),
            ),
            (
                self.young != before.young,
                YOUNG_INDEX,
                EntityDataValue::Bool(self.young),
            ),
            (
                self.clings != before.clings,
                CLINGING_INDEX,
                EntityDataValue::Byte(if self.clings { CLINGING } else { 0 }),
            ),
            (
                self.locked != before.locked,
                LOCKED_INDEX,
                EntityDataValue::Bool(self.locked),
            ),
            (
                self.turning != before.turning,
                TURNING_INDEX,
                EntityDataValue::Bool(self.turning),
            ),
            (
                self.fuse.trend != before.fuse.trend,
                TREND_INDEX,
                EntityDataValue::VarInt(self.fuse.trend),
            ),
            (
                self.fuse.charged != before.fuse.charged,
                CHARGED_INDEX,
                EntityDataValue::Bool(self.fuse.charged),
            ),
            (
                self.fuse.lit != before.fuse.lit,
                LIT_INDEX,
                EntityDataValue::Bool(self.fuse.lit),
            ),
        ]
        .into_iter()
        .filter_map(|(changed, index, value)| changed.then_some((index, value)))
        .chain(self.worn(before))
        .collect()
    }

    fn worn(&self, before: &Guise) -> impl Iterator<Item = (u8, EntityDataValue)> {
        let old = before.attire.data(&before.coat);
        let new = self.attire.data(&self.coat);
        new.into_iter()
            .zip(old)
            .filter_map(|(new, old)| new.filter(|_| new != old))
    }
}

#[cfg(test)]
mod tests {
    use super::super::lance::Lance;
    use super::super::random::Random;
    use super::super::species::ZOMBIE;
    use super::*;

    #[test]
    fn la_lance_couchee_et_les_bras_leves_se_montrent() {
        let mut zombie = Creature::new(&ZOMBIE, [0.5, 64.0, 0.5], 0.0, Random::seeded(1));
        zombie.marks.left_handed = true;
        let calm = Guise::of(&zombie);
        zombie.hunt.lance = Some(Lance::default());
        zombie.hunt.fierce = true;
        let armed = Guise::of(&zombie);
        let byte = |index, value| (index, EntityDataValue::Byte(value));
        assert_eq!(armed.changes(&calm), [byte(8, 1), byte(15, 6)]);
        assert_eq!(calm.changes(&armed), [byte(8, 0), byte(15, 2)]);
    }
}
