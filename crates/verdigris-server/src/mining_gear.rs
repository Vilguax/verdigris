use verdigris_protocol::experience_ignores_enchantments;
use verdigris_protocol::mining_enchantments::{
    AttributeState, ExperienceChange, GearSlot, MiningAttribute, Operation, UPDATE_ATTRIBUTES,
    mining_attributes_payload, mining_enchantments,
};

use crate::enchants::Enchants;
use crate::player::{ItemSlot, PlayerState};
use crate::survival::send;
use crate::transport::ClientStream as TcpStream;
use crate::{Framing, Session};

const HELMET: usize = 0;

struct Attribute {
    name: &'static str,
    base: f64,
    most: f64,
}

const EFFICIENCY: Attribute = Attribute {
    name: "minecraft:mining_efficiency",
    base: 0.0,
    most: 1024.0,
};

const SUBMERGED_SPEED: Attribute = Attribute {
    name: "minecraft:submerged_mining_speed",
    base: 0.2,
    most: 20.0,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tool {
    pub item: Option<i32>,
    pub enchants: Enchants,
}

impl From<Option<i32>> for Tool {
    fn from(item: Option<i32>) -> Self {
        Tool {
            item,
            enchants: Enchants::default(),
        }
    }
}

fn level_of(enchants: &Enchants, name: &str) -> i32 {
    enchants
        .iter()
        .find(|(enchant, _)| name.strip_prefix("minecraft:") == Some(enchant.name()))
        .map_or(0, |(_, level)| level)
}

impl Tool {
    pub fn of(held: Option<&ItemSlot>) -> Self {
        Tool {
            item: held.map(|slot| slot.item),
            enchants: Enchants::of(held),
        }
    }

    pub fn block_experience(&self, state: i32, points: i32) -> i32 {
        if experience_ignores_enchantments(state) {
            return points;
        }
        mining_enchantments()
            .block_experience
            .iter()
            .filter(|given| given.slots.contains(&GearSlot::MainHand))
            .filter(|given| level_of(&self.enchants, &given.enchantment) > 0)
            .fold(points, |_, given| match given.effect {
                ExperienceChange::Set { value } => value as i32,
            })
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Boost {
    given: &'static MiningAttribute,
    slot: GearSlot,
    level: i32,
}

impl Boost {
    fn amount(&self) -> f64 {
        f64::from(self.given.amount.at(self.level))
    }

    fn id(&self) -> String {
        format!("{}/{}", self.given.id, self.slot.name())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Boosts(Vec<Boost>);

impl Boosts {
    fn on<'a>(&'a self, attribute: &'a Attribute) -> impl Iterator<Item = &'a Boost> {
        self.0
            .iter()
            .filter(|boost| boost.given.attribute == attribute.name)
    }

    fn value(&self, attribute: &Attribute) -> f32 {
        let sum = |wanted: Operation| -> f64 {
            self.on(attribute)
                .filter(|boost| boost.given.operation == wanted)
                .map(Boost::amount)
                .sum()
        };
        let base = attribute.base + sum(Operation::AddValue);
        let scaled = base + base * sum(Operation::AddMultipliedBase);
        let total = self
            .on(attribute)
            .filter(|boost| boost.given.operation == Operation::AddMultipliedTotal)
            .fold(scaled, |total, boost| total * (1.0 + boost.amount()));
        total.clamp(0.0, attribute.most) as f32
    }

    fn state(&self, attribute: &Attribute) -> AttributeState {
        AttributeState {
            attribute: attribute.name,
            base: attribute.base,
            modifiers: self
                .on(attribute)
                .map(|boost| (boost.id(), boost.amount(), boost.given.operation))
                .collect(),
        }
    }

    fn changes_from(&self, shown: &Boosts) -> Vec<AttributeState> {
        [EFFICIENCY, SUBMERGED_SPEED]
            .iter()
            .filter(|attribute| !self.on(attribute).eq(shown.on(attribute)))
            .map(|attribute| self.state(attribute))
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gear {
    pub tool: Tool,
    boosts: Boosts,
}

impl From<Option<i32>> for Gear {
    fn from(item: Option<i32>) -> Self {
        Gear {
            tool: item.into(),
            boosts: Boosts::default(),
        }
    }
}

impl Gear {
    pub fn of(held: Option<&ItemSlot>, helmet: Option<&ItemSlot>) -> Self {
        let tool = Tool::of(held);
        let worn = Enchants::of(helmet);
        let mut boosts = Vec::new();
        for (slot, enchants) in [
            (GearSlot::MainHand, &tool.enchants),
            (GearSlot::Head, &worn),
        ] {
            let given = mining_enchantments().attributes.iter();
            for given in given.filter(|given| given.slots.contains(&slot)) {
                let level = level_of(enchants, &given.enchantment);
                if level > 0 {
                    boosts.push(Boost { given, slot, level });
                }
            }
        }
        Gear {
            tool,
            boosts: Boosts(boosts),
        }
    }

    pub fn efficiency(&self) -> f32 {
        self.boosts.value(&EFFICIENCY)
    }

    pub fn submerged_speed(&self) -> f32 {
        self.boosts.value(&SUBMERGED_SPEED)
    }
}

impl PlayerState {
    pub(crate) fn mining_gear(&self) -> Gear {
        let held = self.inventory.slots[self.inventory.selected].as_ref();
        Gear::of(held, self.menu.armor[HELMET].as_ref())
    }
}

pub(crate) async fn show(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let boosts = session.player.mining_gear().boosts;
    let changes = boosts.changes_from(&session.player.digging.shown_boosts);
    if changes.is_empty() {
        return false;
    }
    session.player.digging.shown_boosts = boosts;
    let payload = mining_attributes_payload(session.entity_id, &changes);
    send(stream, framing, UPDATE_ATTRIBUTES, &payload).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::{default_state_of_name, item_id_of_name};

    fn piece(name: &str, levels: &[(&str, i32)]) -> ItemSlot {
        enchanted(
            item_id_of_name(&format!("minecraft:{name}")).unwrap(),
            levels,
        )
    }

    fn state(name: &str) -> i32 {
        default_state_of_name(&format!("minecraft:{name}")).unwrap()
    }

    #[test]
    fn chaque_enchantement_agit_depuis_sa_case() {
        let pickaxe = piece("iron_pickaxe", &[("efficiency", 5), ("aqua_affinity", 1)]);
        let helmet = piece("iron_helmet", &[("aqua_affinity", 1), ("efficiency", 5)]);
        let bare = Gear::of(None, None);
        assert_eq!((bare.efficiency(), bare.submerged_speed()), (0.0, 0.2));
        let held = Gear::of(Some(&pickaxe), None);
        assert_eq!((held.efficiency(), held.submerged_speed()), (26.0, 0.2));
        let worn = Gear::of(None, Some(&helmet));
        assert_eq!((worn.efficiency(), worn.submerged_speed()), (0.0, 1.0));
    }

    #[test]
    fn efficacite_plafonnee_au_plus_haut_niveau() {
        let absurd = piece("iron_pickaxe", &[("efficiency", 255)]);
        assert_eq!(Gear::of(Some(&absurd), None).efficiency(), 1024.0);
    }

    #[test]
    fn seuls_les_attributs_changes_sont_montres() {
        let pickaxe = piece("iron_pickaxe", &[("efficiency", 3)]);
        let helmet = piece("iron_helmet", &[("aqua_affinity", 1)]);
        let bare = Boosts::default();
        let both = Gear::of(Some(&pickaxe), Some(&helmet)).boosts;
        let worn = Gear::of(None, Some(&helmet)).boosts;
        assert_eq!(both.changes_from(&bare).len(), 2);
        assert!(both.changes_from(&both).is_empty());
        let added = "minecraft:enchantment.efficiency/mainhand".to_owned();
        let shown = |modifiers| AttributeState {
            attribute: EFFICIENCY.name,
            base: 0.0,
            modifiers,
        };
        assert_eq!(
            both.changes_from(&worn),
            [shown(vec![(added, 10.0, Operation::AddValue)])]
        );
        assert_eq!(worn.changes_from(&both), [shown(Vec::new())]);
    }

    #[test]
    fn toucher_de_soie_annule_l_experience_sauf_du_generateur() {
        let silky = Tool::of(Some(&piece("iron_pickaxe", &[("silk_touch", 1)])));
        let lucky = Tool::of(Some(&piece("iron_pickaxe", &[("fortune", 3)])));
        for (block, with_silk) in [("diamond_ore", 0), ("sculk", 0), ("spawner", 7)] {
            assert_eq!(silky.block_experience(state(block), 7), with_silk);
            assert_eq!(lucky.block_experience(state(block), 7), 7);
        }
    }
}
