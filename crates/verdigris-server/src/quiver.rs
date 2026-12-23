use std::sync::LazyLock;

use verdigris_protocol::item_tables::tag_ids;
use verdigris_protocol::{GameMode, ItemStack, component_type_id, item_id_of_name};

use crate::arrows::ARROW;
use crate::eating::{Hand, OFFHAND_CASE};
use crate::enchants::{Enchant, Enchants};
use crate::item_slot::slot_of;
use crate::player::{INVENTORY_SLOTS, ItemSlot, PlayerState, index_to_menu_slot};

const FEET_TO_HEAD: [i16; 4] = [8, 7, 6, 5];
const EMPTY_COMPOUND: [u8; 2] = [10, 0];

static ARROWS: LazyLock<&[i32]> =
    LazyLock::new(|| tag_ids("minecraft:item", "minecraft:arrows").unwrap_or_default());

static INTANGIBLE: LazyLock<Option<i32>> =
    LazyLock::new(|| component_type_id("minecraft:intangible_projectile"));

pub(crate) fn is_arrow(item: i32) -> bool {
    ARROWS.contains(&item)
}

pub(crate) fn is_intangible(ammo: &ItemSlot) -> bool {
    (*INTANGIBLE).is_some_and(|ty| ammo.components.get(ty).is_some())
}

fn intangible(ammo: &ItemSlot) -> ItemSlot {
    let marked = (*INTANGIBLE).and_then(|ty| {
        let components = ammo.components.with(ty, EMPTY_COMPOUND.to_vec());
        components.ok()
    });
    ItemSlot {
        item: ammo.item,
        count: 1,
        components: marked.unwrap_or_else(|| ammo.components.clone()),
    }
}

fn found(player: &PlayerState) -> Option<(i16, ItemSlot)> {
    let storage = (0..INVENTORY_SLOTS).map(index_to_menu_slot);
    [OFFHAND_CASE, Hand::Main.case(player)]
        .into_iter()
        .chain(storage)
        .chain(FEET_TO_HEAD)
        .filter_map(|case| Some((case, slot_of(player.window_slot(case))?)))
        .find(|(_, held)| is_arrow(held.item))
}

pub(crate) fn is_supplied(player: &PlayerState) -> bool {
    player.mode == GameMode::Creative || found(player).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Volley {
    pub(crate) ammo: Vec<ItemSlot>,
    pub(crate) emptied: Option<i16>,
}

pub(crate) fn draw(player: &mut PlayerState, weapon: &ItemSlot) -> Volley {
    let creative = player.mode == GameMode::Creative;
    let plain = || Some(ItemSlot::new(item_id_of_name(ARROW)?, 1));
    let (case, supply) = match found(player) {
        Some((case, supply)) => (Some(case), supply),
        None => match plain().filter(|_| creative) {
            Some(arrow) => (None, arrow),
            None => return Volley::default(),
        },
    };
    let levels = Enchants::of(Some(weapon));
    let endless =
        levels.level(Enchant::Infinity) > 0 && Some(supply.item) == item_id_of_name(ARROW);
    let spent = case.filter(|_| !creative && !endless);
    let first = match spent {
        Some(case) => {
            let left = supply.count - 1;
            let rest = (left > 0).then(|| supply.with_count(left).into());
            player.set_window_slot(case, rest.unwrap_or(ItemStack::Empty));
            supply.with_count(1)
        }
        None => intangible(&supply),
    };
    let extra = 2 * levels.level(Enchant::Multishot).max(0) as usize;
    let mut ammo = vec![first];
    ammo.resize_with(1 + extra, || intangible(&supply));
    Volley {
        ammo,
        emptied: spent,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::enchants::tests::enchanted;
    use crate::fighter::case_of;
    use verdigris_protocol::combat_tables::WornSlot;
    use verdigris_protocol::item_name_of_id;

    const RECORDED: &str = include_str!("../../../tests-data/player-ammo.json");

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn case_at(place: usize) -> i16 {
        match place {
            36 => 8,
            37 => 7,
            38 => 6,
            39 => 5,
            40 => OFFHAND_CASE,
            index => index_to_menu_slot(index),
        }
    }

    fn piles(told: &Value) -> Vec<(i16, ItemStack)> {
        let piles = told.as_array().unwrap().iter();
        let pile = |pile: &Value| {
            let case = case_at(pile[0].as_u64().unwrap() as usize);
            let count = pile[2].as_i64().unwrap() as i32;
            (case, ItemStack::new(id(pile[1].as_str().unwrap()), count))
        };
        let mut piles: Vec<_> = piles.map(pile).collect();
        piles.sort_by_key(|pile| pile.0);
        piles
    }

    fn carried(player: &PlayerState) -> Vec<(i16, ItemStack)> {
        let cases = (5..46).map(|case| (case, player.window_slot(case)));
        cases
            .filter(|(_, stack)| slot_of(stack.clone()).is_some_and(|slot| is_arrow(slot.item)))
            .collect()
    }

    fn replayed(case: &Value) -> usize {
        let weapon = id(case[0].as_str().unwrap());
        let level = |rank: usize| case[rank].as_i64().unwrap() as i32;
        let levels: Vec<_> = [("infinity", level(2)), ("multishot", level(3))]
            .into_iter()
            .filter(|(_, level)| *level > 0)
            .collect();
        let weapon = enchanted(weapon, &levels);
        let mode = match case[1].as_str().unwrap() {
            "creative" => GameMode::Creative,
            _ => GameMode::Survival,
        };
        let mut player = PlayerState::with_mode("Alice", mode);
        player.set_window_slot(36, weapon.clone().into());
        for (place, pile) in piles(&case[4]) {
            player.set_window_slot(place, pile);
        }
        assert_eq!(carried(&player), piles(&case[4]), "{case}");
        let before = carried(&player);
        let supplied = is_supplied(&player);
        let volley = draw(&mut player, &weapon);
        assert_eq!(carried(&player), piles(&case[5]), "{case}");
        assert_eq!(volley.emptied.is_some(), carried(&player) != before);
        let shot: Vec<Value> = volley
            .ammo
            .iter()
            .map(|ammo| {
                assert_eq!(ammo.count, 1);
                let name = item_name_of_id(ammo.item).unwrap();
                let name = name.trim_start_matches("minecraft:");
                let free = is_intangible(ammo);
                let pickup = if free { 2 } else { 1 };
                serde_json::json!([name, pickup, i32::from(free)])
            })
            .collect();
        assert_eq!(Value::from(shot), case[6], "{case}");
        assert_eq!(supplied, !volley.ammo.is_empty(), "{case}");
        volley.ammo.len()
    }

    #[test]
    fn munitions_des_quarante_huit_combinaisons_du_jeu() {
        let recorded: Value = serde_json::from_str(RECORDED).unwrap();
        let kinds = recorded["kinds"].as_array().unwrap();
        assert_eq!(kinds.len(), 48);
        for case in kinds {
            let wear = case[7].as_u64().unwrap() as usize;
            let arrows = replayed(case);
            assert_eq!(wear, if case[1] == "creative" { 0 } else { arrows });
        }
    }

    #[test]
    fn munition_cherchee_dans_l_ordre_du_jeu() {
        let recorded: Value = serde_json::from_str(RECORDED).unwrap();
        let places = recorded["places"].as_array().unwrap();
        assert_eq!(places.len(), 80);
        let shot = places.iter().map(replayed);
        let (dry, fan) = shot.fold((0, 0), |(dry, fan), arrows| {
            (
                dry + usize::from(arrows == 0),
                fan + usize::from(arrows > 1),
            )
        });
        assert!(dry > 0 && fan > 10, "{dry} {fan}");
    }

    #[test]
    fn cases_du_corps_du_pied_a_la_tete() {
        let player = PlayerState::with_mode("Alice", GameMode::Survival);
        let worn = [
            WornSlot::Feet,
            WornSlot::Legs,
            WornSlot::Chest,
            WornSlot::Head,
        ];
        assert_eq!(worn.map(|worn| case_of(&player, worn)), FEET_TO_HEAD);
    }
}
