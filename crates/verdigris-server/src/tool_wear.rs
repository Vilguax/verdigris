use verdigris_protocol::survival::{entity_event_payload, packet_ids};
use verdigris_protocol::{State, destroy_speed, tool_of};

use crate::dice::Luck;
use crate::player::{SlotUpdate, index_to_menu_slot};
use crate::survival::send_and_show;
use crate::transport::ClientStream as TcpStream;
use crate::wear::{Worn, wear};
use crate::{Framing, Session, emit_slot_updates, sync_equipment};

const MAIN_HAND_BREAKS: i8 = 47;

pub(crate) fn cost_of_breaking(state: i32, tool: Option<i32>) -> i32 {
    if destroy_speed(state) == 0.0 {
        return 0;
    }
    tool.and_then(tool_of)
        .map_or(0, |tool| tool.damage_per_block)
}

pub(crate) fn settle(session: &mut Session<'_>) -> Worn {
    let points = session.player.digging.take_strain();
    if points <= 0 {
        return Worn::Untouched;
    }
    let inventory = &mut session.player.inventory;
    let held = &mut inventory.slots[inventory.selected];
    wear(held, points, &mut Luck(&mut session.rng))
}

pub(crate) async fn show(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    worn: Worn,
) -> bool {
    if worn == Worn::Untouched {
        return false;
    }
    if worn == Worn::Broken {
        let id = packet_ids::clientbound::ENTITY_EVENT;
        let shattered = entity_event_payload(session.entity_id, MAIN_HAND_BREAKS);
        if send_and_show(stream, framing, session, id, &shattered).await {
            return true;
        }
    }
    sync_equipment(session);
    let menu_slot = index_to_menu_slot(session.player.inventory.selected);
    let update = SlotUpdate {
        menu_slot,
        stack: session.player.window_slot(menu_slot),
    };
    emit_slot_updates(
        stream,
        framing,
        State::Play,
        &mut session.player,
        vec![update],
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::{default_state_of_name, item_id_of_name};

    #[test]
    fn cout_d_un_bloc_selon_l_outil() {
        for (block, tool, points) in [
            ("stone", "iron_pickaxe", 1),
            ("stone", "iron_sword", 2),
            ("stone", "stick", 0),
            ("dirt", "wooden_axe", 1),
            ("oak_leaves", "shears", 1),
            ("short_grass", "shears", 0),
            ("torch", "iron_sword", 0),
        ] {
            let state = default_state_of_name(&format!("minecraft:{block}")).unwrap();
            let tool = item_id_of_name(&format!("minecraft:{tool}"));
            assert!(tool.is_some());
            assert_eq!(cost_of_breaking(state, tool), points, "{block} {tool:?}");
            assert_eq!(cost_of_breaking(state, None), 0);
        }
    }
}
