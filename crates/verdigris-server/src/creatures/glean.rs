use std::cmp::{Ordering, Reverse};

use verdigris_protocol::combat_tables::{WornSlot, combat_traits};

use super::creature::{Creature, Note};
use super::drives::Lure;
use super::gear::{MAIN_HAND, Piece, WORN};
use super::scene::Scene;
use super::terrain::Terrain;
use crate::attributes::{Attribute, Attributes};
use crate::enchants::{Enchant, Enchants};
use crate::player::ItemSlot;
use crate::rules::Rule;

const REACH: [f64; 3] = [1.0, 0.0, 1.0];
const SPARED: f32 = 0.1;
const EGGS: Lure = Lure::Tag("minecraft:eggs");

fn worth(item: &ItemSlot, place: WornSlot, attribute: Attribute) -> f64 {
    let mut worn = Attributes::with_bases(&[(attribute, 0.0)]);
    worn.equip(place, Some(item));
    worn.value(attribute)
}

fn is_finer(new: &ItemSlot, old: &ItemSlot) -> bool {
    let rank = |item: &ItemSlot| {
        let wear = Reverse(item.components.damage());
        (Enchants::count_on(item), wear, item.is_named())
    };
    rank(new) > rank(old)
}

fn is_better(new: &ItemSlot, old: &ItemSlot, place: WornSlot, prefers: Option<Lure>) -> bool {
    let liked = |item: &ItemSlot| prefers.is_some_and(|lure| lure.tempts(item.item));
    if liked(new) != liked(old) {
        return liked(new);
    }
    let merits: &[Attribute] = match place {
        WornSlot::OffHand => return false,
        WornSlot::MainHand => &[Attribute::AttackDamage],
        _ if Enchants::of(Some(old)).level(Enchant::BindingCurse) > 0 => return false,
        _ => &[Attribute::Armor, Attribute::ArmorToughness],
    };
    let gaps = merits.iter().map(|&merit| {
        let [new, old] = [new, old].map(|item| worth(item, place, merit));
        new.total_cmp(&old)
    });
    let gap = gaps.into_iter().find(|gap| gap.is_ne());
    gap.map_or_else(|| is_finer(new, old), Ordering::is_gt)
}

impl Creature {
    fn shuns(&self, item: i32) -> bool {
        let jockey = self.is_small() && self.saddle.mount.is_some();
        let shuns = [self.species.habits.shuns, jockey.then_some(EGGS)];
        shuns.into_iter().flatten().any(|lure| lure.tempts(item))
    }

    pub(crate) fn glean<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) {
        if !self.marks.loots || !scene.moment.rules.allows(Rule::MobGriefing) {
            return;
        }
        let area = self.bounds().inflate(REACH);
        for (id, found) in scene.litter.loose(&area) {
            if !self.shuns(found.item) {
                self.pick_up(scene, id, &found);
            }
        }
    }

    fn pick_up<T: Terrain>(&mut self, scene: &mut Scene<'_, T>, id: i32, found: &ItemSlot) {
        let clothing = combat_traits(found.item, &found.components).equippable;
        let own = clothing.as_ref().map_or(Some(MAIN_HAND), |clothing| {
            WORN.iter().position(|&worn| clothing.fits(worn))
        });
        let Some(own) = own else {
            return;
        };
        let suits = |place: usize| {
            let worn = self.gear.at(place);
            let prefers = self.species.habits.prefers;
            worn.is_none_or(|old| is_better(found, &old.item, WORN[place], prefers))
        };
        let place = if suits(own) {
            own
        } else if !WORN[own].is_hand() && self.gear.at(MAIN_HAND).is_none() {
            MAIN_HAND
        } else {
            return;
        };
        let count = if WORN[place].is_hand() {
            found.count
        } else {
            1
        };
        let Some(taken) = scene.litter.seize(id, self.id, count) else {
            return;
        };
        if let Some(old) = self.gear.at(place)
            && (self.dice.float() - SPARED).max(0.0) < old.chance
        {
            let stack = old.item.clone().into();
            scene.notes.push(Note::Drop {
                at: self.pos,
                stack,
            });
        }
        self.wear(place, Some(Piece::given(taken)));
        self.care.kept = true;
        if let Some(clothing) = clothing.filter(|_| place == own) {
            scene.notes.push(Note::Clad(clothing.sound));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use verdigris_protocol::{component_type_id, item_id_of_name, item_name_of_id};

    use super::super::gear::{HEAD, PLACES};
    use super::super::replay::Life;
    use super::super::stage::Stage;
    use super::*;
    use crate::enchants::tests::enchanted;

    const PICKUPS: &str = include_str!("../../../../tests-data/zombie-pickups.json");
    const ARCHERS: &str = include_str!("../../../../tests-data/skeleton-pickups.json");
    const NEAR: [f64; 3] = [0.9, 64.0, 0.9];

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).expect(name)
    }

    fn name(item: i32) -> &'static str {
        item_name_of_id(item)
            .unwrap()
            .trim_start_matches("minecraft:")
    }

    fn some(name: &str, count: i32, wear: i32) -> ItemSlot {
        let mut item = ItemSlot::new(id(name), count);
        if wear > 0 {
            item.components = item.components.with_damage(wear);
        }
        item
    }

    fn collector(worn: &[(usize, ItemSlot)]) -> Life<Stage> {
        equipped("zombie", worn)
    }

    fn equipped(kind: &str, worn: &[(usize, ItemSlot)]) -> Life<Stage> {
        let mut life = Life::bare(kind, [0.5, 64.0, 0.5]);
        life.creature.marks.loots = true;
        for (place, item) in worn {
            life.creature.wear(*place, Some(Piece::usual(item.clone())));
        }
        life
    }

    fn told(life: &Life<Stage>) -> String {
        let worn = PLACES.iter().enumerate().filter_map(|(place, label)| {
            let Piece { item, chance } = life.creature.gear.at(place)?;
            let wear = item.components.damage();
            Some(format!(
                "{label}:{}:{}:{wear}:{chance:?}",
                item.count,
                name(item.item)
            ))
        });
        let worn: Vec<String> = worn.collect();
        let kept = if life.creature.care.kept { "P" } else { "" };
        format!("{},{kept}", worn.join(","))
    }

    fn left(life: &Life<Stage>) -> Vec<String> {
        let dropped = life.notes.iter().filter_map(|note| match note {
            Note::Drop { stack, .. } => Some(stack.clone()),
            _ => None,
        });
        let around = life.litter.stacks().into_iter().chain(dropped);
        let around = around.filter_map(crate::item_slot::slot_of);
        let mut around: Vec<String> = around
            .map(|item| format!("{} {}", item.count, name(item.item)))
            .collect();
        around.sort();
        around
    }

    #[test]
    fn les_19_ramassages_releves_sont_retrouves() {
        assert_eq!(gather("zombie", PICKUPS), 16);
        assert_eq!(gather("skeleton", ARCHERS), 3);
    }

    fn gather(kind: &str, source: &str) -> usize {
        let data: Value = serde_json::from_str(source).unwrap();
        let cases = data["pickups"].as_array().unwrap();
        for case in cases {
            let worn: Vec<(usize, ItemSlot)> = [MAIN_HAND, HEAD]
                .into_iter()
                .enumerate()
                .filter_map(|(rank, place)| Some((place, some(case[rank].as_str()?, 1, 0))))
                .collect();
            let mut life = equipped(kind, &worn);
            for found in case[2].as_array().unwrap() {
                let [count, wear] = [1, 2].map(|rank| found[rank].as_i64().unwrap() as i32);
                let item = some(found[0].as_str().unwrap(), count, wear);
                life.litter.lay(NEAR, item.into());
            }
            let (kept, around) = (case[3].as_str().unwrap(), &case[4]);
            let falls = case[0].as_str().is_some_and(|held| {
                let fallen = json!(format!("1 {held}"));
                !kept.contains(held) && around.as_array().unwrap().contains(&fallen)
            });
            life.creature.dice = (0..)
                .map(super::super::random::Random::seeded)
                .find(|dice| (dice.clone().float() < 0.185) == falls)
                .unwrap();
            life.glean();
            assert_eq!(told(&life), kept, "{case}");
            assert_eq!(json!(left(&life)), *around, "{case}");
        }
        cases.len()
    }

    #[test]
    fn un_squelette_prefere_l_arc_et_refuse_toute_lance() {
        for (held, found, taken) in [
            (None, "iron_spear", false),
            (None, "wooden_spear", false),
            (None, "iron_sword", true),
            (Some("netherite_sword"), "bow", true),
            (Some("bow"), "netherite_sword", false),
            (Some("stick"), "crossbow", false),
            (Some("bow"), "bow", false),
        ] {
            let worn = held.map(|held| (MAIN_HAND, some(held, 1, 0)));
            let mut life = equipped("skeleton", worn.as_slice());
            life.litter.lay(NEAR, some(found, 1, 0).into());
            life.glean();
            assert_eq!(life.creature.care.kept, taken, "{held:?} {found}");
        }
    }

    fn named(item: ItemSlot) -> ItemSlot {
        let ty = component_type_id("minecraft:custom_name").unwrap();
        let components = item.components.with(ty, vec![8, 0, 1, b'A']).unwrap();
        ItemSlot { components, ..item }
    }

    #[test]
    fn un_objet_plus_enchanti_moins_use_ou_nomme_est_prefere() {
        let sword = |levels: &[(&str, i32)]| enchanted(id("iron_sword"), levels);
        let used = |wear| some("iron_sword", 1, wear);
        let cases = [
            (sword(&[]), sword(&[("unbreaking", 1)]), true),
            (
                sword(&[("unbreaking", 1)]),
                sword(&[("unbreaking", 3)]),
                false,
            ),
            (
                sword(&[("unbreaking", 1)]),
                sword(&[("looting", 1), ("mending", 1)]),
                true,
            ),
            (used(9), used(8), true),
            (used(9), named(used(9)), true),
            (used(0), named(used(9)), false),
            (named(used(0)), named(used(0)), false),
            (some("stick", 1, 0), named(some("dirt", 1, 0)), true),
            (some("stick", 1, 0), some("wooden_pickaxe", 1, 0), true),
            (some("stick", 1, 0), some("bow", 1, 0), false),
            (some("iron_spear", 1, 0), some("iron_sword", 1, 0), true),
            (some("iron_sword", 1, 0), some("trident", 1, 0), true),
            (some("trident", 1, 0), some("mace", 1, 0), false),
        ];
        for (held, found, taken) in cases {
            let mut life = collector(&[(MAIN_HAND, held.clone())]);
            life.litter.lay(NEAR, found.clone().into());
            life.glean();
            let now = &life.creature.gear.at(MAIN_HAND).unwrap().item;
            assert_eq!(life.creature.care.kept, taken, "{held:?} {found:?}");
            assert_eq!(*now, if taken { found } else { held });
        }
    }

    #[test]
    fn chaque_objet_va_a_sa_place_ou_dans_la_main_vide() {
        let cursed = || enchanted(id("iron_helmet"), &[("binding_curse", 1)]);
        let cases = [
            (vec![], some("saddle", 1, 0), ",", "1 saddle"),
            (
                vec![],
                some("iron_horse_armor", 1, 0),
                ",",
                "1 iron_horse_armor",
            ),
            (vec![], some("elytra", 1, 0), "chest:1:elytra:0:2.0,P", ""),
            (vec![], some("shield", 2, 0), "offhand:2:shield:0:2.0,P", ""),
            (
                vec![],
                some("carved_pumpkin", 5, 0),
                "head:1:carved_pumpkin:0:2.0,P",
                "4 carved_pumpkin",
            ),
            (
                vec![(HEAD, cursed())],
                some("diamond_helmet", 1, 0),
                "mainhand:1:diamond_helmet:0:2.0,head:1:iron_helmet:0:0.085,P",
                "",
            ),
            (
                vec![(MAIN_HAND, some("stick", 1, 0)), (HEAD, cursed())],
                some("diamond_helmet", 1, 0),
                "mainhand:1:stick:0:0.085,head:1:iron_helmet:0:0.085,",
                "1 diamond_helmet",
            ),
            (
                vec![(1, some("shield", 1, 0))],
                enchanted(id("shield"), &[("unbreaking", 1)]),
                "offhand:1:shield:0:0.085,",
                "1 shield",
            ),
        ];
        for (worn, found, wanted, rest) in cases {
            let mut life = collector(&worn);
            life.litter.lay(NEAR, found.into());
            life.glean();
            assert_eq!(told(&life), wanted);
            assert_eq!(left(&life).join(","), rest);
        }
    }

    #[test]
    fn la_piece_remplacee_tombe_selon_sa_chance() {
        for seed in 0..200 {
            let mut life = collector(&[(MAIN_HAND, some("stone", 1, 0))]);
            life.litter.lay(NEAR, some("iron_sword", 1, 0).into());
            life.creature.dice = super::super::random::Random::seeded(seed);
            let draw = life.creature.dice.clone().float();
            life.glean();
            let fell = (draw - 0.1).max(0.0) < 0.085;
            assert_eq!(left(&life).join(","), if fell { "1 stone" } else { "" });
        }
    }

    #[test]
    fn un_objet_hors_de_portee_reste_au_sol() {
        for (away, taken) in [(1.4, true), (1.5, false)] {
            let mut life = collector(&[]);
            life.litter
                .lay([0.5 + away, 64.0, 0.5], some("stick", 1, 0).into());
            life.glean();
            assert_eq!(life.creature.care.kept, taken, "{away}");
        }
    }

    #[test]
    fn un_petit_monte_laisse_les_oeufs() {
        for (small, mounted, egg, taken) in [
            (true, true, "egg", false),
            (true, true, "blue_egg", false),
            (true, true, "brown_egg", false),
            (true, true, "turtle_egg", true),
            (true, true, "stick", true),
            (true, false, "egg", true),
            (false, true, "egg", true),
        ] {
            let mut life = collector(&[]);
            life.creature.set_small(small);
            life.creature.saddle.mount = mounted.then_some(0);
            life.litter.lay(NEAR, some(egg, 1, 0).into());
            life.glean();
            assert_eq!(left(&life).is_empty(), taken, "{small} {mounted} {egg}");
        }
    }

    #[test]
    fn un_zombie_sans_le_droit_de_ramasser_laisse_tout() {
        let mut life = collector(&[]);
        life.creature.marks.loots = false;
        life.litter.lay(NEAR, some("stick", 1, 0).into());
        life.glean();
        assert_eq!(
            (told(&life), left(&life).join(",")),
            (",".to_owned(), "1 stick".to_owned())
        );
    }
}
