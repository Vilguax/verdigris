use std::sync::Arc;

use tokio::net::TcpStream;
use tracing::{debug, info};

use verdigris_protocol::damage::{FALL, GENERIC_KILL, damage_type};
use verdigris_protocol::survival::{
    DeathLocation, ENTITY_EVENT_DEATH, ENTITY_EVENT_POOF, OVERWORLD, entity_event_payload,
    packet_ids, player_combat_kill_payload,
};
use verdigris_protocol::{
    Arg, BlockPos, Component, GameMode, ItemStack, container_set_slot_payload, player_display_name,
    remove_entities_payload, set_cursor_item_payload, system_chat_payload,
};

use crate::craft_menu::RESULT_SLOT;
use crate::experience;
use crate::fall::FallPlace;
use crate::player::PlayerState;
use crate::registry::{PlayerHandle, PlayerRegistry};
use crate::survival::{self, send, send_and_show, send_to_all};
use crate::vitals::DamageSource;
use crate::{
    Framing, Session, State, force_close_menu, frame_arc, play_cb, push_frame, send_selector_error,
    send_system_line, sync_equipment, teleport,
};

struct Loot {
    eye: [f64; 3],
    stacks: Vec<ItemStack>,
    emptied: Vec<i16>,
    cursor_emptied: bool,
}

fn collect_loot(player: &mut PlayerState) -> Loot {
    let mut loot = Loot {
        eye: player.bucket_eye(),
        stacks: Vec::new(),
        emptied: Vec::new(),
        cursor_emptied: false,
    };
    if player.window_slot(RESULT_SLOT) != ItemStack::Empty {
        loot.emptied.push(RESULT_SLOT);
    }
    for case in 1..=45 {
        let stack = player.window_slot(case);
        if stack == ItemStack::Empty {
            continue;
        }
        player.set_window_slot(case, ItemStack::Empty);
        loot.emptied.push(case);
        loot.stacks.push(stack);
    }
    let held = player.cursor();
    if held != ItemStack::Empty {
        player.menu.cursor = None;
        loot.cursor_emptied = true;
        loot.stacks.push(held);
    }
    player.menu.results.clear();
    player.reset_drag();
    loot
}

fn spill(session: &Session<'_>, loot: Loot) {
    if loot.stacks.is_empty() {
        return;
    }
    info!(
        player = %session.player.name,
        piles = loot.stacks.len(),
        "inventaire jeté à la mort"
    );
    session.registry.items.burst(loot.eye, loot.stacks);
}

pub(crate) fn discard_inventory(player: &mut PlayerState) {
    for stack in collect_loot(player).stacks {
        debug!(player = %player.name, ?stack, "pile effacée à la réapparition");
    }
}

pub(crate) fn block_of((x, y, z): (f64, f64, f64)) -> BlockPos {
    BlockPos {
        x: x.floor() as i32,
        y: y.floor() as i32,
        z: z.floor() as i32,
    }
}

fn death_key(source: &DamageSource, accident: Option<FallPlace>) -> String {
    match (accident, damage_type(source.kind)) {
        (Some(place), _) if source.kind == FALL => place.death_message_key().to_owned(),
        (_, Some(kind)) => kind.death_message_key(),
        (_, None) => "death.attack.generic".to_owned(),
    }
}

fn death_message(key: String, name: &str, uuid: u128) -> Component {
    Component::translate(key).with(Arg::Comp(Box::new(player_display_name(name, uuid))))
}

pub(crate) async fn die(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
) -> bool {
    let entity_id = session.entity_id;
    let key = death_key(source, session.player.survival.fall.accident());
    let message = death_message(key, &session.player.name, session.uuid);
    info!(player = %session.player.name, degats = source.kind, "mort du joueur");
    let screen = player_combat_kill_payload(entity_id, &message);
    let id = packet_ids::clientbound::PLAYER_COMBAT_KILL;
    if send(stream, framing, id, &screen).await
        || tell_everyone(stream, framing, session, &message).await
    {
        return true;
    }
    if session.player.mode != GameMode::Spectator {
        experience::spill(session);
        if lose_inventory(stream, framing, session).await {
            return true;
        }
    }
    session.player.survival.drop_meal();
    session.player.digging.abandon();
    session.player.survival.last_death = Some(DeathLocation {
        dimension: OVERWORLD.to_owned(),
        pos: block_of(session.player.pos),
    });
    let collapse = entity_event_payload(entity_id, ENTITY_EVENT_DEATH);
    let id = packet_ids::clientbound::ENTITY_EVENT;
    send_and_show(stream, framing, session, id, &collapse).await
        || survival::publish_data(stream, framing, session).await
        || survival::send_gauges(stream, framing, session).await
}

async fn tell_everyone(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &Session<'_>,
    message: &Component,
) -> bool {
    let line = system_chat_payload(message, false);
    send_to_all(stream, framing, session, play_cb::SYSTEM_CHAT, &line).await
}

async fn lose_inventory(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let window = session.player.menu.open.as_ref().map(|open| open.window_id);
    if let Some(window_id) = window
        && force_close_menu(stream, framing, State::Play, session, window_id).await
    {
        return true;
    }
    let loot = collect_loot(&mut session.player);
    for &case in &loot.emptied {
        let state_id = session.player.next_container_state_id();
        let emptied = container_set_slot_payload(0, state_id, case, ItemStack::Empty);
        if send(stream, framing, play_cb::CONTAINER_SET_SLOT, &emptied).await {
            return true;
        }
    }
    if loot.cursor_emptied {
        let emptied = set_cursor_item_payload(ItemStack::Empty);
        if send(stream, framing, play_cb::SET_CURSOR_ITEM, &emptied).await {
            return true;
        }
    }
    spill(session, loot);
    sync_equipment(session);
    false
}

pub(crate) async fn vanish(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let entity_id = session.entity_id;
    let smoke = entity_event_payload(entity_id, ENTITY_EVENT_POOF);
    let id = packet_ids::clientbound::ENTITY_EVENT;
    send_and_show(stream, framing, session, id, &smoke).await
        || withdraw(stream, framing, session).await
}

pub(crate) async fn withdraw(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let entity_id = session.entity_id;
    let withdrawal = session.registry.withdraw(session.uuid);
    let removal = remove_entities_payload(&[entity_id]);
    if let Some(frame) = frame_arc(play_cb::REMOVE_ENTITIES, &removal) {
        push_frame(&withdrawal.observers, &frame);
    }
    if withdrawal.seen.is_empty() {
        return false;
    }
    let unseen = remove_entities_payload(&withdrawal.seen);
    send(stream, framing, play_cb::REMOVE_ENTITIES, &unseen).await
}

pub(crate) fn find_victims(
    registry: &PlayerRegistry,
    author: u128,
    from: (f64, f64, f64),
    token: &str,
    rng: &mut u64,
) -> Result<Vec<PlayerHandle>, teleport::SelectError> {
    let mut victims = teleport::resolve_targets(registry.players(), author, from, token, rng)?;
    victims.retain(|victim| registry.is_alive(victim.uuid));
    if victims.is_empty() {
        return Err(teleport::SelectError::NotFound);
    }
    Ok(victims)
}

pub(crate) fn strike_down(registry: &PlayerRegistry, victim: &PlayerHandle) {
    let source = DamageSource::environment(GENERIC_KILL);
    registry.hurt(victim.uuid, source, f32::MAX);
}

pub(crate) fn kill_feedback(targets: &[PlayerHandle]) -> Component {
    match targets {
        [target] => Component::translate("commands.kill.success.single").with(Arg::Comp(Box::new(
            player_display_name(&target.name, target.uuid),
        ))),
        _ => Component::translate("commands.kill.success.multiple")
            .with(Arg::Int(targets.len() as i32)),
    }
}

pub(crate) async fn handle_kill(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    args: &str,
) -> bool {
    let token = args.split_whitespace().next().unwrap_or("@s");
    let from = session.player.pos;
    let registry = Arc::clone(&session.registry);
    let found = find_victims(&registry, session.uuid, from, token, &mut session.rng);
    let targets = match found {
        Ok(targets) => targets,
        Err(err) => return send_selector_error(stream, framing, err, token).await,
    };
    let source = DamageSource::environment(GENERIC_KILL);
    for target in &targets {
        if target.uuid != session.uuid {
            strike_down(&registry, target);
        } else if survival::hurt(stream, framing, session, &source, f32::MAX).await {
            return true;
        }
    }
    send_system_line(stream, framing, &kill_feedback(&targets)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::ItemSlot;
    use verdigris_protocol::Content;
    use verdigris_protocol::damage::OUT_OF_WORLD;

    #[test]
    fn butin_complet_avec_position() {
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        player.pos = (1.5, -200.0, 2.5);
        for (case, pile) in [
            (2, ItemStack::new(1, 1)),
            (9, ItemStack::new(1, 64)),
            (36, ItemStack::new(55, 3)),
            (45, ItemStack::new(1, 2)),
        ] {
            player.set_window_slot(case, pile);
        }
        player.menu.cursor = Some(ItemSlot::new(1, 5));
        let loot = collect_loot(&mut player);
        assert_eq!(loot.eye, [1.5, -200.0 + 1.62, 2.5]);
        assert_eq!(loot.emptied, [0, 2, 9, 36, 45]);
        assert!(loot.cursor_emptied);
        assert_eq!(
            loot.stacks,
            [
                ItemStack::new(1, 1),
                ItemStack::new(1, 64),
                ItemStack::new(55, 3),
                ItemStack::new(1, 2),
                ItemStack::new(1, 5)
            ]
        );
        assert!((0..46).all(|case| player.window_slot(case) == ItemStack::Empty));
        assert_eq!(player.cursor(), ItemStack::Empty);
        let nothing = collect_loot(&mut player);
        assert!(nothing.stacks.is_empty() && nothing.emptied.is_empty());
    }

    #[test]
    fn la_grille_tombe_mais_pas_son_resultat() {
        let planks = verdigris_protocol::item_id_of_name("minecraft:oak_planks").unwrap();
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        for case in 1..=4 {
            player.set_window_slot(case, ItemStack::new(planks, 1));
        }
        assert_ne!(player.window_slot(RESULT_SLOT), ItemStack::Empty);
        let loot = collect_loot(&mut player);
        assert_eq!(loot.stacks, vec![ItemStack::new(planks, 1); 4]);
        assert_eq!(loot.emptied, [0, 1, 2, 3, 4]);
        assert_eq!(player.window_slot(RESULT_SLOT), ItemStack::Empty);
        assert!(player.menu.results.is_empty(), "aucune trame en retard");
    }

    #[test]
    fn message_avec_le_nom_cliquable() {
        let source = DamageSource::environment(OUT_OF_WORLD);
        let message = death_message(death_key(&source, None), "Alice", 7);
        let Content::Translatable { key, args } = message.content else {
            panic!("message traduisible attendu");
        };
        assert_eq!(key, "death.attack.outOfWorld");
        assert_eq!(args, [Arg::Comp(Box::new(player_display_name("Alice", 7)))]);
    }

    #[test]
    fn longue_chute_nomme_le_lieu() {
        let key = |kind, place| death_key(&DamageSource::environment(kind), place);
        assert_eq!(key(FALL, None), "death.attack.fall");
        assert_eq!(
            key(FALL, Some(FallPlace::Ladder)),
            "death.fell.accident.ladder"
        );
        assert_eq!(
            key(OUT_OF_WORLD, Some(FallPlace::Generic)),
            "death.attack.outOfWorld"
        );
    }
}
