use crate::dice::Dice;
use crate::enchants::Enchants;
use crate::player::ItemSlot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Worn {
    Untouched,
    Scratched,
    Broken,
}

pub fn wear(place: &mut Option<ItemSlot>, points: i32, dice: &mut dyn Dice) -> Worn {
    let Some(item) = place.as_mut() else {
        return Worn::Untouched;
    };
    if !item.components.is_damageable(item.item) {
        return Worn::Untouched;
    }
    let points = Enchants::of(Some(item)).spared(item.item, points, dice);
    if points <= 0 {
        return Worn::Untouched;
    }
    let damage = item.components.damage().saturating_add(points);
    if damage < item.components.max_damage(item.item) {
        item.components = item.components.with_damage(damage);
        return Worn::Scratched;
    }
    item.count -= 1;
    item.components = item.components.with_damage(0);
    if item.count <= 0 {
        *place = None;
    }
    Worn::Broken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dice::tests::{Draw, Script};
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::{item_id_of_name, tool_of};

    fn item(name: &str, damage: i32, levels: &[(&str, i32)]) -> Option<ItemSlot> {
        let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        let mut slot = enchanted(id, levels);
        slot.components = slot.components.with_damage(damage);
        Some(slot)
    }

    #[test]
    fn usure_puis_casse() {
        let mut dice = Script::default();
        let mut sword = item("wooden_sword", 57, &[]);
        assert_eq!(wear(&mut sword, 1, &mut dice), Worn::Scratched);
        assert_eq!(sword.as_ref().unwrap().components.damage(), 58);
        assert_eq!(wear(&mut sword, 1, &mut dice), Worn::Broken);
        assert_eq!(sword, None);
        assert_eq!(wear(&mut sword, 1, &mut dice), Worn::Untouched);
    }

    #[test]
    fn objet_sans_durabilite_et_solidite() {
        let mut dice = Script::of([Draw::Float(0.1)]);
        let mut stick = item("stick", 0, &[]);
        assert_eq!(wear(&mut stick, 5, &mut dice), Worn::Untouched);
        let mut sword = item("iron_sword", 3, &[("unbreaking", 1)]);
        assert_eq!(wear(&mut sword, 1, &mut dice), Worn::Untouched);
        assert_eq!(sword.unwrap().components.damage(), 3);
        assert!(dice.0.is_empty());
    }

    #[test]
    fn outil_qui_casse_un_bloc() {
        let mut dice = Script::default();
        for (name, damage) in [("iron_pickaxe", 1), ("iron_sword", 2)] {
            let mut tool = item(name, 10, &[("efficiency", 5)]);
            let points = tool_of(tool.as_ref().unwrap().item)
                .unwrap()
                .damage_per_block;
            assert_eq!(wear(&mut tool, points, &mut dice), Worn::Scratched);
            assert_eq!(tool.unwrap().components.damage(), 10 + damage, "{name}");
        }
        let mut spared = item("iron_pickaxe", 10, &[("unbreaking", 3)]);
        let mut dice = Script::of([Draw::Float(0.74), Draw::Float(0.75)]);
        assert_eq!(wear(&mut spared, 1, &mut dice), Worn::Untouched);
        assert_eq!(wear(&mut spared, 1, &mut dice), Worn::Scratched);
    }

    #[test]
    fn pile_de_plusieurs_objets_usables() {
        let mut dice = Script::default();
        let mut swords = item("wooden_sword", 58, &[]).map(|slot| slot.with_count(2));
        assert_eq!(wear(&mut swords, 1, &mut dice), Worn::Broken);
        let left = swords.unwrap();
        assert_eq!((left.count, left.components.damage()), (1, 0));
    }
}
