use verdigris_protocol::nbtfile::{Compound, Tag};

use super::creature::Creature;

pub(crate) const SADDLE: &str = "minecraft:saddle";
const PLACE: &str = "saddle";
const EQUIPMENT: &str = "equipment";
const DROP_CHANCES: &str = "drop_chances";
const USUAL_CHANCE: f32 = 0.085;
const CERTAIN: f32 = 1.0;
const LOOTING_CHANCE: f32 = 0.01;
const GIVEN_CHANCE: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Saddle {
    pub(crate) chance: f32,
}

impl Creature {
    pub(crate) fn shed_saddle(&mut self, looting: i32) -> bool {
        let Some(Saddle { chance }) = self.saddle else {
            return false;
        };
        if chance == 0.0 || (self.credit.is_none() && chance <= CERTAIN) {
            return false;
        }
        let falls = self.dice.float() < chance + LOOTING_CHANCE * looting as f32;
        if falls {
            self.saddle = None;
        }
        falls
    }
}

fn slot(root: &mut Compound, key: &str) -> Option<Tag> {
    let Some(Tag::Compound(mut slots)) = root.remove(key) else {
        return None;
    };
    let found = slots.remove(PLACE);
    if !slots.is_empty() {
        root.set(key, Tag::Compound(slots));
    }
    found
}

fn fill(root: &mut Compound, rest: &Compound, key: &str, tag: Tag) {
    let mut slots = Compound::new();
    slots.set(PLACE, tag);
    if let Some(others) = rest.get(key).and_then(Tag::as_compound) {
        slots.fill_from(others.clone());
    }
    root.set(key, Tag::Compound(slots));
}

impl Saddle {
    pub(crate) const GIVEN: Self = Saddle {
        chance: GIVEN_CHANCE,
    };

    pub(crate) fn read(root: &mut Compound) -> Option<Self> {
        let chance = slot(root, DROP_CHANCES).and_then(|chance| chance.as_f64());
        let worn = slot(root, EQUIPMENT)?;
        let name = worn.as_compound()?.get("id")?.as_text()?;
        (name == SADDLE).then_some(Saddle {
            chance: chance.map_or(USUAL_CHANCE, |chance| chance as f32),
        })
    }

    pub(crate) fn write(self, root: &mut Compound, rest: &Compound) {
        let mut worn = Compound::new();
        worn.set("id", Tag::text(SADDLE));
        worn.set("count", Tag::Int(1));
        fill(root, rest, EQUIPMENT, Tag::Compound(worn));
        if self.chance != USUAL_CHANCE {
            fill(root, rest, DROP_CHANCES, Tag::Float(self.chance));
        }
    }
}
