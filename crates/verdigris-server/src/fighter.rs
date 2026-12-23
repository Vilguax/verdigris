use verdigris_protocol::combat::{packet_ids, update_attributes_payload};
use verdigris_protocol::combat_tables::{SwingStyle, WornSlot, combat_traits};
use verdigris_protocol::{
    GameMode, ItemStack, block_changed_ack_payload, set_entity_motion_payload,
    set_equipment_payload,
};

use crate::attributes::Attributes;
use crate::brandish::Cooldowns;
use crate::feud::Feud;
use crate::guard::Effects;
use crate::item_slot::stack_of;
use crate::melee::Engagements;
use crate::menu::MenuSlots;
use crate::motion::{Audience, Medium, Motion};
use crate::player::{Inventory, ItemSlot, PlayerState, SlotUpdate, index_to_menu_slot};
use crate::survival::{Noise, play_sound_to_all, send, send_and_show, show};
use crate::teleport::seed_rng;
use crate::transport::ClientStream as TcpStream;
use crate::vitals::Immersion;
use crate::{
    Framing, Session, State, emit_click_frames, emit_slot_updates, frame_arc, on_ground_flag,
    play_cb, push_frame, sync_equipment, whole_inventory,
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
    pub(crate) motion: Motion,
    pub(crate) strength: i32,
    pub(crate) engagements: Engagements,
    pub(crate) own_rng: u64,
    pub(crate) head: f32,
    pub(crate) cooldowns: Cooldowns,
    pub(crate) feud: Feud,
    held: Option<i32>,
    worn: [Option<ItemSlot>; 6],
    scuffed: Vec<i16>,
    scuffed_next: Vec<i16>,
    outdated: bool,
    owed: Option<i32>,
    settled: bool,
}

impl Fighter {
    pub(crate) fn new() -> Self {
        Fighter {
            attributes: Attributes::new(),
            effects: Effects::default(),
            motion: Motion::default(),
            strength: 0,
            engagements: Engagements::default(),
            own_rng: seed_rng(),
            head: 0.0,
            cooldowns: Cooldowns::default(),
            feud: Feud::default(),
            held: None,
            worn: [const { None }; 6],
            scuffed: Vec::new(),
            scuffed_next: Vec::new(),
            outdated: false,
            owed: None,
            settled: false,
        }
    }

    pub(crate) fn renew(&mut self) {
        self.attributes = Attributes::new();
        self.effects = Effects::default();
        self.motion = Motion::default();
        self.strength = 0;
        self.cooldowns = Cooldowns::default();
        self.feud = Feud::default();
        self.settled = false;
    }

    pub(crate) fn scuff(&mut self, case: i16) {
        if !self.scuffed.contains(&case) {
            self.scuffed.push(case);
        }
    }

    pub(crate) fn is_scuffed(&self) -> bool {
        self.outdated || !self.scuffed.is_empty()
    }

    pub(crate) fn scuff_next(&mut self, case: i16) {
        self.scuffed_next.push(case);
    }

    pub(crate) fn outdate(&mut self) {
        self.outdated = true;
    }

    pub(crate) fn owe(&mut self, sequence: i32) {
        self.owed = self.owed.max(Some(sequence));
    }

    fn recharge(&mut self, held: Option<i32>) {
        self.strength = self.strength.saturating_add(1);
        if self.held != held {
            self.held = held;
            self.strength = 0;
        }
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
        player.fighter.scuff(case);
    }
}

pub(crate) fn swing_style(player: &PlayerState, worn: WornSlot) -> SwingStyle {
    item_in(&player.inventory, &player.menu, worn)
        .map(|item| combat_traits(item.item, &item.components).swing)
        .unwrap_or_default()
}

pub(crate) async fn tick(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    if publish_motion(stream, framing, session).await {
        return true;
    }
    let fighter = &mut session.player.fighter;
    fighter.head = session.player.yaw;
    let outdated = std::mem::take(&mut fighter.outdated);
    let next = std::mem::take(&mut fighter.scuffed_next);
    let mut scuffed = std::mem::replace(&mut fighter.scuffed, next);
    scuffed.sort_unstable();
    let player = &mut session.player;
    let closed = if outdated {
        let whole = [whole_inventory(player)];
        emit_click_frames(stream, framing, State::Play, &whole).await
    } else {
        let updates = scuffed.iter().map(|&case| SlotUpdate {
            menu_slot: case,
            stack: player.window_slot(case),
        });
        let updates = updates.collect();
        emit_slot_updates(stream, framing, State::Play, player, updates).await
    };
    if closed {
        return true;
    }
    if let Some(sequence) = player.fighter.owed.take() {
        let ack = block_changed_ack_payload(sequence);
        if send(stream, framing, play_cb::BLOCK_CHANGED_ACK, &ack).await {
            return true;
        }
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
    if outdated || !scuffed.is_empty() || changed.iter().any(|worn| worn.is_hand()) {
        sync_equipment(session);
    }
    show_worn(session, &changed);
    let held = item_in(
        &session.player.inventory,
        &session.player.menu,
        WornSlot::MainHand,
    );
    let held = held.map(|item| item.item);
    session.player.fighter.recharge(held);
    session.player.fighter.engagements.tick();
    publish_attributes(stream, framing, session).await
}

async fn publish_motion(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let news = session.player.fighter.motion.take_news();
    let medium = Medium {
        on_ground: on_ground_flag(session.view.flags),
        in_water: session.player.survival.water != Immersion::Dry,
        flying: session.player.flying,
    };
    session.player.fighter.motion.step(medium);
    let Some((audience, velocity)) = news else {
        return false;
    };
    let payload = set_entity_motion_payload(session.entity_id, velocity);
    let id = play_cb::SET_ENTITY_MOTION;
    match audience {
        Audience::Everyone => send_and_show(stream, framing, session, id, &payload).await,
        Audience::Others => {
            show(session, id, &payload);
            false
        }
    }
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
