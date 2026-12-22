use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    BlockPos, Component, ContainerClick, GameMode, ItemStack, MENU_REGISTRY, World, block_of_state,
    container_block_entity_type, container_close_payload, container_set_content_payload,
    container_set_slot_payload, open_screen_payload, set_cursor_item_payload, state_to_block,
    static_registry_id,
};

use crate::craft_menu::{CraftResult, RESULT_SLOT};
use crate::item_slot::{slot_of, stack_of};
use crate::menu::{ClickOutcome, MenuKind, OpenMenu};
use crate::player::{CREATIVE_REACH, PlayerState, SURVIVAL_REACH};
use crate::{Cause, Loss};

const REACH_MARGIN: f64 = 4.0;
const WINDOW_ID_CYCLE: i32 = 100;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MenuFrame {
    Open {
        window_id: i32,
        menu_type: i32,
        title: &'static str,
    },
    Content {
        window_id: i32,
        state_id: i32,
        stacks: Vec<ItemStack>,
        cursor: ItemStack,
    },
    Slot {
        window_id: i32,
        state_id: i32,
        slot: i16,
        stack: ItemStack,
    },
    Cursor {
        stack: ItemStack,
    },
    Close {
        window_id: i32,
    },
}

impl MenuFrame {
    pub(crate) fn encode(&self) -> (i32, Vec<u8>) {
        match self {
            MenuFrame::Open {
                window_id,
                menu_type,
                title,
            } => (
                play_cb::OPEN_SCREEN,
                open_screen_payload(*window_id, *menu_type, &Component::translate(*title)),
            ),
            MenuFrame::Content {
                window_id,
                state_id,
                stacks,
                cursor,
            } => (
                play_cb::CONTAINER_SET_CONTENT,
                container_set_content_payload(*window_id, *state_id, stacks, cursor.clone()),
            ),
            MenuFrame::Slot {
                window_id,
                state_id,
                slot,
                stack,
            } => (
                play_cb::CONTAINER_SET_SLOT,
                container_set_slot_payload(*window_id, *state_id, *slot, stack.clone()),
            ),
            MenuFrame::Cursor { stack } => (
                play_cb::SET_CURSOR_ITEM,
                set_cursor_item_payload(stack.clone()),
            ),
            MenuFrame::Close { window_id } => (
                play_cb::CONTAINER_CLOSE,
                container_close_payload(*window_id),
            ),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct MenuResponse {
    pub(crate) frames: Vec<MenuFrame>,
    pub(crate) losses: Vec<Loss>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum MenuSync {
    Current(Vec<MenuFrame>),
    Invalid(i32),
}

pub(crate) struct BlockMenu {
    kind: MenuKind,
    menu_type: &'static str,
    title: &'static str,
}

pub(crate) fn menu_of_state(state: i32) -> Option<BlockMenu> {
    let name = state_to_block(state).name.as_str();
    if container_block_entity_type(state).is_some() {
        return Some(BlockMenu {
            kind: MenuKind::Container,
            menu_type: "minecraft:generic_9x3",
            title: if name == "minecraft:barrel" {
                "container.barrel"
            } else {
                "container.chest"
            },
        });
    }
    (name == "minecraft:crafting_table").then_some(BlockMenu {
        kind: MenuKind::CraftingTable,
        menu_type: "minecraft:crafting",
        title: "container.crafting",
    })
}

fn load_cells(open: &mut OpenMenu, slots: &[ItemStack]) {
    open.cells = slots.iter().cloned().map(slot_of).collect();
}

fn remember_cells(open: &mut OpenMenu) {
    open.known = open.cells.iter().cloned().map(stack_of).collect();
}

fn full_content(player: &mut PlayerState) -> Vec<MenuFrame> {
    let stacks = player.menu_contents();
    let cursor = player.cursor();
    let Some(open) = player.menu.open.as_mut() else {
        return Vec::new();
    };
    remember_cells(open);
    vec![MenuFrame::Content {
        window_id: open.window_id,
        state_id: open.next_state_id(),
        stacks,
        cursor,
    }]
}

pub(crate) fn open(player: &mut PlayerState, world: &World, pos: BlockPos) -> Vec<MenuFrame> {
    let state = world.state_at(pos.x, pos.y, pos.z) as i32;
    let Some(menu) = menu_of_state(state) else {
        return Vec::new();
    };
    let Some(menu_type) = static_registry_id(MENU_REGISTRY, menu.menu_type) else {
        return Vec::new();
    };
    let mut cells = vec![None; menu.kind.cell_count()];
    if menu.kind == MenuKind::Container {
        let Some(slots) = world.block_entity_slots(pos.x, pos.y, pos.z) else {
            return Vec::new();
        };
        cells = slots.iter().cloned().map(slot_of).collect();
    }
    let window_id = player.menu.last_window_id % WINDOW_ID_CYCLE + 1;
    player.menu.last_window_id = window_id;
    player.reset_drag();
    player.menu.open = Some(OpenMenu {
        kind: menu.kind,
        window_id,
        pos,
        block: block_of_state(state),
        state_id: 0,
        cells,
        known: Vec::new(),
        result: CraftResult::default(),
    });
    let mut frames = vec![MenuFrame::Open {
        window_id,
        menu_type,
        title: menu.title,
    }];
    frames.extend(full_content(player));
    frames
}

fn still_valid(player: &PlayerState, world: &World, open: &OpenMenu) -> bool {
    let reach = REACH_MARGIN
        + if player.mode == GameMode::Creative {
            CREATIVE_REACH
        } else {
            SURVIVAL_REACH
        };
    let gap = |eye: f64, block: i32| {
        let min = block as f64;
        eye - eye.clamp(min, min + 1.0)
    };
    let (ex, ey, ez) = player.eye_pos();
    let pos = open.pos;
    let (dx, dy, dz) = (gap(ex, pos.x), gap(ey, pos.y), gap(ez, pos.z));
    dx * dx + dy * dy + dz * dz < reach * reach
        && block_of_state(world.state_at(pos.x, pos.y, pos.z) as i32) == open.block
}

fn apply_click(player: &mut PlayerState, world: &World, packet: &ContainerClick) -> ClickOutcome {
    let container = player
        .menu
        .open
        .as_ref()
        .filter(|open| open.kind == MenuKind::Container)
        .map(|open| open.pos);
    let run = |player: &mut PlayerState| {
        if player.mode == GameMode::Spectator {
            return ClickOutcome::default();
        }
        player.container_click(packet.slot, packet.button, packet.mode)
    };
    let Some(pos) = container else {
        return run(player);
    };
    world
        .with_container(pos.x, pos.y, pos.z, |slots| {
            if let Some(open) = player.menu.open.as_mut() {
                load_cells(open, slots);
            }
            let outcome = run(player);
            if let Some(open) = player.menu.open.as_ref() {
                for (slot, cell) in slots.iter_mut().zip(&open.cells) {
                    *slot = stack_of(cell.clone());
                }
            }
            outcome
        })
        .unwrap_or_default()
}

pub(crate) fn click(
    player: &mut PlayerState,
    world: &World,
    packet: &ContainerClick,
) -> MenuResponse {
    let state_match = match &player.menu.open {
        Some(open)
            if open.window_id == packet.container_id
                && packet.slot < open.kind.slot_count()
                && still_valid(player, world, open) =>
        {
            open.state_id == packet.state_id
        }
        _ => return MenuResponse::default(),
    };
    let outcome = apply_click(player, world, packet);
    let losses = outcome
        .dropped
        .iter()
        .map(|stack| Loss {
            stack: stack.clone().into(),
            cause: Cause::Click(packet.mode),
        })
        .collect();
    let mut frames = result_frames(player, &outcome);
    if state_match && player.mode != GameMode::Spectator {
        frames.extend(corrections(player, packet, &outcome));
    } else {
        frames.extend(full_content(player));
    }
    MenuResponse { frames, losses }
}

fn result_frames(player: &mut PlayerState, outcome: &ClickOutcome) -> Vec<MenuFrame> {
    let Some(open) = player.menu.open.as_mut() else {
        return Vec::new();
    };
    outcome
        .results
        .iter()
        .map(|stack| MenuFrame::Slot {
            window_id: open.window_id,
            state_id: open.next_state_id(),
            slot: RESULT_SLOT,
            stack: stack.clone(),
        })
        .collect()
}

fn corrections(
    player: &mut PlayerState,
    packet: &ContainerClick,
    outcome: &ClickOutcome,
) -> Vec<MenuFrame> {
    let contents = player.menu_contents();
    let cursor = player.cursor();
    let Some(open) = player.menu.open.as_mut() else {
        return Vec::new();
    };
    let first_cell = open.kind.first_cell();
    let mut frames = Vec::new();
    for (slot, stack) in (0i16..).zip(contents) {
        let predicted = packet
            .changed_slots
            .iter()
            .rev()
            .find(|(changed, _)| *changed == slot)
            .map(|(_, hashed)| hashed);
        let mismatch = match predicted {
            Some(hashed) => !hashed.matches(&stack),
            None => {
                let known = usize::try_from(slot - first_cell)
                    .ok()
                    .and_then(|index| open.known.get(index));
                match known {
                    Some(known) => *known != stack,
                    None => outcome.changed.contains(&slot),
                }
            }
        };
        if mismatch {
            frames.push(MenuFrame::Slot {
                window_id: open.window_id,
                state_id: open.next_state_id(),
                slot,
                stack,
            });
        }
    }
    remember_cells(open);
    if !packet.carried.matches(&cursor) {
        frames.push(MenuFrame::Cursor { stack: cursor });
    }
    frames
}

pub(crate) fn sync(player: &mut PlayerState, world: &World) -> MenuSync {
    let Some(open) = &player.menu.open else {
        return MenuSync::Current(Vec::new());
    };
    if !still_valid(player, world, open) {
        return MenuSync::Invalid(open.window_id);
    }
    if open.kind != MenuKind::Container {
        return MenuSync::Current(Vec::new());
    }
    let (window_id, pos) = (open.window_id, open.pos);
    let Some(slots) = world.block_entity_slots(pos.x, pos.y, pos.z) else {
        return MenuSync::Invalid(window_id);
    };
    let Some(open) = player.menu.open.as_mut() else {
        return MenuSync::Current(Vec::new());
    };
    let mut frames = Vec::new();
    for (slot, stack) in (0i16..).zip(&slots) {
        if open.known[slot as usize] != *stack {
            frames.push(MenuFrame::Slot {
                window_id,
                state_id: open.next_state_id(),
                slot,
                stack: stack.clone(),
            });
        }
    }
    load_cells(open, &slots);
    remember_cells(open);
    MenuSync::Current(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{ActionResult, Inventory, ItemSlot, SPAWN};
    use verdigris_protocol::{ClickType, HashedStack, UseItemOn, default_state_of_name};

    const POS: BlockPos = BlockPos { x: 2, y: -60, z: 0 };
    const STONE: i32 = 1;

    fn stack(count: i32) -> ItemStack {
        ItemStack::new(STONE, count)
    }

    fn cell(count: i32) -> Option<ItemSlot> {
        Some(ItemSlot::new(STONE, count))
    }

    fn world_with(name: &str) -> World {
        let world = World::flat().unwrap();
        world.set_state(
            POS.x,
            POS.y,
            POS.z,
            default_state_of_name(name).unwrap() as u16,
        );
        world
    }

    fn player(mode: GameMode) -> PlayerState {
        PlayerState::with_inventory(mode, SPAWN, Inventory::new())
    }

    fn packet(player: &PlayerState, slot: i16, button: i8, mode: ClickType) -> ContainerClick {
        let open = player.menu.open.as_ref().unwrap();
        ContainerClick {
            container_id: open.window_id,
            state_id: open.state_id,
            slot,
            button,
            mode,
            changed_slots: Vec::new(),
            carried: HashedStack::Empty,
        }
    }

    fn act(player: &mut PlayerState, world: &World, slot: i16, mode: ClickType) -> MenuResponse {
        let packet = packet(player, slot, 0, mode);
        click(player, world, &packet)
    }

    fn slots(world: &World) -> [ItemStack; 27] {
        world.block_entity_slots(POS.x, POS.y, POS.z).unwrap()
    }

    fn use_on(player: &mut PlayerState, world: &World, hand: i32) -> ActionResult {
        player.handle_use_item_on(
            world,
            UseItemOn {
                hand,
                pos: POS,
                face: 1,
                cursor: [0.5, 1.0, 0.5],
                inside: false,
                world_border_hit: false,
                sequence: 9,
            },
        )
    }

    #[test]
    fn each_block_opens_its_own_screen() {
        for (name, menu, title, count) in [
            (
                "minecraft:chest",
                "minecraft:generic_9x3",
                "container.chest",
                63,
            ),
            (
                "minecraft:trapped_chest",
                "minecraft:generic_9x3",
                "container.chest",
                63,
            ),
            (
                "minecraft:barrel",
                "minecraft:generic_9x3",
                "container.barrel",
                63,
            ),
            (
                "minecraft:crafting_table",
                "minecraft:crafting",
                "container.crafting",
                46,
            ),
        ] {
            let world = world_with(name);
            let mut player = player(GameMode::Survival);
            let frames = open(&mut player, &world, POS);
            assert_eq!(
                frames[0],
                MenuFrame::Open {
                    window_id: 1,
                    menu_type: static_registry_id(MENU_REGISTRY, menu).unwrap(),
                    title,
                }
            );
            match &frames[1] {
                MenuFrame::Content {
                    state_id, stacks, ..
                } => {
                    assert_eq!((*state_id, stacks.len()), (1, count), "{name}");
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(menu_of_state(1).is_none());
    }

    #[test]
    fn right_click_opens_unless_sneaking_with_an_item() {
        let world = world_with("minecraft:chest");
        let opened = ActionResult::OpenMenu { pos: POS, ack: 9 };
        let mut player = player(GameMode::Survival);
        assert_eq!(use_on(&mut player, &world, 0), opened);
        assert_ne!(use_on(&mut player, &world, 1), opened);
        player.sneaking = true;
        assert_eq!(use_on(&mut player, &world, 0), opened);
        player.menu.offhand = cell(1);
        assert_ne!(use_on(&mut player, &world, 0), opened);
        player.mode = GameMode::Spectator;
        assert_eq!(use_on(&mut player, &world, 0), opened);
        player.pos.0 += 30.0;
        assert_ne!(use_on(&mut player, &world, 0), opened);
    }

    #[test]
    fn window_ids_cycle_from_one_to_one_hundred() {
        let world = world_with("minecraft:chest");
        let mut player = player(GameMode::Survival);
        for expected in (1..=100).chain([1, 2]) {
            open(&mut player, &world, POS);
            assert_eq!(player.menu.open.as_ref().unwrap().window_id, expected);
        }
    }

    #[test]
    fn quick_move_goes_to_chest_front_and_back_to_hotbar_end() {
        let world = world_with("minecraft:chest");
        let mut player = player(GameMode::Survival);
        player.inventory.slots[0] = cell(40);
        open(&mut player, &world, POS);
        act(&mut player, &world, 54, ClickType::QuickMove);
        assert_eq!(slots(&world)[0], stack(40));
        assert_eq!(player.inventory.slots[0], None);
        act(&mut player, &world, 0, ClickType::QuickMove);
        assert_eq!(slots(&world)[0], ItemStack::Empty);
        assert_eq!(player.inventory.slots[8], cell(40));
    }

    #[test]
    fn swap_and_pickup_all_cover_the_first_chest_cell() {
        let world = world_with("minecraft:barrel");
        let mut player = player(GameMode::Survival);
        player.menu.offhand = cell(5);
        open(&mut player, &world, POS);
        let swap = packet(&player, 0, 40, ClickType::Swap);
        click(&mut player, &world, &swap);
        assert_eq!(slots(&world)[0], stack(5));
        assert_eq!(player.menu.offhand, None);
        player.menu.cursor = cell(1);
        act(&mut player, &world, 10, ClickType::PickupAll);
        assert_eq!(player.menu.cursor, cell(6));
        assert_eq!(slots(&world)[0], ItemStack::Empty);
    }

    #[test]
    fn two_players_cannot_take_the_same_stack() {
        let world = world_with("minecraft:chest");
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 4, stack(64));
        let mut alice = player(GameMode::Survival);
        let mut bob = player(GameMode::Survival);
        open(&mut alice, &world, POS);
        open(&mut bob, &world, POS);
        act(&mut alice, &world, 4, ClickType::Pickup);
        assert_eq!(alice.menu.cursor, cell(64));
        let response = act(&mut bob, &world, 4, ClickType::Pickup);
        assert_eq!(bob.menu.cursor, None);
        assert_eq!(
            response.frames,
            vec![MenuFrame::Slot {
                window_id: 1,
                state_id: 2,
                slot: 4,
                stack: ItemStack::Empty,
            }]
        );
        assert_eq!(sync(&mut bob, &world), MenuSync::Current(Vec::new()));
    }

    #[test]
    fn viewers_receive_each_change_once() {
        let world = world_with("minecraft:chest");
        let mut bob = player(GameMode::Survival);
        open(&mut bob, &world, POS);
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 26, stack(3));
        assert_eq!(
            sync(&mut bob, &world),
            MenuSync::Current(vec![MenuFrame::Slot {
                window_id: 1,
                state_id: 2,
                slot: 26,
                stack: stack(3),
            }])
        );
        assert_eq!(sync(&mut bob, &world), MenuSync::Current(Vec::new()));
    }

    #[test]
    fn matching_prediction_is_silent_and_stale_state_resyncs() {
        let world = world_with("minecraft:chest");
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 0, stack(2));
        let mut player = player(GameMode::Survival);
        open(&mut player, &world, POS);
        let mut good = packet(&player, 0, 0, ClickType::Pickup);
        good.changed_slots = vec![(0, HashedStack::Empty)];
        good.carried = HashedStack::Item {
            item: STONE,
            count: 2,
            added: Vec::new(),
            removed: Vec::new(),
        };
        assert!(click(&mut player, &world, &good).frames.is_empty());
        let mut stale = packet(&player, 1, 0, ClickType::Pickup);
        stale.state_id -= 1;
        let response = click(&mut player, &world, &stale);
        assert_eq!(slots(&world)[1], stack(2));
        assert!(matches!(
            response.frames.as_slice(),
            [MenuFrame::Content { .. }]
        ));
    }

    #[test]
    fn wrong_window_or_slot_changes_nothing() {
        let world = world_with("minecraft:chest");
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 0, stack(2));
        let mut player = player(GameMode::Survival);
        open(&mut player, &world, POS);
        let mut wrong = packet(&player, 0, 0, ClickType::Pickup);
        wrong.container_id = 0;
        assert!(click(&mut player, &world, &wrong).frames.is_empty());
        let beyond = packet(&player, 63, 0, ClickType::Pickup);
        assert!(click(&mut player, &world, &beyond).frames.is_empty());
        assert_eq!(slots(&world)[0], stack(2));
        assert_eq!(player.menu.cursor, None);
    }

    #[test]
    fn spectator_looks_without_touching() {
        let world = world_with("minecraft:chest");
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 0, stack(2));
        let mut player = player(GameMode::Spectator);
        open(&mut player, &world, POS);
        let response = act(&mut player, &world, 0, ClickType::QuickMove);
        assert!(matches!(
            response.frames.as_slice(),
            [MenuFrame::Content { .. }]
        ));
        assert_eq!(slots(&world)[0], stack(2));
        assert_eq!(player.inventory, Inventory::new());
    }

    #[test]
    fn destroyed_or_distant_block_invalidates_and_blocks_clicks() {
        for far in [false, true] {
            let world = world_with("minecraft:chest");
            world.set_block_entity_slot(POS.x, POS.y, POS.z, 0, stack(2));
            let mut player = player(GameMode::Survival);
            open(&mut player, &world, POS);
            if far {
                player.pos.0 -= 20.0;
            } else {
                world.set_state(POS.x, POS.y, POS.z, 0);
            }
            assert!(
                act(&mut player, &world, 0, ClickType::Pickup)
                    .frames
                    .is_empty()
            );
            assert_eq!(player.menu.cursor, None);
            assert_eq!(sync(&mut player, &world), MenuSync::Invalid(1));
        }
    }

    #[test]
    fn closing_a_chest_returns_only_the_cursor() {
        let world = world_with("minecraft:chest");
        world.set_block_entity_slot(POS.x, POS.y, POS.z, 0, stack(2));
        let mut player = player(GameMode::Survival);
        open(&mut player, &world, POS);
        player.menu.cursor = cell(7);
        let outcome = player.container_close();
        assert!(outcome.dropped.is_empty());
        assert_eq!(player.inventory.slots[0], cell(7));
        assert_eq!(player.inventory.slots.iter().flatten().count(), 1);
        assert_eq!(slots(&world)[0], stack(2));
        assert!(player.menu.open.is_none());
    }

    #[test]
    fn crafting_table_fills_grid_then_returns_it_on_close() {
        let world = world_with("minecraft:crafting_table");
        let mut player = player(GameMode::Survival);
        player.inventory.slots[0] = cell(10);
        open(&mut player, &world, POS);
        act(&mut player, &world, 37, ClickType::QuickMove);
        assert_eq!(player.menu_contents()[1], stack(10));
        assert_eq!(player.inventory.slots[0], None);
        act(&mut player, &world, 1, ClickType::QuickMove);
        assert_eq!(player.menu_contents()[10], stack(10));
        act(&mut player, &world, 10, ClickType::QuickMove);
        let outcome = player.container_close();
        assert!(outcome.dropped.is_empty());
        assert_eq!(player.inventory.slots[0], cell(10));
        assert_eq!(player.inventory.slots.iter().flatten().count(), 1);
    }
}
