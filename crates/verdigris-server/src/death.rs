use std::sync::Arc;

use tracing::{debug, info};

use verdigris_protocol::damage::GENERIC_KILL;
use verdigris_protocol::survival::{
    DeathLocation, ENTITY_EVENT_DEATH, ENTITY_EVENT_POOF, OVERWORLD, entity_event_payload,
    packet_ids, player_combat_kill_payload,
};
use verdigris_protocol::{
    Arg, BlockPos, Component, GameMode, ItemStack, container_set_slot_payload,
    named_item_component, player_display_name, remove_entities_payload, set_cursor_item_payload,
    system_chat_payload,
};

use crate::container_menu::MenuFrame;
use crate::craft_menu::RESULT_SLOT;
use crate::experience;
use crate::feud::{Epitaph, Foe};
use crate::player::PlayerState;
use crate::registry::{PlayerHandle, PlayerRegistry};
use crate::survival::{self, send, send_and_show, send_to_all};
use crate::transport::ClientStream as TcpStream;
use crate::vitals::DamageSource;
use crate::{
    CloseFrame, Framing, Session, close_response, frame_arc, play_cb, push_frame,
    send_selector_error, send_system_line, sync_equipment, teleport, throw_losses,
};

pub(crate) type Losses = Vec<(i32, Vec<u8>)>;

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

fn death_message(epitaph: &Epitaph, victim: &Foe, weapon: Option<Component>) -> Component {
    let named = |foe: &Foe| Arg::Comp(Box::new(foe.title.clone()));
    let weapon = weapon.filter(|_| epitaph.shows_weapon);
    let key = match weapon {
        Some(_) => format!("{}.item", epitaph.key),
        None => epitaph.key.clone(),
    };
    let mut message = Component::translate(key).with(named(victim));
    if let Some(killer) = &epitaph.killer {
        message = message.with(named(killer));
    }
    match weapon {
        Some(weapon) => message.with(Arg::Comp(Box::new(weapon))),
        None => message,
    }
}

fn weapon_of(registry: &PlayerRegistry, killer: Option<&Foe>) -> Option<Component> {
    let killer = killer?;
    let held = match killer.beast {
        Some(id) => registry.creatures.mainhand_of(id),
        None => registry.mainhand_of(killer.uuid),
    };
    match held? {
        ItemStack::Empty => None,
        ItemStack::Item {
            count,
            item,
            components,
        } => named_item_component(item, count, &components),
    }
}

fn dig_grave(player: &mut PlayerState) {
    player.survival.last_death = Some(DeathLocation {
        dimension: OVERWORLD.to_owned(),
        pos: block_of(player.pos),
    });
}

pub(crate) fn settle(session: &mut Session<'_>) -> Losses {
    dig_grave(&mut session.player);
    session.player.survival.let_go();
    session.player.digging.abandon();
    if session.player.mode == GameMode::Spectator {
        return Losses::new();
    }
    experience::spill(session);
    lose_inventory(session)
}

pub(crate) async fn die(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    source: &DamageSource,
    losses: &Losses,
) -> bool {
    let entity_id = session.entity_id;
    let herd = &session.registry.creatures;
    let remains = |foe: &Foe| foe.beast.is_none_or(|id| herd.target(id).is_some());
    let epitaph = session.player.fighter.feud.epitaph(remains);
    let victim = Foe::player(session.uuid, &session.player.name);
    let weapon = weapon_of(&session.registry, epitaph.killer.as_ref());
    let message = death_message(&epitaph, &victim, weapon);
    info!(player = %session.player.name, degats = source.kind, "mort du joueur");
    let screen = player_combat_kill_payload(entity_id, &message);
    let id = packet_ids::clientbound::PLAYER_COMBAT_KILL;
    if send(stream, framing, id, &screen).await
        || tell_everyone(stream, framing, session, &message).await
    {
        return true;
    }
    if show_losses(stream, framing, losses).await {
        return true;
    }
    sync_equipment(session);
    let collapse = entity_event_payload(entity_id, ENTITY_EVENT_DEATH);
    let id = packet_ids::clientbound::ENTITY_EVENT;
    if send_and_show(stream, framing, session, id, &collapse).await {
        return true;
    }
    if let Some(duration) = session.player.fighter.feud.close()
        && survival::send_combat_end(stream, framing, duration).await
    {
        return true;
    }
    survival::publish_data(stream, framing, session).await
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

fn lose_inventory(session: &mut Session<'_>) -> Losses {
    let mut losses = Losses::new();
    if let Some(window_id) = session.player.menu.open.as_ref().map(|open| open.window_id) {
        losses.push(MenuFrame::Close { window_id }.encode());
        let closing = close_response(&mut session.player);
        throw_losses(&session.registry, &session.player, &closing.losses);
        losses.extend(closing.frames.iter().map(CloseFrame::encode));
    }
    let loot = collect_loot(&mut session.player);
    for &case in &loot.emptied {
        let state_id = session.player.next_container_state_id();
        losses.push((
            play_cb::CONTAINER_SET_SLOT,
            container_set_slot_payload(0, state_id, case, ItemStack::Empty),
        ));
    }
    if loot.cursor_emptied {
        losses.push((
            play_cb::SET_CURSOR_ITEM,
            set_cursor_item_payload(ItemStack::Empty),
        ));
    }
    spill(session, loot);
    losses
}

async fn show_losses(stream: &mut TcpStream, framing: &Framing, losses: &Losses) -> bool {
    for (id, payload) in losses {
        if send(stream, framing, *id, payload).await {
            return true;
        }
    }
    false
}

pub(crate) async fn settle_unfinished(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let player = &session.player;
    let carries = (1..=45).any(|case| player.window_slot(case) != ItemStack::Empty);
    if !player.survival.vitals.is_dead() || player.mode == GameMode::Spectator || !carries {
        return false;
    }
    dig_grave(&mut session.player);
    let losses = lose_inventory(session);
    show_losses(stream, framing, &losses).await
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
    use std::collections::HashSet;

    use super::*;
    use crate::condition::Condition;
    use crate::fall::FallPlace;
    use crate::feud::{Feud, Wound};
    use crate::player::ItemSlot;
    use crate::survival::Survival;
    use crate::{CREATIVE_DROP_THRESHOLD, PlayerView, TickThrottler, container_menu, respawn};
    use tokio::net::{TcpListener, TcpStream as Socket};
    use tokio::sync::mpsc::unbounded_channel;
    use verdigris_protocol::damage::{FALL, OUT_OF_WORLD};
    use verdigris_protocol::survival::CLIENT_COMMAND_PERFORM_RESPAWN;
    use verdigris_protocol::{Content, World, default_state_of_name, item_id_of_name};

    const TABLE: BlockPos = BlockPos { x: 3, y: -60, z: 2 };

    fn pile(name: &str, count: i32) -> ItemStack {
        ItemStack::new(
            item_id_of_name(&format!("minecraft:{name}")).unwrap(),
            count,
        )
    }

    fn belongings() -> Vec<ItemStack> {
        vec![
            pile("oak_planks", 1),
            pile("iron_helmet", 1),
            pile("dirt", 3),
            pile("stone", 5),
            pile("bread", 2),
        ]
    }

    fn equipped_session(world: &Arc<World>, grave: [f64; 3]) -> Session<'_> {
        let [x, y, z] = grave;
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        player.pos = (x, y, z);
        for (case, stack) in [1, 5, 9, 36].into_iter().zip(belongings()) {
            player.set_window_slot(case, stack);
        }
        let bread = item_id_of_name("minecraft:bread").unwrap();
        player.menu.cursor = Some(ItemSlot::new(bread, 2));
        player.survival = Survival::resume(&Condition {
            health: 3.0,
            fire: 20,
            ..Condition::default()
        });
        player.survival.vitals.finish_loading();
        let registry = Arc::new(PlayerRegistry::with_permissions("", 20, Vec::new(), 0));
        let (sender, _) = unbounded_channel();
        registry.register(1, 1, (x, y, z), "Alice".to_owned(), 0, 0, sender);
        registry.with_experience(1, |xp| xp.set_levels(4));
        Session {
            view: PlayerView::new(grave),
            world,
            player,
            uuid: 1,
            entity_id: 1,
            registry,
            next_teleport_id: 2,
            awaiting_teleport: None,
            drop_throttler: TickThrottler::with_threshold(CREATIVE_DROP_THRESHOLD),
            administration: None,
            rng: 7,
        }
    }

    async fn severed_stream() -> (TcpStream, Socket) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = Socket::connect(listener.local_addr().unwrap()).await;
        let (stream, _) = listener.accept().await.unwrap();
        let stream = stream.into_std().unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let stream = Socket::from_std(stream).unwrap();
        stream.writable().await.unwrap();
        (TcpStream::new(stream), peer.unwrap())
    }

    fn assert_estate(session: &Session<'_>, cause: &str) {
        let key = |stack: &ItemStack| format!("{stack:?}");
        let mut fallen = session.registry.items.stacks();
        let mut owned = belongings();
        fallen.sort_by_key(key);
        owned.sort_by_key(key);
        assert_eq!(fallen, owned, "{cause}");
        assert_eq!(session.registry.orbs.points(), 28, "{cause}");
        let kept: HashSet<String> = (0..46)
            .map(|case| key(&session.player.window_slot(case)))
            .collect();
        assert_eq!(kept, HashSet::from([key(&ItemStack::Empty)]), "{cause}");
        assert_eq!(session.player.cursor(), ItemStack::Empty, "{cause}");
        assert!(session.player.survival.last_death.is_some(), "{cause}");
    }

    #[tokio::test]
    async fn a_connection_cut_at_death_neither_loses_nor_doubles_anything() {
        let world = Arc::new(World::flat().unwrap());
        let table = default_state_of_name("minecraft:crafting_table").unwrap();
        world.set_state(TABLE.x, TABLE.y, TABLE.z, table as u16);
        let framing = Framing::Compressed(crate::compression::threshold());
        let kill = DamageSource::environment(GENERIC_KILL);
        for cause in ["coup", "coup devant un établi", "vide et feu"] {
            let (mut stream, _peer) = severed_stream().await;
            let depth = if cause == "vide et feu" {
                -200.0
            } else {
                -60.0
            };
            let mut session = equipped_session(&world, [1.5, depth, 2.5]);
            if cause == "vide et feu" {
                for _ in 0..2 {
                    assert!(survival::tick(&mut stream, &framing, &mut session).await);
                }
            } else {
                if cause == "coup devant un établi" {
                    let frames = container_menu::open(&mut session.player, &world, TABLE);
                    assert!(!frames.is_empty());
                }
                assert!(survival::hurt(&mut stream, &framing, &mut session, &kill, 4.0).await);
            }
            assert!(session.player.survival.vitals.is_dead(), "{cause}");
            assert_estate(&session, cause);
            let again = CLIENT_COMMAND_PERFORM_RESPAWN;
            respawn::handle_client_command(&mut stream, &framing, &mut session, again).await;
            assert!(!session.player.survival.vitals.is_dead(), "{cause}");
            assert_estate(&session, cause);
        }
    }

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

    fn told(kind: i32, fall: Option<(f64, FallPlace)>) -> Component {
        let mut feud = Feud::default();
        let foe = None;
        feud.record(Wound { kind, foe, fall });
        death_message(&feud.epitaph(|_| true), &Foe::player(7, "Alice"), None)
    }

    #[test]
    fn message_avec_le_nom_cliquable() {
        let message = told(OUT_OF_WORLD, None);
        let Content::Translatable { key, args } = message.content else {
            panic!("message traduisible attendu");
        };
        assert_eq!(key, "death.attack.outOfWorld");
        assert_eq!(args, [Arg::Comp(Box::new(player_display_name("Alice", 7)))]);
    }

    #[test]
    fn longue_chute_nomme_le_lieu() {
        let key = |kind, place: Option<FallPlace>| {
            let message = told(kind, place.map(|place| (9.0, place)));
            let Content::Translatable { key, .. } = message.content else {
                panic!("message traduisible attendu");
            };
            key
        };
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
