use std::sync::LazyLock;

use verdigris_protocol::combat::{AttributeModifier, AttributeSnapshot};
use verdigris_protocol::combat_tables::{Operation, WornSlot, combat_traits};
use verdigris_protocol::{ATTRIBUTE_REGISTRY, static_registry_id};

use crate::enchants::{Enchant, Enchants};
use crate::player::ItemSlot;

const FREEZING: &str = "minecraft:powder_snow";
const SPRINTING: &str = "minecraft:sprinting";
const CREATIVE_ENTITY_RANGE: &str = "minecraft:creative_mode_entity_range";
const CREATIVE_BLOCK_RANGE: &str = "minecraft:creative_mode_block_range";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Attribute {
    Armor,
    ArmorToughness,
    AttackDamage,
    AttackKnockback,
    AttackSpeed,
    BlastResistance,
    BlockRange,
    BurningTime,
    EntityRange,
    FollowRange,
    KnockbackResistance,
    MaxHealth,
    MovementSpeed,
    OxygenBonus,
    SneakingSpeed,
    SpawnReinforcements,
    SweepingRatio,
    WaterEfficiency,
}

struct Spec {
    attribute: Attribute,
    name: &'static str,
    base: f64,
    low: f64,
    high: f64,
    synced: bool,
}

const fn spec(
    attribute: Attribute,
    name: &'static str,
    base: f64,
    bounds: [f64; 2],
    synced: bool,
) -> Spec {
    Spec {
        attribute,
        name,
        base,
        low: bounds[0],
        high: bounds[1],
        synced,
    }
}

use Attribute::*;

const SPECS: [Spec; 18] = [
    spec(Armor, "armor", 0.0, [0.0, 30.0], true),
    spec(ArmorToughness, "armor_toughness", 0.0, [0.0, 20.0], true),
    spec(AttackDamage, "attack_damage", 1.0, [0.0, 2048.0], false),
    spec(AttackKnockback, "attack_knockback", 0.0, [0.0, 5.0], false),
    spec(AttackSpeed, "attack_speed", 4.0, [0.0, 1024.0], true),
    spec(
        BlastResistance,
        "explosion_knockback_resistance",
        0.0,
        [0.0, 1.0],
        true,
    ),
    spec(
        BlockRange,
        "block_interaction_range",
        4.5,
        [0.0, 64.0],
        true,
    ),
    spec(BurningTime, "burning_time", 1.0, [0.0, 1024.0], true),
    spec(
        EntityRange,
        "entity_interaction_range",
        3.0,
        [0.0, 64.0],
        true,
    ),
    spec(FollowRange, "follow_range", 32.0, [0.0, 2048.0], false),
    spec(
        KnockbackResistance,
        "knockback_resistance",
        0.0,
        [-2.0, 1.0],
        false,
    ),
    spec(MaxHealth, "max_health", 20.0, [1.0, 1024.0], true),
    spec(
        MovementSpeed,
        "movement_speed",
        0.1f32 as f64,
        [0.0, 1024.0],
        true,
    ),
    spec(OxygenBonus, "oxygen_bonus", 0.0, [0.0, 1024.0], true),
    spec(SneakingSpeed, "sneaking_speed", 0.3, [0.0, 1.0], true),
    spec(
        SpawnReinforcements,
        "spawn_reinforcements",
        0.0,
        [0.0, 1.0],
        false,
    ),
    spec(
        SweepingRatio,
        "sweeping_damage_ratio",
        0.0,
        [0.0, 1.0],
        true,
    ),
    spec(
        WaterEfficiency,
        "water_movement_efficiency",
        0.0,
        [0.0, 1.0],
        true,
    ),
];

static IDS: LazyLock<Vec<i32>> = LazyLock::new(|| {
    SPECS
        .iter()
        .map(|spec| {
            static_registry_id(ATTRIBUTE_REGISTRY, &format!("minecraft:{}", spec.name))
                .unwrap_or_else(|| panic!("attribut {} absent du registre", spec.name))
        })
        .collect()
});

impl Attribute {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        SPECS.iter().map(|spec| spec.attribute)
    }

    fn spec(self) -> &'static Spec {
        SPECS
            .iter()
            .find(|spec| spec.attribute == self)
            .unwrap_or(&SPECS[0])
    }

    pub(crate) fn base(self) -> f64 {
        self.spec().base
    }

    fn id(self) -> i32 {
        SPECS
            .iter()
            .position(|spec| spec.attribute == self)
            .map_or(-1, |index| IDS[index])
    }

    fn from_id(id: i32) -> Option<Self> {
        let index = IDS.iter().position(|&known| known == id)?;
        Some(SPECS[index].attribute)
    }

    pub(crate) fn of_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let spec = SPECS.iter().find(|spec| spec.name == name)?;
        Some(spec.attribute)
    }

    pub(crate) fn full_name(self) -> String {
        format!("minecraft:{}", self.spec().name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Modifier {
    pub(crate) attribute: Attribute,
    pub(crate) id: String,
    pub(crate) amount: f64,
    pub(crate) operation: Operation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Worn(WornSlot),
    Trait,
    Lasting,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Attributes {
    bases: Vec<(Attribute, f64)>,
    applied: Vec<(Origin, Modifier)>,
    touched: Vec<Attribute>,
    stale: Vec<Attribute>,
}

impl Attributes {
    pub(crate) fn new() -> Self {
        let usual = vec![BlockRange, MovementSpeed, EntityRange];
        Attributes {
            bases: Vec::new(),
            applied: Vec::new(),
            stale: usual.clone(),
            touched: usual,
        }
    }

    pub(crate) fn with_bases(bases: &[(Attribute, f64)]) -> Self {
        Attributes {
            bases: bases.to_vec(),
            applied: Vec::new(),
            stale: Vec::new(),
            touched: Vec::new(),
        }
    }

    pub(crate) fn base(&self, attribute: Attribute) -> f64 {
        let own = self.bases.iter().find(|(known, _)| *known == attribute);
        own.map_or(attribute.spec().base, |(_, base)| *base)
    }

    pub(crate) fn set_base(&mut self, attribute: Attribute, base: f64) {
        self.bases.retain(|(known, _)| *known != attribute);
        self.bases.push((attribute, base));
        self.mark(attribute);
    }

    pub(crate) fn lasting(&self) -> impl Iterator<Item = &Modifier> {
        let given = self.applied.iter();
        given
            .filter(|(origin, _)| *origin == Origin::Lasting)
            .map(|(_, modifier)| modifier)
    }

    pub(crate) fn bestow(&mut self, modifier: Modifier) {
        self.remove(|origin, given| {
            origin == Origin::Lasting
                && given.attribute == modifier.attribute
                && given.id == modifier.id
        });
        self.add(Origin::Lasting, modifier);
    }

    pub(crate) fn value(&self, attribute: Attribute) -> f64 {
        let spec = attribute.spec();
        let amounts = |wanted: Operation| {
            self.applied
                .iter()
                .map(|(_, modifier)| modifier)
                .filter(move |modifier| {
                    modifier.attribute == attribute && modifier.operation == wanted
                })
                .map(|modifier| modifier.amount)
        };
        let base = self.base(attribute);
        let base = amounts(Operation::AddValue).fold(base, |sum, amount| sum + amount);
        let scaled =
            amounts(Operation::AddMultipliedBase).fold(base, |sum, amount| sum + base * amount);
        let total =
            amounts(Operation::AddMultipliedTotal).fold(scaled, |sum, amount| sum * (1.0 + amount));
        if total.is_nan() {
            spec.low
        } else {
            total.clamp(spec.low, spec.high)
        }
    }

    pub(crate) fn equip(&mut self, worn: WornSlot, item: Option<&ItemSlot>) {
        self.strip(worn);
        let Some(item) = item else {
            return;
        };
        let place = worn.name();
        let own = combat_traits(item.item, &item.components).modifiers;
        let own = own.into_iter().filter(|modifier| modifier.applies_in(worn));
        for modifier in own {
            let known = Attribute::from_id(modifier.attribute);
            if let Some(attribute) = known.filter(|known| *known != MaxHealth) {
                self.add(
                    Origin::Worn(worn),
                    Modifier {
                        attribute,
                        id: modifier.id,
                        amount: modifier.amount,
                        operation: modifier.operation,
                    },
                );
            }
        }
        for (enchant, level) in Enchants::of(Some(item)).iter() {
            if let Some((attribute, amount, operation)) = granted(enchant, level, worn) {
                self.add(
                    Origin::Worn(worn),
                    Modifier {
                        attribute,
                        id: format!("minecraft:enchantment.{}/{place}", enchant.name()),
                        amount: f64::from(amount),
                        operation,
                    },
                );
            }
        }
    }

    pub(crate) fn strip(&mut self, worn: WornSlot) {
        self.remove(|origin, _| origin == Origin::Worn(worn));
    }

    pub(crate) fn sprint(&mut self, sprinting: bool) {
        self.toggle(
            sprinting,
            Modifier {
                attribute: MovementSpeed,
                id: SPRINTING.to_owned(),
                amount: f64::from(0.3f32),
                operation: Operation::AddMultipliedTotal,
            },
        );
    }

    pub(crate) fn numb(&mut self, amount: f64) {
        let present = self
            .applied
            .iter()
            .find(|(_, given)| given.id == FREEZING)
            .map_or(0.0, |(_, given)| given.amount);
        if present == amount {
            return;
        }
        self.remove(|origin, given| origin == Origin::Trait && given.id == FREEZING);
        if amount != 0.0 {
            self.add(
                Origin::Trait,
                Modifier {
                    attribute: MovementSpeed,
                    id: FREEZING.to_owned(),
                    amount,
                    operation: Operation::AddValue,
                },
            );
        }
    }

    pub(crate) fn extend_reach(&mut self, creative: bool) {
        for (attribute, id, amount) in [
            (EntityRange, CREATIVE_ENTITY_RANGE, 2.0),
            (BlockRange, CREATIVE_BLOCK_RANGE, 0.5),
        ] {
            self.toggle(
                creative,
                Modifier {
                    attribute,
                    id: id.to_owned(),
                    amount,
                    operation: Operation::AddValue,
                },
            );
        }
    }

    pub(crate) fn toggle(&mut self, wanted: bool, modifier: Modifier) {
        let present = self
            .applied
            .iter()
            .any(|(_, given)| given.id == modifier.id);
        if wanted == present {
            return;
        }
        if wanted {
            self.add(Origin::Trait, modifier);
        } else {
            self.remove(|origin, given| origin == Origin::Trait && given.id == modifier.id);
        }
    }

    fn add(&mut self, origin: Origin, modifier: Modifier) {
        self.mark(modifier.attribute);
        self.applied.push((origin, modifier));
    }

    fn remove(&mut self, leaves: impl Fn(Origin, &Modifier) -> bool) {
        let mut gone = Vec::new();
        self.applied.retain(|(origin, modifier)| {
            let kept = !leaves(*origin, modifier);
            if !kept {
                gone.push(modifier.attribute);
            }
            kept
        });
        for attribute in gone {
            self.mark(attribute);
        }
    }

    fn mark(&mut self, attribute: Attribute) {
        for list in [&mut self.stale, &mut self.touched] {
            if attribute.spec().synced && !list.contains(&attribute) {
                list.push(attribute);
            }
        }
    }

    pub(crate) fn take_changes(&mut self) -> Vec<AttributeSnapshot> {
        let stale = std::mem::take(&mut self.stale);
        stale
            .into_iter()
            .map(|entry| self.snapshot(entry))
            .collect()
    }

    pub(crate) fn public(&self) -> Vec<AttributeSnapshot> {
        self.touched
            .iter()
            .map(|&attribute| self.snapshot(attribute))
            .collect()
    }

    fn snapshot(&self, attribute: Attribute) -> AttributeSnapshot {
        AttributeSnapshot {
            attribute: attribute.id(),
            base: self.base(attribute),
            modifiers: self
                .applied
                .iter()
                .filter(|(_, modifier)| modifier.attribute == attribute)
                .map(|(_, modifier)| AttributeModifier {
                    id: modifier.id.clone(),
                    amount: modifier.amount,
                    operation: modifier.operation,
                })
                .collect(),
        }
    }
}

fn granted(enchant: Enchant, level: i32, worn: WornSlot) -> Option<(Attribute, f32, Operation)> {
    let armor = !worn.is_hand();
    let steps = |step: f32| step + step * (level - 1) as f32;
    let (fits, attribute, amount) = match enchant {
        Enchant::SweepingEdge => (
            worn == WornSlot::MainHand,
            SweepingRatio,
            level as f32 / (level + 1) as f32,
        ),
        Enchant::DepthStrider => (worn == WornSlot::Feet, WaterEfficiency, steps(0.333_333_34)),
        Enchant::SwiftSneak => (worn == WornSlot::Legs, SneakingSpeed, steps(0.15)),
        Enchant::Respiration => (worn == WornSlot::Head, OxygenBonus, level as f32),
        Enchant::BlastProtection => (armor, BlastResistance, steps(0.15)),
        Enchant::FireProtection => (armor, BurningTime, steps(-0.15)),
        _ => return None,
    };
    let operation = match enchant {
        Enchant::FireProtection => Operation::AddMultipliedBase,
        _ => Operation::AddValue,
    };
    fits.then_some((attribute, amount, operation))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::item_id_of_name;

    pub(crate) fn raise(attributes: &mut Attributes, attribute: Attribute, amount: f64) {
        let modifier = Modifier {
            attribute,
            id: "minecraft:test".to_owned(),
            amount,
            operation: Operation::AddValue,
        };
        attributes.add(Origin::Trait, modifier);
    }

    fn item(name: &str) -> ItemSlot {
        enchanted(item_id_of_name(&format!("minecraft:{name}")).unwrap(), &[])
    }

    fn wearing(pieces: &[(WornSlot, &str)]) -> Attributes {
        let mut attributes = Attributes::new();
        for &(worn, name) in pieces {
            attributes.equip(worn, Some(&item(name)));
        }
        attributes
    }

    #[test]
    fn valeurs_du_joueur() {
        let bare = Attributes::new();
        for (attribute, value) in [
            (AttackDamage, 1.0),
            (AttackSpeed, 4.0),
            (Armor, 0.0),
            (EntityRange, 3.0),
            (MovementSpeed, 0.10000000149011612),
        ] {
            assert_eq!(bare.value(attribute), value);
        }
        let mut sword = wearing(&[(WornSlot::MainHand, "diamond_sword")]);
        assert_eq!(sword.value(AttackDamage), 7.0);
        assert_eq!(sword.value(AttackSpeed), 1.5999999046325684);
        sword.equip(WornSlot::MainHand, None);
        assert_eq!(sword.value(AttackSpeed), 4.0);
        let offhand = wearing(&[(WornSlot::OffHand, "diamond_sword")]);
        assert_eq!(offhand.value(AttackDamage), 1.0);
    }

    fn boosted(name: &str, level: (&str, i32), worn: WornSlot) -> Vec<AttributeModifier> {
        let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        let mut attributes = Attributes::new();
        attributes.equip(worn, Some(&enchanted(id, &[level])));
        let given = attributes.public().into_iter();
        given
            .flat_map(|snapshot| snapshot.modifiers)
            .filter(|modifier| modifier.id.starts_with("minecraft:enchantment."))
            .collect()
    }

    #[test]
    fn attributs_des_enchantements() {
        let edge = boosted("iron_sword", ("sweeping_edge", 3), WornSlot::MainHand);
        assert_eq!(edge.len(), 1);
        assert_eq!(edge[0].id, "minecraft:enchantment.sweeping_edge/mainhand");
        assert_eq!(edge[0].amount, 0.75);
        assert!(boosted("iron_sword", ("sweeping_edge", 3), WornSlot::OffHand).is_empty());
        let blast = boosted("iron_helmet", ("blast_protection", 3), WornSlot::Head);
        assert_eq!(blast[0].amount, 0.45000001788139343);
        let fire = boosted("iron_leggings", ("fire_protection", 2), WornSlot::Legs);
        assert_eq!(fire[0].amount, -0.30000001192092896);
        assert_eq!(fire[0].operation, Operation::AddMultipliedBase);
    }

    #[test]
    fn armure_complete_puis_piece_cassee() {
        let mut worn = wearing(&[
            (WornSlot::Feet, "netherite_boots"),
            (WornSlot::Legs, "netherite_leggings"),
            (WornSlot::Chest, "netherite_chestplate"),
            (WornSlot::Head, "netherite_helmet"),
        ]);
        assert_eq!(
            (worn.value(Armor), worn.value(ArmorToughness)),
            (20.0, 12.0)
        );
        assert_eq!(worn.value(KnockbackResistance), 0.4000000059604645);
        worn.strip(WornSlot::Chest);
        assert_eq!((worn.value(Armor), worn.value(ArmorToughness)), (12.0, 9.0));
        let misplaced = wearing(&[(WornSlot::MainHand, "iron_helmet")]);
        assert_eq!(misplaced.value(Armor), 0.0);
    }

    #[test]
    fn seuls_les_attributs_changes_partent() {
        let mut attributes = Attributes::new();
        assert_eq!(attributes.take_changes().len(), 3);
        assert_eq!(attributes.take_changes(), []);
        attributes.equip(WornSlot::MainHand, Some(&item("diamond_sword")));
        let changes = attributes.take_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].attribute, AttackSpeed.id());
        assert_eq!(changes[0].base, 4.0);
        assert_eq!(changes[0].modifiers.len(), 1);
        assert_eq!(changes[0].modifiers[0].id, "minecraft:base_attack_speed");
        attributes.equip(WornSlot::MainHand, None);
        assert_eq!(attributes.take_changes()[0].modifiers, []);
        assert_eq!(attributes.public().len(), 4);
    }

    #[test]
    fn sprint_et_mode_creatif() {
        let mut attributes = Attributes::new();
        attributes.take_changes();
        attributes.sprint(true);
        attributes.sprint(true);
        let changes = attributes.take_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].modifiers[0].amount, 0.30000001192092896);
        assert_eq!(attributes.value(MovementSpeed), 0.13000000312924387);
        attributes.sprint(false);
        assert_eq!(attributes.value(MovementSpeed), 0.10000000149011612);
        attributes.extend_reach(true);
        assert_eq!(attributes.value(EntityRange), 5.0);
        assert_eq!(attributes.value(BlockRange), 5.0);
        attributes.extend_reach(false);
        assert_eq!(attributes.value(EntityRange), 3.0);
    }
}
