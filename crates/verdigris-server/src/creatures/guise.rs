use verdigris_protocol::survival::{
    DATA_INDEX_AIR, DATA_INDEX_HEALTH, DATA_INDEX_LIVING_FLAGS, DATA_INDEX_SHARED_FLAGS,
    LIVING_FLAG_OFF_HAND, LIVING_FLAG_USING_ITEM, SHARED_FLAG_ON_FIRE,
};
use verdigris_protocol::{EntityDataValue, Pose};

use super::coat::{Attire, Coat};
use super::creature::Creature;
use super::fuse::Fuse;
use super::gear::Gear;
use super::species::Species;
use crate::vitals::MAX_AIR;

const POSE_INDEX: u8 = 6;
const FROST_INDEX: u8 = 7;
const HABIT_INDEX: u8 = 15;
const YOUNG_INDEX: u8 = 16;
const CLINGING_INDEX: u8 = 16;
const TREND_INDEX: u8 = 16;
const CHARGED_INDEX: u8 = 17;
const LIT_INDEX: u8 = 18;
const LOCKED_INDEX: u8 = 17;
const SOAKING_INDEX: u8 = 18;
const FREEZING_INDEX: u8 = 16;
const LEFT_HANDED: i8 = 2;
const FIERCE: i8 = 4;
const CLINGING: i8 = 1;
const UNSET_HEALTH: f32 = 1.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Guise {
    alight: bool,
    air: i32,
    frost: i32,
    dying: bool,
    using: i8,
    health: f32,
    young: bool,
    clings: bool,
    locked: bool,
    turning: bool,
    turning_index: u8,
    fuse: Fuse,
    pub(crate) gear: Gear,
    left_handed: bool,
    fierce: bool,
    attire: &'static Attire,
    coat: Coat,
}

impl Creature {
    fn using(&self) -> i8 {
        let hunt = &self.hunt;
        let busy = hunt.drawn.is_some() || hunt.lance.is_some();
        let flag = |on: bool, bit: u8| if on { bit as i8 } else { 0 };
        flag(busy, LIVING_FLAG_USING_ITEM) | flag(hunt.aside, LIVING_FLAG_OFF_HAND)
    }
}

fn turning_index(species: &Species) -> u8 {
    if species.habits.freezes {
        FREEZING_INDEX
    } else {
        SOAKING_INDEX
    }
}

impl Guise {
    pub(crate) fn plain(species: &'static Species) -> Self {
        Guise {
            alight: false,
            air: MAX_AIR,
            frost: 0,
            dying: false,
            using: 0,
            health: UNSET_HEALTH,
            young: false,
            clings: false,
            locked: false,
            turning: false,
            turning_index: turning_index(species),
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
            frost: creature.frost,
            dying: !creature.is_alive(),
            using: creature.using(),
            health: creature.health,
            young: creature.is_young(),
            clings: creature.clings,
            locked: creature.care.locked,
            turning: creature.fiend.is_turning(),
            turning_index: turning_index(creature.species),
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
                self.frost != before.frost,
                FROST_INDEX,
                EntityDataValue::VarInt(self.frost),
            ),
            (
                self.using != before.using,
                DATA_INDEX_LIVING_FLAGS,
                EntityDataValue::Byte(self.using),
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
                self.turning_index,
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
    use super::super::gear::{MAIN_HAND, OFF_HAND};
    use super::super::lance::Lance;
    use super::super::outfit::piece;
    use super::super::random::Random;
    use super::super::species::{SKELETON, ZOMBIE};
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

    #[test]
    fn l_arc_tendu_dit_sa_main_et_la_garde_une_fois_relache() {
        for (hand, tense, loose) in [(MAIN_HAND, 1, 0), (OFF_HAND, 3, 2)] {
            let mut skeleton = Creature::new(&SKELETON, [0.5; 3], 0.0, Random::seeded(1));
            skeleton.wear(hand, piece("bow"));
            let mut before = Guise::of(&skeleton);
            for (draws, told) in [(true, tense), (false, loose), (true, tense)] {
                skeleton.hunt.drawn = None;
                if draws {
                    skeleton.draw();
                }
                let now = Guise::of(&skeleton);
                let told = (8, EntityDataValue::Byte(told));
                assert_eq!(now.changes(&before), [told], "{hand}");
                before = now;
            }
        }
    }

    #[test]
    fn le_gel_se_montre_a_l_index_sept() {
        let mut zombie = Creature::new(&ZOMBIE, [0.5; 3], 0.0, Random::seeded(1));
        let calm = Guise::of(&zombie);
        zombie.frost = 97;
        let numb = Guise::of(&zombie);
        assert_eq!(numb.changes(&calm), [(7, EntityDataValue::VarInt(97))]);
        assert_eq!(calm.changes(&numb), [(7, EntityDataValue::VarInt(0))]);
    }

    #[test]
    fn la_conversion_se_montre_a_l_index_de_l_espece() {
        for (species, index) in [(&ZOMBIE, 18), (&SKELETON, 16)] {
            let mut one = Creature::new(species, [0.5; 3], 0.0, Random::seeded(1));
            let calm = Guise::of(&one);
            one.fiend.turning = 300;
            let told = Guise::of(&one).changes(&calm);
            assert_eq!(told, [(index, EntityDataValue::Bool(true))]);
        }
    }
}
