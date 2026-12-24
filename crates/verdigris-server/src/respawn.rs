use tracing::{debug, error, info};

use verdigris_protocol::survival::{
    CLIENT_COMMAND_PERFORM_RESPAWN, DATA_INDEX_HEALTH, RESPAWN_KEEP_NOTHING, SpawnInfo,
    change_difficulty_payload, packet_ids, respawn_payload,
};
use verdigris_protocol::{
    EntityDataValue, GAME_EVENT_WAIT_FOR_CHUNKS, GameMode, PlayError,
    container_set_content_payload, entity_event_permission_payload, game_event_payload,
    player_abilities_payload, player_position_payload, set_entity_data_payload,
};

use crate::commands::tree;
use crate::landing::{self, Home, Landing, SpawnPoint};
use crate::mining_gear::Boosts;
use crate::rules::Rule;
use crate::survival::send;
use crate::transport::ClientStream as TcpStream;
use crate::vitals::MAX_HEALTH;
use crate::{
    Framing, Session, State, death, experience, follow_player, play_cb, survival, sync_equipment,
    teleport,
};

const NO_HOME: u8 = 0;

pub(crate) async fn handle_client_command(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    action: i32,
) -> bool {
    if action != CLIENT_COMMAND_PERFORM_RESPAWN || !session.player.survival.vitals.is_dead() {
        debug!(action, "commande client ignorée");
        return false;
    }
    respawn(stream, framing, session).await
}

async fn respawn(stream: &mut TcpStream, framing: &Framing, session: &mut Session<'_>) -> bool {
    if death::withdraw(stream, framing, session).await {
        return true;
    }
    let home = session.player.home;
    let landing = landing::land(&session.registry, session.world, home).await;
    let world_spawn = landing::world_spawn(&session.registry, session.world).await;
    let spawn = landing.pos;
    let teleport_id = renew(session, &landing);
    let packets = match opening(session, &landing, &world_spawn, teleport_id) {
        Ok(packets) => packets,
        Err(err) => {
            error!(erreur = %err, "réapparition impossible");
            return true;
        }
    };
    for (id, payload) in packets {
        if send(stream, framing, id, &payload).await {
            return true;
        }
    }
    if survival::send_gauges(stream, framing, session).await {
        return true;
    }
    session.registry.reenter(session.uuid, session.player.pos);
    info!(
        player = %session.player.name,
        x = spawn[0],
        y = spawn[1],
        z = spawn[2],
        teleport_id,
        "réapparition du joueur"
    );
    follow_player(stream, framing, State::Play, session).await
}

fn renew(session: &mut Session<'_>, landing: &Landing) -> i32 {
    let spawn = landing.pos;
    let keeps = session.player.mode == GameMode::Spectator
        || session.registry.rules.allows(Rule::KeepInventory);
    session.player.survival.renew();
    session.player.fighter.renew();
    let player = &mut session.player;
    player.digging.shown_boosts = Boosts::default();
    player.pos = (spawn[0], spawn[1], spawn[2]);
    player.yaw = landing.yaw;
    player.pitch = landing.pitch;
    if landing.homeless {
        player.home = Home::World;
    }
    player.sneaking = false;
    player.flying = (player.mode.abilities_flags() & 0x02) != 0;
    if !keeps {
        death::discard_inventory(player);
        player.inventory.selected = 0;
        sync_equipment(session);
        experience::lose(session);
    }
    session.view.x = spawn[0];
    session.view.y = spawn[1];
    session.view.z = spawn[2];
    session.view.flags = 0;
    let awaited = session.awaiting_teleport.map(|(id, _)| id);
    let teleport_id = teleport::alloc(&mut session.next_teleport_id, awaited);
    session.awaiting_teleport = Some((teleport_id, session.player.pos));
    teleport_id
}

fn opening(
    session: &mut Session<'_>,
    landing: &Landing,
    world_spawn: &SpawnPoint,
    teleport_id: i32,
) -> Result<Vec<(i32, Vec<u8>)>, PlayError> {
    use packet_ids::clientbound as ids;

    let entity_id = session.entity_id;
    let permission = session.player.permission_level;
    let mut info = SpawnInfo::overworld(session.player.mode.game_type())?;
    info.last_death = session.player.survival.last_death.clone();
    let difficulty = session.registry.difficulty();
    let content_state = session.player.next_container_state_id();
    let contents = session.player.window_contents();
    let cursor = session.player.cursor();

    let mut packets = vec![(
        play_cb::PLAYER_ABILITIES,
        player_abilities_payload(session.player.mode.abilities_flags()),
    )];
    if landing.homeless {
        packets.push((play_cb::GAME_EVENT, game_event_payload(NO_HOME, 0.0)));
    }
    packets.extend([
        (ids::RESPAWN, respawn_payload(&info, RESPAWN_KEEP_NOTHING)),
        (
            play_cb::PLAYER_POSITION,
            player_position_payload(
                teleport_id,
                landing.pos,
                [0.0; 3],
                landing.yaw,
                landing.pitch,
                0,
            ),
        ),
        (ids::SET_DEFAULT_SPAWN_POSITION, world_spawn.payload()),
        (
            ids::CHANGE_DIFFICULTY,
            change_difficulty_payload(difficulty.value.id(), difficulty.locked),
        ),
        (ids::SET_EXPERIENCE, experience::bar_payload(session)),
        (play_cb::SET_TIME, session.registry.clocks_payload()),
    ]);
    for (event, param) in session.registry.weather().greeting() {
        packets.push((play_cb::GAME_EVENT, game_event_payload(event, param)));
    }
    packets.extend([
        (
            play_cb::GAME_EVENT,
            game_event_payload(GAME_EVENT_WAIT_FOR_CHUNKS, 0.0),
        ),
        (
            play_cb::ENTITY_EVENT,
            entity_event_permission_payload(entity_id, permission),
        ),
        (play_cb::COMMANDS, tree().payload(permission)),
        (
            play_cb::CONTAINER_SET_CONTENT,
            container_set_content_payload(0, content_state, &contents, cursor),
        ),
        (
            play_cb::SET_ENTITY_DATA,
            set_entity_data_payload(
                entity_id,
                &[(DATA_INDEX_HEALTH, EntityDataValue::Float(MAX_HEALTH))],
            ),
        ),
    ]);
    Ok(packets)
}
