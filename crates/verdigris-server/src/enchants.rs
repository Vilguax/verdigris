use std::collections::HashMap;
use std::sync::LazyLock;

use verdigris_protocol::item_tables::tag_ids;
use verdigris_protocol::{component_type_id, network_data, read_var_int};

use crate::dice::Dice;
use crate::player::ItemSlot;

const ENCHANTMENT_REGISTRY: &str = "minecraft:enchantment";
const ITEM_REGISTRY: &str = "minecraft:item";
const ARMOR_TAG: &str = "minecraft:enchantable/armor";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Enchant {
    AquaAffinity,
    BaneOfArthropods,
    BindingCurse,
    BlastProtection,
    Breach,
    Density,
    DepthStrider,
    Efficiency,
    FeatherFalling,
    FireAspect,
    FireProtection,
    Flame,
    Fortune,
    Impaling,
    Infinity,
    Knockback,
    Looting,
    Multishot,
    Piercing,
    Power,
    ProjectileProtection,
    Protection,
    Punch,
    QuickCharge,
    Respiration,
    Sharpness,
    SilkTouch,
    Smite,
    SweepingEdge,
    SwiftSneak,
    Thorns,
    Unbreaking,
    VanishingCurse,
}

const NAMES: [(Enchant, &str); 33] = [
    (Enchant::AquaAffinity, "aqua_affinity"),
    (Enchant::BaneOfArthropods, "bane_of_arthropods"),
    (Enchant::BindingCurse, "binding_curse"),
    (Enchant::BlastProtection, "blast_protection"),
    (Enchant::Breach, "breach"),
    (Enchant::Density, "density"),
    (Enchant::DepthStrider, "depth_strider"),
    (Enchant::Efficiency, "efficiency"),
    (Enchant::FeatherFalling, "feather_falling"),
    (Enchant::FireAspect, "fire_aspect"),
    (Enchant::FireProtection, "fire_protection"),
    (Enchant::Flame, "flame"),
    (Enchant::Fortune, "fortune"),
    (Enchant::Impaling, "impaling"),
    (Enchant::Infinity, "infinity"),
    (Enchant::Knockback, "knockback"),
    (Enchant::Looting, "looting"),
    (Enchant::Multishot, "multishot"),
    (Enchant::Piercing, "piercing"),
    (Enchant::Power, "power"),
    (Enchant::ProjectileProtection, "projectile_protection"),
    (Enchant::Protection, "protection"),
    (Enchant::Punch, "punch"),
    (Enchant::QuickCharge, "quick_charge"),
    (Enchant::Respiration, "respiration"),
    (Enchant::Sharpness, "sharpness"),
    (Enchant::SilkTouch, "silk_touch"),
    (Enchant::Smite, "smite"),
    (Enchant::SweepingEdge, "sweeping_edge"),
    (Enchant::SwiftSneak, "swift_sneak"),
    (Enchant::Thorns, "thorns"),
    (Enchant::Unbreaking, "unbreaking"),
    (Enchant::VanishingCurse, "vanishing_curse"),
];

static KNOWN: LazyLock<HashMap<i32, Enchant>> = LazyLock::new(|| {
    let registry = network_data().registry(ENCHANTMENT_REGISTRY);
    NAMES
        .iter()
        .map(|&(enchant, name)| {
            let id = registry
                .and_then(|entries| entries.entry_id(&format!("minecraft:{name}")))
                .unwrap_or_else(|| panic!("enchantement {name} absent du registre"));
            (id, enchant)
        })
        .collect()
});

static ENCHANTMENTS: LazyLock<Option<i32>> =
    LazyLock::new(|| component_type_id("minecraft:enchantments"));

static ARMOR: LazyLock<&[i32]> =
    LazyLock::new(|| tag_ids(ITEM_REGISTRY, ARMOR_TAG).unwrap_or_default());

impl Enchant {
    pub(crate) fn of(id: i32) -> Option<Self> {
        KNOWN.get(&id).copied()
    }

    pub fn name(self) -> &'static str {
        NAMES
            .iter()
            .find(|entry| entry.0 == self)
            .map_or("", |entry| entry.1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Enchants(Vec<(Enchant, i32)>);

impl Enchants {
    pub fn of(item: Option<&ItemSlot>) -> Self {
        let value = item.and_then(written_levels);
        value.and_then(read_levels).unwrap_or_default()
    }

    pub(crate) fn count_on(item: &ItemSlot) -> i32 {
        let count = written_levels(item).map(read_var_int);
        count
            .and_then(Result::ok)
            .flatten()
            .map_or(0, |(count, _)| count)
    }

    pub fn level(&self, wanted: Enchant) -> i32 {
        self.iter()
            .find(|&(enchant, _)| enchant == wanted)
            .map_or(0, |(_, level)| level)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Enchant, i32)> + '_ {
        self.0.iter().copied()
    }

    pub fn spared(&self, item: i32, points: i32, dice: &mut dyn Dice) -> i32 {
        let level = self.level(Enchant::Unbreaking);
        if level <= 0 {
            return points;
        }
        let chance = if ARMOR.contains(&item) {
            (2 * level) as f32 / (5 * level + 5) as f32
        } else {
            level as f32 / (level + 1) as f32
        };
        (0..points).filter(|_| dice.float() >= chance).count() as i32
    }
}

fn written_levels(item: &ItemSlot) -> Option<&[u8]> {
    item.components.get((*ENCHANTMENTS)?)
}

fn read_levels(value: &[u8]) -> Option<Enchants> {
    let mut cursor = value;
    let mut next = || {
        let (value, used) = read_var_int(cursor).ok()??;
        cursor = cursor.get(used..)?;
        Some(value)
    };
    let count = next()?;
    let mut levels = Vec::new();
    for _ in 0..count {
        let (id, level) = (next()?, next()?);
        if let Some(&enchant) = KNOWN.get(&id)
            && level > 0
        {
            levels.push((enchant, level));
        }
    }
    Some(Enchants(levels))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dice::tests::{Draw, Script};
    use verdigris_protocol::{item_id_of_name, write_var_int};

    pub(crate) fn enchanted(item: i32, levels: &[(&str, i32)]) -> ItemSlot {
        let registry = network_data().registry(ENCHANTMENT_REGISTRY).unwrap();
        let mut value = Vec::new();
        write_var_int(levels.len() as i32, &mut value);
        for (name, level) in levels {
            let id = registry.entry_id(&format!("minecraft:{name}")).expect(name);
            write_var_int(id, &mut value);
            write_var_int(*level, &mut value);
        }
        let mut slot = ItemSlot::new(item, 1);
        if !levels.is_empty() {
            slot.components = slot.components.with(ENCHANTMENTS.unwrap(), value).unwrap();
        }
        slot
    }

    fn of(name: &str, levels: &[(&str, i32)]) -> Enchants {
        let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        Enchants::of(Some(&enchanted(item, levels)))
    }

    #[test]
    fn niveaux_lus_sur_la_pile() {
        let pick = of(
            "iron_pickaxe",
            &[("efficiency", 5), ("fortune", 3), ("mending", 1)],
        );
        assert_eq!(pick.level(Enchant::Efficiency), 5);
        assert_eq!(pick.level(Enchant::Fortune), 3);
        assert_eq!(pick.level(Enchant::SilkTouch), 0);
        assert_eq!(pick.iter().count(), 2);
        let sword = item_id_of_name("minecraft:iron_sword").unwrap();
        for levels in [
            &[][..],
            &[("mending", 1)],
            &[("mending", 1), ("looting", 3)],
        ] {
            let count = Enchants::count_on(&enchanted(sword, levels));
            assert_eq!(count, levels.len() as i32);
        }
        assert_eq!(Enchants::of(None), Enchants::default());
        let registry = network_data().registry(ENCHANTMENT_REGISTRY).unwrap();
        for (enchant, name) in NAMES {
            assert_eq!(enchant.name(), name);
            assert!(registry.entry_id(&format!("minecraft:{name}")).is_some());
        }
    }

    #[test]
    fn valeur_tronquee_sans_enchantement() {
        assert_eq!(read_levels(&[2, 1]), None);
        assert_eq!(read_levels(&[]), None);
        assert_eq!(read_levels(&[0]), Some(Enchants::default()));
    }

    #[test]
    fn solidite() {
        let blade = of("iron_axe", &[("unbreaking", 3)]);
        let item = item_id_of_name("minecraft:iron_axe").unwrap();
        let mut dice = Script::of([Draw::Float(0.74), Draw::Float(0.75)]);
        assert_eq!(blade.spared(item, 2, &mut dice), 1);
        let boots = item_id_of_name("minecraft:iron_boots").unwrap();
        let mut dice = Script::of([Draw::Float(0.29), Draw::Float(0.3)]);
        assert_eq!(blade.spared(boots, 2, &mut dice), 1);
        assert_eq!(Enchants::default().spared(item, 2, &mut dice), 2);
    }
}
