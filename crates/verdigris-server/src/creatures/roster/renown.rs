use verdigris_protocol::nbtfile::Compound;
use verdigris_protocol::{Component, HoverEvent, ItemStack};

use super::super::gear::MAIN_HAND;
use super::super::species::Species;
use super::{Creatures, Store};
use crate::feud::Foe;
use crate::item_slot::stack_of;
use crate::playerdata::dashed_uuid;

const CUSTOM_NAME: &str = "CustomName";
const MOST_DEPARTED: usize = 64;

fn title(species: &Species, uuid: u128, rest: &Compound) -> Component {
    let own = rest.get(CUSTOM_NAME).and_then(Component::from_nbt);
    let mut name = own.unwrap_or_else(|| {
        Component::translate(format!("entity.{}", species.name.replace(':', ".")))
    });
    name.style.click = None;
    let shown = Box::new(name.clone());
    name.style.insertion = Some(dashed_uuid(uuid));
    name.style.hover = Some(HoverEvent::ShowEntity {
        id: species.name.to_owned(),
        uuid,
        name: shown,
    });
    name
}

impl Store {
    fn foe(&self, id: i32) -> Option<Foe> {
        let slot = self.slot_of(id)?;
        let link = self.links.get(slot)?;
        let species = self.herd.get(slot)?.species;
        let uuid = link.presence.uuid();
        Some(Foe {
            uuid,
            title: title(species, uuid, &link.lodging.rest),
            beast: Some(id),
        })
    }

    pub(super) fn keep_name_of(&mut self, id: i32) {
        if let Some(foe) = self.foe(id) {
            self.departed.truncate(MOST_DEPARTED - 1);
            self.departed.insert(0, foe);
        }
    }
}

impl Creatures {
    pub(crate) fn foe(&self, id: i32) -> Option<Foe> {
        let store = self.lock();
        let departed = || store.departed.iter().find(|foe| foe.beast == Some(id));
        store.foe(id).or_else(|| departed().cloned())
    }

    pub(crate) fn mainhand_of(&self, id: i32) -> Option<ItemStack> {
        let store = self.lock();
        let holder = store.herd.get(store.slot_of(id)?)?;
        let held = holder.gear.at(MAIN_HAND);
        held.map(|piece| stack_of(Some(piece.item.clone())))
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::nbtfile::Tag;

    use super::*;
    use crate::creatures::species::species_of_name;

    const UUID: u128 = 0x0df7_7bde_6a03_4cca_83c1_db3d_1443_a3b3;

    fn zombie(rest: &Compound) -> Component {
        title(species_of_name("minecraft:zombie").unwrap(), UUID, rest)
    }

    fn seen(mut shown: Component) -> (Component, Option<String>, Component) {
        let insertion = shown.style.insertion.take();
        let Some(HoverEvent::ShowEntity { id, uuid, name }) = shown.style.hover.take() else {
            panic!("créature attendue au survol");
        };
        assert_eq!((id.as_str(), uuid), ("minecraft:zombie", UUID));
        (shown, insertion, *name)
    }

    #[test]
    fn une_creature_se_nomme_par_son_espece_ou_par_son_nom() {
        let insertion = Some("0df77bde-6a03-4cca-83c1-db3d1443a3b3".to_owned());
        let species = Component::translate("entity.minecraft.zombie");
        let expected = (species.clone(), insertion.clone(), species);
        assert_eq!(seen(zombie(&Compound::new())), expected);
        let mut rest = Compound::new();
        rest.set("CustomName", Tag::text("Albert"));
        let own = Component::text("Albert");
        assert_eq!(seen(zombie(&rest)), (own.clone(), insertion, own));
    }

    #[test]
    fn une_creature_partie_ne_se_nomme_plus() {
        let creatures = Creatures::new();
        let id = creatures.spawn("minecraft:zombie", [0.5, 64.0, 0.5]);
        let id = id.unwrap();
        assert_eq!(creatures.foe(id).unwrap().beast, Some(id));
        assert_eq!(creatures.mainhand_of(id), None);
        creatures.lock().links[0].gone = true;
        assert_eq!(creatures.foe(id), None);
    }
}
