use std::collections::HashMap;

use verdigris_protocol::collision::Aabb;

use super::creature::Creature;
use crate::item_physics::cell;

const MARGIN: f64 = 2.0;

#[derive(Debug, Clone, Copy)]
struct Place {
    slot: usize,
    bounds: Aabb,
}

#[derive(Debug, Clone, Copy, Eq)]
pub(crate) struct Kin {
    pub(crate) slot: usize,
    pub(crate) id: i32,
}

impl Kin {
    pub(crate) fn unplaced(id: i32) -> Self {
        Kin {
            slot: usize::MAX,
            id,
        }
    }
}

impl PartialEq for Kin {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Herd {
    slots: Vec<Option<Box<Creature>>>,
    homes: Vec<[i32; 3]>,
    sections: HashMap<[i32; 3], Vec<Place>>,
    kinds: Vec<&'static str>,
}

fn section(pos: [f64; 3]) -> [i32; 3] {
    pos.map(|side| cell(side) >> 4)
}

fn spread(low: f64, high: f64) -> std::ops::RangeInclusive<i32> {
    cell(low - MARGIN) >> 4..=cell(high + MARGIN) >> 4
}

fn wrapped(range: std::ops::RangeInclusive<i32>) -> impl Iterator<Item = i32> + Clone {
    let positive = range.clone().filter(|side| *side >= 0);
    let negative = range.filter(|side| *side < 0);
    positive.chain(negative)
}

impl Herd {
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn add(&mut self, creature: Creature) -> usize {
        let slot = self.slots.len();
        let home = section(creature.pos);
        if !self.has_any(&[creature.species.name]) {
            self.kinds.push(creature.species.name);
        }
        self.sections.entry(home).or_default().push(Place {
            slot,
            bounds: creature.bounds(),
        });
        self.slots.push(Some(Box::new(creature)));
        self.homes.push(home);
        slot
    }

    pub(crate) fn has_any(&self, kinds: &[&str]) -> bool {
        self.kinds.iter().any(|kind| kinds.contains(kind))
    }

    pub(crate) fn get(&self, slot: usize) -> Option<&Creature> {
        self.slots.get(slot)?.as_deref()
    }

    pub(crate) fn get_mut(&mut self, slot: usize) -> Option<&mut Creature> {
        self.slots.get_mut(slot)?.as_deref_mut()
    }

    pub(crate) fn find(&self, kin: &mut Kin) -> Option<&Creature> {
        if self.get(kin.slot).is_none_or(|one| one.id != kin.id) {
            let same =
                |one: &Option<Box<Creature>>| one.as_ref().is_some_and(|one| one.id == kin.id);
            kin.slot = self.slots.iter().position(same)?;
        }
        self.get(kin.slot)
    }

    pub(crate) fn take(&mut self, slot: usize) -> Option<Box<Creature>> {
        self.slots.get_mut(slot)?.take()
    }

    pub(crate) fn put_back(&mut self, slot: usize, creature: Box<Creature>) {
        self.settle(slot, &creature);
        self.slots[slot] = Some(creature);
    }

    pub(crate) fn settle(&mut self, slot: usize, creature: &Creature) {
        let home = section(creature.pos);
        let bounds = creature.bounds();
        if self.homes[slot] == home {
            let place = self
                .sections
                .get_mut(&home)
                .and_then(|places| places.iter_mut().find(|place| place.slot == slot));
            if let Some(place) = place {
                place.bounds = bounds;
            }
            return;
        }
        self.leave(slot);
        self.homes[slot] = home;
        self.sections
            .entry(home)
            .or_default()
            .push(Place { slot, bounds });
    }

    fn leave(&mut self, slot: usize) {
        let home = self.homes[slot];
        if let Some(places) = self.sections.get_mut(&home) {
            places.retain(|place| place.slot != slot);
            if places.is_empty() {
                self.sections.remove(&home);
            }
        }
    }

    pub(crate) fn retain(&mut self, mut keeps: impl FnMut(usize) -> bool) {
        let mut moved = vec![None; self.slots.len()];
        let mut kept = 0;
        for (slot, target) in moved.iter_mut().enumerate() {
            if keeps(slot) {
                *target = Some(kept);
                self.slots.swap(kept, slot);
                self.homes.swap(kept, slot);
                kept += 1;
            }
        }
        self.slots.truncate(kept);
        for creature in self.slots.iter_mut().flatten() {
            creature.saddle.follow(&moved);
        }
        self.homes.truncate(kept);
        self.sections.retain(|_, places| {
            places.retain_mut(|place| match moved[place.slot] {
                Some(slot) => {
                    place.slot = slot;
                    true
                }
                None => false,
            });
            !places.is_empty()
        });
    }

    pub(crate) fn in_order(&self) -> Vec<usize> {
        let mut homes: Vec<_> = self.sections.iter().collect();
        homes.sort_by_key(|([x, y, z], _)| (*x, *z as u32, *y as u32));
        let places = homes.into_iter().flat_map(|(_, places)| places);
        places.map(|place| place.slot).collect()
    }

    pub(crate) fn around(&self, area: &Aabb, found: &mut Vec<usize>) {
        found.clear();
        for x in spread(area.min[0], area.max[0]) {
            for z in wrapped(spread(area.min[2], area.max[2])) {
                for y in wrapped(spread(area.min[1], area.max[1])) {
                    let Some(places) = self.sections.get(&[x, y, z]) else {
                        continue;
                    };
                    let touching = places.iter().filter(|place| place.bounds.intersects(area));
                    found.extend(touching.map(|place| place.slot));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::random::Random;
    use super::super::species::COW;
    use super::*;

    fn cow(x: f64, z: f64) -> Creature {
        Creature::new(&COW, [x, 64.0, z], 0.0, Random::seeded(0))
    }

    fn found(herd: &Herd, half: f64) -> Vec<usize> {
        let area = Aabb {
            min: [-half, 64.0, -half],
            max: [half, 65.0, half],
        };
        let mut slots = Vec::new();
        herd.around(&area, &mut slots);
        slots
    }

    #[test]
    fn les_sections_negatives_en_z_passent_apres_les_positives() {
        let mut herd = Herd::default();
        herd.add(cow(1.0, -1.0));
        herd.add(cow(1.0, 1.0));
        herd.add(cow(-1.0, 2.0));
        herd.add(cow(1.0, 3.0));
        assert_eq!(found(&herd, 5.0), [2, 1, 3, 0]);
        assert_eq!(herd.in_order(), [2, 1, 3, 0]);
    }

    #[test]
    fn une_creature_qui_change_de_section_arrive_en_dernier() {
        let mut herd = Herd::default();
        for x in [1.0, 17.0, 3.0] {
            herd.add(cow(x, 1.0));
        }
        assert_eq!(found(&herd, 5.0), [0, 2]);
        for x in [17.0, 1.0] {
            let mut first = herd.take(0).unwrap();
            first.pos[0] = x;
            herd.put_back(0, first);
        }
        assert_eq!(found(&herd, 5.0), [2, 0]);
        assert_eq!(herd.in_order(), [2, 0, 1]);
        herd.retain(|slot| slot != 1);
        assert_eq!(herd.len(), 2);
        assert_eq!(found(&herd, 5.0), [1, 0]);
        assert_eq!(herd.get(1).unwrap().pos[0], 3.0);
    }
}
