use verdigris_protocol::collision::Aabb;

use super::super::creature::Creature;
use super::{Creatures, Store};

impl Store {
    pub(super) fn slot_of(&self, id: i32) -> Option<usize> {
        let sought = |link: &super::Link| !link.gone && link.presence.id() == id;
        self.links.iter().position(sought)
    }
}

impl Creatures {
    pub(crate) fn bounds_of(&self, id: i32) -> Option<Aabb> {
        let store = self.lock();
        store.herd.get(store.slot_of(id)?).map(Creature::bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_creature_se_vise_par_son_identifiant() {
        let creatures = Creatures::new();
        let spawn = |name: &str, x: f64| creatures.spawn(name, [x, 64.0, 0.5]).unwrap();
        let (cow, hen) = (spawn("minecraft:cow", 0.5), spawn("minecraft:chicken", 4.5));
        let sides = |id: i32| {
            let bounds = creatures.bounds_of(id)?;
            Some([0, 1, 2].map(|axis| (bounds.max[axis] - bounds.min[axis]) as f32))
        };
        assert_eq!(sides(cow), Some([0.9, 1.4, 0.9]));
        assert_eq!(sides(hen), Some([0.4, 0.7, 0.4]));
        assert_eq!(creatures.bounds_of(hen).unwrap().min[1], 64.0);
        creatures.lock().herd.get_mut(0).unwrap().age = -1;
        assert_eq!(sides(cow), Some([0.45, 0.7, 0.45]));
        assert_eq!(sides(cow.max(hen) + 1), None);
        creatures.lock().links[0].gone = true;
        assert_eq!(sides(cow), None);
        assert!(sides(hen).is_some());
    }
}
