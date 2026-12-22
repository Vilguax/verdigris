use tokio::net::TcpStream;

use verdigris_protocol::combat::{packet_ids, update_attributes_payload};
use verdigris_protocol::combat_tables::{SwingStyle, WornSlot, combat_traits};
use verdigris_protocol::{GameMode, ItemStack, set_equipment_payload};

use crate::attributes::Attributes;
use crate::guard::Effects;
use crate::item_slot::stack_of;
use crate::menu::MenuSlots;
use crate::player::{Inventory, ItemSlot, PlayerState, SlotUpdate, index_to_menu_slot};
use crate::survival::{Noise, play_sound_to_all, send_and_show};
use crate::{
    Framing, Session, State, emit_slot_updates, frame_arc, play_cb, push_frame, sync_equipment,
};

const EVERY_SLOT: [WornSlot; 6] = [
    WornSlot::MainHand,
    WornSlot::OffHand,
    WornSlot::Feet,
    WornSlot::Legs,
    WornSlot::Chest,
    WornSlot::Head,
];

pub(crate) fn piece_index(worn: WornSlot) -> Option<usize> {
    match worn {
        WornSlot::Head => Some(0),
        WornSlot::Chest => Some(1),
        WornSlot::Legs => Some(2),
        WornSlot::Feet => Some(3),
        WornSlot::MainHand | WornSlot::OffHand => None,
    }
}

fn item_in<'a>(
    inventory: &'a Inventory,
    menu: &'a MenuSlots,
    worn: WornSlot,
) -> Option<&'a ItemSlot> {
    match (worn, piece_index(worn)) {
        (_, Some(index)) => menu.armor[index].as_ref(),
        (WornSlot::OffHand, None) => menu.offhand.as_ref(),
        (_, None) => inventory.slots[inventory.selected].as_ref(),
    }
}

pub(crate) struct Fighter {
    pub(crate) attributes: Attributes,
    pub(crate) effects: Effects,
    worn: [Option<ItemSlot>; 6],
    scuffed: Vec<i16>,
    settled: bool,
}

impl Fighter {
    pub(crate) fn new() -> Self {
        Fighter {
            attributes: Attributes::new(),
            effects: Effects::default(),
            worn: [const { None }; 6],
            scuffed: Vec::new(),
            settled: false,
        }
    }

    pub(crate) fn renew(&mut self) {
        self.attributes = Attributes::new();
        self.effects = Effects::default();
        self.settled = false;
    }

    fn dress(&mut self, inventory: &Inventory, menu: &MenuSlots) -> Vec<WornSlot> {
        let mut changed = Vec::new();
        for (worn, known) in EVERY_SLOT.into_iter().zip(&mut self.worn) {
            let current = item_in(inventory, menu, worn);
            let differs = known.as_ref() != current;
            if differs {
                *known = current.cloned();
                changed.push(worn);
            }
            if differs || !self.settled {
                self.attributes.equip(worn, current);
            }
        }
        changed
    }
}

pub(crate) fn case_of(player: &PlayerState, worn: WornSlot) -> i16 {
    match worn {
        WornSlot::MainHand => index_to_menu_slot(player.inventory.selected),
        WornSlot::OffHand => 45,
        WornSlot::Head => 5,
        WornSlot::Chest => 6,
        WornSlot::Legs => 7,
        WornSlot::Feet => 8,
    }
}

pub(crate) fn mark_worn(player: &mut PlayerState, places: &[WornSlot]) {
    for &worn in places {
        let case = case_of(player, worn);
        if !player.fighter.scuffed.contains(&case) {
            player.fighter.scuffed.push(case);
        }
    }
}

pub(crate) fn swing_style(player: &PlayerState) -> SwingStyle {
    item_in(&player.inventory, &player.menu, WornSlot::MainHand)
        .map(|item| combat_traits(item.item, &item.components).swing)
        .unwrap_or_default()
}

pub(crate) async fn tick(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let scuffed = std::mem::take(&mut session.player.fighter.scuffed);
    let updates = scuffed.iter().map(|&case| SlotUpdate {
        menu_slot: case,
        stack: session.player.window_slot(case),
    });
    let updates = updates.collect();
    let player = &mut session.player;
    if emit_slot_updates(stream, framing, State::Play, player, updates).await {
        return true;
    }
    let fighter = &mut player.fighter;
    let settled = fighter.settled;
    let changed = fighter.dress(&player.inventory, &player.menu);
    fighter.settled = true;
    fighter
        .attributes
        .extend_reach(player.mode == GameMode::Creative);
    if settled {
        for sound in fitting_sounds(player, &changed, &scuffed) {
            let noise = Noise::of_player(&sound);
            if play_sound_to_all(stream, framing, session, noise).await {
                return true;
            }
        }
    }
    show_worn(session, &changed);
    publish_attributes(stream, framing, session).await
}

fn fitting_sounds(player: &PlayerState, changed: &[WornSlot], scuffed: &[i16]) -> Vec<String> {
    if player.mode == GameMode::Spectator {
        return Vec::new();
    }
    changed
        .iter()
        .filter(|&&worn| !scuffed.contains(&case_of(player, worn)))
        .filter_map(|&worn| {
            let item = item_in(&player.inventory, &player.menu, worn)?;
            let equippable = combat_traits(item.item, &item.components).equippable?;
            (!worn.is_hand() && equippable.fits(worn)).then_some(equippable.sound)
        })
        .collect()
}

fn show_worn(session: &Session<'_>, changed: &[WornSlot]) {
    if changed.iter().any(|worn| worn.is_hand()) {
        sync_equipment(session);
    }
    let player = &session.player;
    let pieces: Vec<(i8, ItemStack)> = changed
        .iter()
        .filter(|worn| !worn.is_hand())
        .map(|&worn| {
            let item = item_in(&player.inventory, &player.menu, worn).cloned();
            (worn.wire_id(), stack_of(item))
        })
        .collect();
    let Some((entity_id, observers)) = session.registry.update_armor(session.uuid, &pieces) else {
        return;
    };
    if !observers.is_empty()
        && let Some(frame) = frame_arc(
            play_cb::SET_EQUIPMENT,
            &set_equipment_payload(entity_id, &pieces),
        )
    {
        push_frame(&observers, &frame);
    }
}

async fn publish_attributes(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let attributes = &mut session.player.fighter.attributes;
    let changes = attributes.take_changes();
    if changes.is_empty() {
        return false;
    }
    let public = attributes.public();
    session.registry.update_attributes(session.uuid, public);
    let payload = update_attributes_payload(session.entity_id, &changes);
    let id = packet_ids::clientbound::UPDATE_ATTRIBUTES;
    send_and_show(stream, framing, session, id, &payload).await
}
