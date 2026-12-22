use std::net::SocketAddr;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Duration, sleep, timeout};

use verdigris_protocol::{
    BlockPos, GameMode, ItemStack, MAX_STRING_LEN, MAX_USERNAME_LEN, WORLD_MIN_Y,
    block_item_of_state, decode_compressed_frame, decode_frame, default_state_of_name,
    encode_compressed_frame, encode_frame, item_id_of_name, offline_uuid, property_of, read_f64,
    read_i64, read_string, read_var_int, read_var_long, system_chat_payload, write_f32, write_f64,
    write_i64, write_string, write_u16, write_var_int,
};
use verdigris_server::{
    ChunkStore, KeepAliveConfig, LoadOutcome, PlayerRegistry, REASON_CONFIG_NOT_VANILLA,
    REASON_KEEP_ALIVE_TIMEOUT, REASON_LOGIN_INVALID_NAME, apply_gamemode_change,
    broadcast_permission_change, player_joined_message, player_left_message, run_with_registry,
};

fn creative_registry(level: u8) -> Arc<PlayerRegistry> {
    Arc::new(
        PlayerRegistry::with_permissions("Verdigris", 20, Vec::new(), level)
            .with_gamemode(GameMode::Creative),
    )
}

async fn spawn_server() -> SocketAddr {
    spawn_server_with_registry(creative_registry(4)).await
}

async fn spawn_server_with_keep_alive(config: KeepAliveConfig) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = run_with_registry(
            listener,
            config,
            fresh_store(),
            creative_registry(4),
            std::future::pending::<()>(),
        )
        .await;
    });
    addr
}

async fn spawn_server_with_registry(registry: Arc<PlayerRegistry>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = run_with_registry(
            listener,
            KeepAliveConfig::default(),
            fresh_store(),
            registry,
            std::future::pending::<()>(),
        )
        .await;
    });
    addr
}

fn handshake_frame(intent: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    write_var_int(777, &mut body);
    write_string("127.0.0.1", &mut body);
    write_u16(25565, &mut body);
    write_var_int(intent, &mut body);
    encode_frame(&body)
}

fn status_request_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    encode_frame(&body)
}

fn ping_frame(payload: i64) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x01, &mut body);
    write_i64(payload, &mut body);
    encode_frame(&body)
}

fn login_start_frame(name: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    write_string(name, &mut body);
    body.extend_from_slice(&[0u8; 16]);
    encode_frame(&body)
}

const FRAME_PATIENCE: Duration = Duration::from_secs(30);
const UPDATE_ATTRIBUTES: i32 = 0x86;
const SOUND: i32 = 0x77;
const CLIENT_THRESHOLD: usize = 256;

fn compressed_login_acknowledged_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x03, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_login_start_frame(name: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    write_string(name, &mut body);
    body.extend_from_slice(&[0u8; 16]);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_known_packs_frame(packs: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_var_int(packs.len() as i32, &mut body);
    for (namespace, id, version) in packs {
        write_string(namespace, &mut body);
        write_string(id, &mut body);
        write_string(version, &mut body);
    }
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_finish_configuration_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x03, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_accept_teleportation_frame(
    teleport_id: i32,
    x: f64,
    y: f64,
    z: f64,
    yaw: f32,
    pitch: f32,
) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    write_var_int(teleport_id, &mut body);
    write_f64(x, &mut body);
    write_f64(y, &mut body);
    write_f64(z, &mut body);
    write_f32(yaw, &mut body);
    write_f32(pitch, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_player_loaded_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x2C, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_unknown_play_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x7F, &mut body);
    body.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

async fn drive_to_play(client: &mut TcpStream, buf: &mut Vec<u8>) {
    drive_to_play_named(client, buf, "Verdi").await;
}

async fn drive_to_play_named(client: &mut TcpStream, buf: &mut Vec<u8>, name: &str) {
    drive_to_login_acknowledged(client, buf, name).await;

    let (known_packs_id, known_packs_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(known_packs_id, 0x0F);
    assert_core_known_packs(&known_packs_body);

    client
        .write_all(&compressed_known_packs_frame(&[(
            "minecraft",
            "core",
            "26.3",
        )]))
        .await
        .unwrap();

    for _ in 0..verdigris_protocol::network::network_data().registries.len() {
        let (registry_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(registry_id, 0x07);
    }

    let (tags_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(tags_id, 0x0E);

    let (finish_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(finish_id, 0x03);

    client
        .write_all(&compressed_finish_configuration_frame())
        .await
        .unwrap();
}

async fn drive_to_login_acknowledged(client: &mut TcpStream, buf: &mut Vec<u8>, name: &str) {
    client.write_all(&handshake_frame(2)).await.unwrap();
    client.write_all(&login_start_frame(name)).await.unwrap();

    let (set_compression_id, set_compression_body) = read_one_frame(client, buf).await;
    assert_eq!(set_compression_id, 0x03);
    let (threshold, _) = read_var_int(&set_compression_body).unwrap().unwrap();
    assert_eq!(threshold, 256);

    let (success_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(success_id, 0x02);

    client
        .write_all(&compressed_login_acknowledged_frame())
        .await
        .unwrap();
}

fn assert_core_known_packs(payload: &[u8]) {
    let (count, header) = read_var_int(payload).unwrap().unwrap();
    assert_eq!(count, 1, "server advertises exactly one known pack");
    let mut cursor = &payload[header..];
    let (namespace, used) = read_string(cursor, MAX_STRING_LEN).unwrap().unwrap();
    cursor = &cursor[used..];
    let (id, used) = read_string(cursor, MAX_STRING_LEN).unwrap().unwrap();
    cursor = &cursor[used..];
    let (version, _used) = read_string(cursor, MAX_STRING_LEN).unwrap().unwrap();
    assert_eq!(namespace, "minecraft");
    assert_eq!(id, "core");
    assert_eq!(version, "26.3");
}

async fn expect_clean_eof(client: &mut TcpStream) {
    let mut scratch = [0u8; 64];
    loop {
        match client.read(&mut scratch).await {
            Ok(0) => break,
            Ok(_) => continue,
            Err(err) => panic!("expected clean EOF, got {err}"),
        }
    }
}

fn is_periodic_set_time(id: i32, payload: &[u8]) -> bool {
    id == 0x73 && payload.len() >= 9 && matches!(read_var_int(&payload[8..]), Ok(Some((0, _))))
}

fn is_survival_gauge(id: i32, payload: &[u8]) -> bool {
    let only_health = || {
        let (_, used) = read_var_int(payload).unwrap().unwrap();
        matches!(payload[used..], [9, 3, _, _, _, _, 0xFF])
    };
    matches!(id, 0x0A | 0x69 | 0x6A) || (id == 0x65 && only_health())
}

fn is_recipe_unlock(id: i32, payload: &[u8]) -> bool {
    id == 0x4B && payload.last() == Some(&0)
}

fn is_background(id: i32, payload: &[u8]) -> bool {
    id == UPDATE_ATTRIBUTES
        || is_periodic_set_time(id, payload)
        || is_survival_gauge(id, payload)
        || is_recipe_unlock(id, payload)
}

async fn read_one_compressed_frame(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (i32, Vec<u8>) {
    timeout(FRAME_PATIENCE, next_useful_frame(stream, buf))
        .await
        .expect("a frame other than the periodic ones")
}

async fn next_useful_frame(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (i32, Vec<u8>) {
    let mut chunk = [0u8; 1024];
    loop {
        if let Some((body, consumed)) = decode_compressed_frame(buf, CLIENT_THRESHOLD).unwrap() {
            let (id, header) = read_var_int(&body).unwrap().unwrap();
            let payload = body[header..].to_vec();
            buf.drain(..consumed);
            if is_background(id, &payload) {
                continue;
            }
            return (id, payload);
        }
        let n = timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .expect("read did not time out")
            .expect("read ok");
        assert!(n > 0, "server closed before sending a full frame");
        buf.extend_from_slice(&chunk[..n]);
    }
}

async fn read_one_frame(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (i32, Vec<u8>) {
    let mut chunk = [0u8; 1024];
    loop {
        let decoded = decode_frame(buf).unwrap().map(|(body, consumed)| {
            let (id, header) = read_var_int(body).unwrap().unwrap();
            (id, body[header..].to_vec(), consumed)
        });
        if let Some((id, payload, consumed)) = decoded {
            buf.drain(..consumed);
            return (id, payload);
        }
        let n = timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .expect("read did not time out")
            .expect("read ok");
        assert!(n > 0, "server closed before sending a full frame");
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[tokio::test]
async fn status_and_ping_round_trip() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    client.write_all(&handshake_frame(1)).await.unwrap();
    client.write_all(&status_request_frame()).await.unwrap();

    let (status_id, status_body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(status_id, 0x00);
    let (json, _) = read_string(&status_body, MAX_STRING_LEN).unwrap().unwrap();
    assert!(json.contains("\"name\":\"26.3\""));
    assert!(json.contains("\"protocol\":777"));
    assert!(json.contains("\"players\""));
    assert!(json.contains("\"description\""));

    let payload: i64 = 0x0123456789ABCDEF;
    client.write_all(&ping_frame(payload)).await.unwrap();
    let (pong_id, pong_body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(pong_id, 0x01);
    let (echoed, _) = read_i64(&pong_body).unwrap().unwrap();
    assert_eq!(echoed, payload);
}

#[tokio::test]
async fn partial_handshake_is_buffered() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let frame = handshake_frame(1);
    let (first, second) = frame.split_at(3);
    client.write_all(first).await.unwrap();
    client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    client.write_all(second).await.unwrap();
    client.write_all(&status_request_frame()).await.unwrap();

    let mut buf = Vec::new();
    let (status_id, status_body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(status_id, 0x00);
    let (json, _) = read_string(&status_body, MAX_STRING_LEN).unwrap().unwrap();
    assert!(json.contains("\"protocol\":777"));
}

#[tokio::test]
async fn offline_login_success_carries_offline_identity() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    client.write_all(&handshake_frame(2)).await.unwrap();
    client.write_all(&login_start_frame("Verdi")).await.unwrap();

    let (set_compression_id, set_compression_body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(
        set_compression_id, 0x03,
        "login start must first yield Set Compression 0x03 uncompressed"
    );
    let (threshold, _) = read_var_int(&set_compression_body).unwrap().unwrap();
    assert_eq!(threshold, 256, "compression threshold must be 256");

    let (success_id, success_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        success_id, 0x02,
        "login start must yield Login Success 0x02"
    );

    let mut uuid_bytes = [0u8; 16];
    uuid_bytes.copy_from_slice(&success_body[..16]);
    assert_eq!(u128::from_be_bytes(uuid_bytes), offline_uuid("Verdi"));

    let mut cursor = &success_body[16..];
    let (name, consumed) = read_string(cursor, MAX_USERNAME_LEN).unwrap().unwrap();
    assert_eq!(name, "Verdi");
    cursor = &cursor[consumed..];

    let (properties, consumed) = read_var_int(cursor).unwrap().unwrap();
    assert_eq!(properties, 0, "offline login carries zero properties");
    cursor = &cursor[consumed..];

    assert_eq!(cursor.len(), 16, "session id is a 16-byte uuid");
    assert_eq!(cursor[6] & 0xF0, 0x40, "session id must be uuid v4");
    assert_eq!(
        cursor[8] & 0xC0,
        0x80,
        "session id must use the ietf variant"
    );
}

#[tokio::test]
async fn play_sequence_sends_empty_world_and_stays_open() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;

    let (login_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        login_id, 0x32,
        "entrée en play commence par Login play 0x32"
    );

    let (abilities_id, abilities_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        abilities_id, 0x41,
        "Login play is immediately followed by Player Abilities"
    );
    assert_eq!(
        abilities_body,
        vec![0x0D, 0x3D, 0x4C, 0xCC, 0xCD, 0x3D, 0xCC, 0xCC, 0xCD],
        "creative demandé: flags 0x0D, flying_speed 0.05, walking_speed 0.1"
    );

    consume_update_recipes(&mut client, &mut buf).await;
    let (commands_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        commands_id, 0x10,
        "Player Abilities is followed by Commands"
    );
    let (entity_event_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        entity_event_id, 0x22,
        "Commands is followed by Entity Event (permission level)"
    );
    consume_recipe_book(&mut client, &mut buf).await;

    let (position_id, position_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        position_id, 0x49,
        "Login play is followed by Player Position"
    );
    let mut cursor = &position_body[..];
    let (teleport_id, consumed) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (x, consumed) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (y, consumed) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (z, _) = read_f64(cursor).unwrap().unwrap();
    assert_eq!(
        (x, y, z),
        (0.5, -60.0, 0.5),
        "spawn position is (0.5,-60,0.5)"
    );

    let (game_event_id, game_event_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(game_event_id, 0x27, "position is followed by Game Event");
    assert_eq!(
        game_event_body[0], 13,
        "game event type is 13 (wait for chunks)"
    );

    let (set_time_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        set_time_id, 0x73,
        "Game Event is followed by Set Time before chunks"
    );

    let (content_id, content_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        content_id, 0x12,
        "Set Time is followed by the empty inventory Set Content"
    );
    let mut expected_content = vec![0x00, 0x01, 0x2e];
    expected_content.extend_from_slice(&[0u8; 47]);
    assert_eq!(
        content_body, expected_content,
        "Set Content: fenêtre 0, state 1, 46 cases vides et curseur vide"
    );

    let (center_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        center_id, 0x60,
        "Set Time is followed by Set Chunk Cache Center"
    );

    let (batch_start_id, batch_start_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        batch_start_id, 0x0C,
        "cache center is followed by Chunk Batch Start"
    );
    assert!(
        batch_start_body.is_empty(),
        "Chunk Batch Start has no payload"
    );

    let mut first_chunk = None;
    for index in 0..289 {
        let (chunk_id, chunk_body) = read_one_compressed_frame(&mut client, &mut buf).await;
        assert_eq!(
            chunk_id, 0x2E,
            "chunk #{index} must be Level Chunk With Light 0x2E"
        );
        if index == 0 {
            first_chunk = Some(chunk_coords(&chunk_body));
        }
    }
    assert_eq!(
        first_chunk,
        Some((0, 0)),
        "the nearest chunk to the spawn is sent first"
    );

    let (batch_finished_id, batch_finished_body) =
        read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        batch_finished_id, 0x0B,
        "chunks are followed by Chunk Batch Finished"
    );
    let (count, _) = read_var_int(&batch_finished_body).unwrap().unwrap();
    assert_eq!(
        count, 289,
        "Chunk Batch Finished reports the 289 chunks of the radius-8 square"
    );

    let (player_info_id, player_info_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        player_info_id, 0x47,
        "le joueur reçoit sa propre entrée de liste (Player Info Update 0x47)"
    );
    let entries = parse_player_info_update(&player_info_body);
    assert_eq!(
        entries,
        vec![offline_uuid("Verdi")],
        "la liste initiale ne contient que le joueur lui-même"
    );

    let (tab_list_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(tab_list_id, 0x7D, "puis l'en-tete/pied de liste");

    client
        .write_all(&compressed_accept_teleportation_frame(
            teleport_id,
            0.5,
            -60.0,
            0.5,
            0.0,
            0.0,
        ))
        .await
        .unwrap();
    client
        .write_all(&compressed_player_loaded_frame())
        .await
        .unwrap();
    client
        .write_all(&compressed_unknown_play_frame())
        .await
        .unwrap();

    let mut scratch = [0u8; 64];
    let outcome = timeout(Duration::from_millis(1000), client.read(&mut scratch)).await;
    match outcome {
        Err(_) => {}
        Ok(Ok(0)) => panic!("connection closed (FIN) in play"),
        Ok(Ok(_)) => {}
        Ok(Err(err)) => panic!("connection error in play: {err}"),
    }
}

#[tokio::test]
async fn moving_three_chunks_loads_and_forgets() {
    use std::collections::HashSet;

    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_move_player_pos_frame(48.5, -60.0, 0.5, 0x01))
        .await
        .unwrap();

    let (center_id, center_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(center_id, 0x60, "a chunk change re-sends the cache center");
    let (cx, consumed) = read_var_int(&center_body).unwrap().unwrap();
    let (cz, _) = read_var_int(&center_body[consumed..]).unwrap().unwrap();
    assert_eq!((cx, cz), (3, 0), "the new center is the player's chunk");

    let mut forgotten = HashSet::new();
    for _ in 0..34 {
        let (forget_id, forget_body) = read_one_compressed_frame(&mut client, &mut buf).await;
        assert_eq!(
            forget_id, 0x26,
            "chunks leaving the radius-9 square use Forget Level Chunk 0x26"
        );
        forgotten.insert(forget_coords(&forget_body));
    }
    let mut expected_forget = HashSet::new();
    for x in -8..=-7 {
        for z in -8..=8 {
            expected_forget.insert((x, z));
        }
    }
    assert_eq!(
        forgotten, expected_forget,
        "only the two far columns are forgotten"
    );

    let (batch_start_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(batch_start_id, 0x0C, "the new chunks arrive in a batch");

    let mut loaded = Vec::new();
    for _ in 0..51 {
        let (chunk_id, chunk_body) = read_one_compressed_frame(&mut client, &mut buf).await;
        assert_eq!(chunk_id, 0x2E);
        loaded.push(chunk_coords(&chunk_body));
    }

    let (batch_finished_id, batch_finished_body) =
        read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(batch_finished_id, 0x0B);
    let (count, _) = read_var_int(&batch_finished_body).unwrap().unwrap();
    assert_eq!(count, 51, "exactly the 51 missing chunks are announced");

    let loaded_set: HashSet<(i32, i32)> = loaded.iter().copied().collect();
    let mut expected_load = HashSet::new();
    for x in 9..=11 {
        for z in -8..=8 {
            expected_load.insert((x, z));
        }
    }
    assert_eq!(
        loaded_set, expected_load,
        "only the three new columns are loaded"
    );

    assert_eq!(loaded[0], (9, 0), "the nearest new chunk is sent first");
    let mut previous = -1i64;
    for &(x, z) in &loaded {
        let dx = (x - 3) as i64;
        let dz = z as i64;
        let d2 = dx * dx + dz * dz;
        assert!(
            d2 >= previous,
            "chunks are sent in order of growing distance"
        );
        previous = d2;
    }
}

#[tokio::test]
async fn configuration_rejects_empty_known_packs() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_login_acknowledged(&mut client, &mut buf, "Verdi").await;

    let (known_packs_id, known_packs_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(known_packs_id, 0x0F);
    assert_core_known_packs(&known_packs_body);

    client
        .write_all(&compressed_known_packs_frame(&[]))
        .await
        .unwrap();

    let (disconnect_id, disconnect_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(disconnect_id, 0x02, "configuration disconnect is id 0x02");
    assert_eq!(
        disconnect_body[0], 0x08,
        "config disconnect is an nbt string"
    );
    assert!(
        contains_subslice(&disconnect_body, REASON_CONFIG_NOT_VANILLA.as_bytes()),
        "empty known packs must be refused as non-vanilla"
    );

    expect_clean_eof(&mut client).await;
}

#[tokio::test]
async fn offline_login_rejects_invalid_name() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    client.write_all(&handshake_frame(2)).await.unwrap();
    client
        .write_all(&login_start_frame("Bad Name"))
        .await
        .unwrap();

    let mut buf = Vec::new();
    let (id, body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(id, 0x00, "invalid name refusal is a login Disconnect 0x00");
    let (json, _) = read_string(&body, MAX_STRING_LEN).unwrap().unwrap();
    assert!(json.starts_with("{\"text\":\""));
    assert!(json.contains(REASON_LOGIN_INVALID_NAME));
}

#[tokio::test]
async fn offline_login_rejects_name_over_sixteen() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    client.write_all(&handshake_frame(2)).await.unwrap();
    client
        .write_all(&login_start_frame(&"a".repeat(17)))
        .await
        .unwrap();

    let mut buf = Vec::new();
    let (id, body) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(
        id, 0x00,
        "oversized name refusal is a login Disconnect 0x00"
    );
    let (json, _) = read_string(&body, MAX_STRING_LEN).unwrap().unwrap();
    assert!(json.starts_with("{\"text\":\""));
    assert!(json.contains(REASON_LOGIN_INVALID_NAME));
}

#[tokio::test]
async fn offline_login_rejects_unexpected_packet_after_success() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    client.write_all(&handshake_frame(2)).await.unwrap();
    client.write_all(&login_start_frame("Verdi")).await.unwrap();

    let (set_compression_id, _) = read_one_frame(&mut client, &mut buf).await;
    assert_eq!(set_compression_id, 0x03);

    let (success_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(success_id, 0x02);

    client
        .write_all(&compressed_login_start_frame("Verdi"))
        .await
        .unwrap();

    let (id, body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(id, 0x00, "unexpected packet refusal stays in login state");
    let (json, _) = read_string(&body, MAX_STRING_LEN).unwrap().unwrap();
    assert!(json.contains("login paquet inattendu"));
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn compressed_keep_alive_frame(id: i64) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x1C, &mut body);
    write_i64(id, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

async fn consume_update_recipes(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(id, 0x88, "Update Recipes 0x88");
}

async fn consume_recipe_book(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let settings = read_one_compressed_frame(client, buf).await;
    assert_eq!(settings, (0x4D, vec![0; 8]), "Recipe Book Settings 0x4D");
    let book = read_one_compressed_frame(client, buf).await;
    assert_eq!(book, (0x4B, vec![0, 1]), "Recipe Book Add 0x4B");
}

async fn consume_empty_world(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (login_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10, "Commands 0x10");
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22, "Entity Event 0x22");
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    let (set_time_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73, "set_time précède le centre de cache");
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        content_id, 0x12,
        "set_content d'inventaire avant le centre de cache"
    );
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(center_id, 0x60);
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    for _ in 0..289 {
        let (chunk_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(chunk_id, 0x2E);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
    let (player_info_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(player_info_id, 0x47, "Player Info Update 0x47");
    let (tab_list_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(tab_list_id, 0x7D, "Tab List 0x7D");
}

fn chunk_coords(chunk_body: &[u8]) -> (i32, i32) {
    let mut x = [0u8; 4];
    x.copy_from_slice(&chunk_body[..4]);
    let mut z = [0u8; 4];
    z.copy_from_slice(&chunk_body[4..8]);
    (i32::from_be_bytes(x), i32::from_be_bytes(z))
}

fn forget_coords(forget_body: &[u8]) -> (i32, i32) {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&forget_body[..8]);
    let value = i64::from_be_bytes(bytes);
    ((value & 0xFFFF_FFFF) as i32, (value >> 32) as i32)
}

fn compressed_move_player_pos_frame(x: f64, y: f64, z: f64, flags: u8) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x1E, &mut body);
    write_f64(x, &mut body);
    write_f64(y, &mut body);
    write_f64(z, &mut body);
    body.push(flags);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_set_creative_mode_slot_frame(slot: i16, item: i32, count: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x39, &mut body);
    write_u16(slot as u16, &mut body);
    write_var_int(count, &mut body);
    write_var_int(item, &mut body);
    write_var_int(0, &mut body);
    write_var_int(0, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_set_carried_item_frame(slot: i16) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x36, &mut body);
    write_u16(slot as u16, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_pick_item_from_block_frame(pos: BlockPos, include_data: bool) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x24, &mut body);
    write_i64(pos.to_long(), &mut body);
    body.push(u8::from(include_data));
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn read_container_set_slot(body: &[u8]) -> (i32, i16, Option<(i32, i32)>) {
    let (window, c) = read_var_int(body).unwrap().unwrap();
    assert_eq!(window, 0, "fenêtre 0 (inventaire du joueur)");
    let mut cursor = &body[c..];
    let (state_id, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let slot = i16::from_be_bytes([cursor[0], cursor[1]]);
    cursor = &cursor[2..];
    let (count, c) = read_var_int(cursor).unwrap().unwrap();
    if count > 0 {
        cursor = &cursor[c..];
        let (item, _) = read_var_int(cursor).unwrap().unwrap();
        (state_id, slot, Some((item, count)))
    } else {
        (state_id, slot, None)
    }
}

fn compressed_use_item_on_frame(pos: BlockPos, face: i32, sequence: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x42, &mut body);
    write_var_int(0, &mut body);
    write_i64(pos.to_long(), &mut body);
    write_var_int(face, &mut body);
    write_f32(0.5, &mut body);
    write_f32(1.0, &mut body);
    write_f32(0.5, &mut body);
    body.push(0);
    body.push(0);
    write_var_int(sequence, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_use_item_frame(hand: i32, sequence: i32, yaw: f32, pitch: f32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x43, &mut body);
    write_var_int(hand, &mut body);
    write_var_int(sequence, &mut body);
    write_f32(yaw, &mut body);
    write_f32(pitch, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_player_action_frame(action: i32, pos: BlockPos, face: u8, sequence: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x29, &mut body);
    write_var_int(action, &mut body);
    write_i64(pos.to_long(), &mut body);
    body.push(face);
    write_var_int(sequence, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn read_block_update(client_body: &[u8]) -> (BlockPos, i32) {
    let (packed, _) = read_i64(client_body).unwrap().unwrap();
    let (state, _) = read_var_int(&client_body[8..]).unwrap().unwrap();
    (BlockPos::from_long(packed), state)
}

#[tokio::test]
async fn place_then_break_dirt_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, 55, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let placed = BlockPos { x: 0, y: -60, z: 0 };

    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose: Block Update de la position cliquée");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, ground);
    assert_eq!(state, 9, "la position cliquée reste de l'herbe");

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose: Block Update de la face");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(state, 10, "le dirt (état 10) est posé sur la face");

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "pose: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 1);

    client
        .write_all(&compressed_player_action_frame(0, placed, 1, 2))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "casse: Block Update de la position");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(state, 0, "le bloc posé est cassé (air)");

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "casse: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 2);
}

#[tokio::test]
async fn bucket_place_and_pick_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let water_bucket = item_id_of_name("minecraft:water_bucket").unwrap();
    let empty_bucket = item_id_of_name("minecraft:bucket").unwrap();
    let water = default_state_of_name("minecraft:water").unwrap();

    client
        .write_all(&compressed_set_creative_mode_slot_frame(
            36,
            water_bucket,
            1,
        ))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let placed = BlockPos { x: 0, y: -60, z: 0 };
    client
        .write_all(&compressed_use_item_frame(0, 1, 0.0, 90.0))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose d'eau: Block Update de la face visée");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(state, water, "une source d'eau est posée");

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "pose: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 1);

    client
        .write_all(&compressed_set_creative_mode_slot_frame(
            36,
            empty_bucket,
            1,
        ))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    client
        .write_all(&compressed_use_item_frame(0, 2, 0.0, 90.0))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "prise d'eau: Block Update en air");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(state, 0, "la source est retirée");

    let (slot_id, slot_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(slot_id, 0x14, "prise créative: Container Set Slot");
    let (_state_id, slot, stack) = read_container_set_slot(&slot_body);
    assert_eq!(
        slot, 37,
        "le seau plein rejoint la première case vide (menu 37)"
    );
    assert_eq!(stack, Some((water_bucket, 1)));

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "prise: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 2);

    client
        .write_all(&compressed_use_item_frame(0, 3, 0.0, -90.0))
        .await
        .unwrap();

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "usage vers le ciel: uniquement l'accusé");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 3);
}

#[tokio::test]
async fn place_then_break_door_by_top_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let door_item =
        block_item_of_state(default_state_of_name("minecraft:oak_door").unwrap()).unwrap();
    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, door_item, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let lower = BlockPos { x: 0, y: -60, z: 0 };
    let upper = BlockPos { x: 0, y: -59, z: 0 };

    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose porte: moitie basse");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, lower);
    assert_eq!(property_of(state, "half"), Some("lower"));
    assert_eq!(property_of(state, "facing"), Some("south"));
    assert_eq!(property_of(state, "open"), Some("false"));
    assert_eq!(property_of(state, "powered"), Some("false"));

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose porte: moitie haute");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, upper);
    assert_eq!(property_of(state, "half"), Some("upper"));
    assert_eq!(property_of(state, "facing"), Some("south"));

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "pose porte: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 1);

    client
        .write_all(&compressed_player_action_frame(0, upper, 1, 2))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "casse par le haut: moitie haute en air");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, upper);
    assert_eq!(state, 0);

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "casse par le haut: moitie basse en air");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, lower);
    assert_eq!(state, 0);

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "casse porte: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 2);
}

#[tokio::test]
async fn open_then_close_wooden_door_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let door_item =
        block_item_of_state(default_state_of_name("minecraft:oak_door").unwrap()).unwrap();
    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, door_item, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let lower = BlockPos { x: 0, y: -60, z: 0 };
    let upper = BlockPos { x: 0, y: -59, z: 0 };

    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();
    for _ in 0..2 {
        let (id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
        assert_eq!(id, 0x08, "pose porte: deux block_update");
    }
    let (ack_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "pose porte: ack");

    client
        .write_all(&compressed_use_item_on_frame(lower, 1, 2))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        update_id, 0x08,
        "ouverture: block_update de la moitie basse"
    );
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, lower);
    assert_eq!(property_of(state, "open"), Some("true"));
    assert_eq!(property_of(state, "half"), Some("lower"));

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        update_id, 0x08,
        "ouverture: block_update de la moitie haute"
    );
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, upper);
    assert_eq!(property_of(state, "open"), Some("true"));
    assert_eq!(property_of(state, "half"), Some("upper"));

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "ouverture: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 2);

    client
        .write_all(&compressed_use_item_on_frame(lower, 1, 3))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "fermeture: moitie basse");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, lower);
    assert_eq!(property_of(state, "open"), Some("false"));

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "fermeture: moitie haute");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, upper);
    assert_eq!(property_of(state, "open"), Some("false"));

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "fermeture: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 3);
}

#[tokio::test]
async fn place_oriented_stairs_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let stairs_item =
        block_item_of_state(default_state_of_name("minecraft:oak_stairs").unwrap()).unwrap();
    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, stairs_item, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();
    client
        .write_all(&compressed_move_player_rot_frame(-90.0, 0.0, 0x01))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let placed = BlockPos { x: 0, y: -60, z: 0 };
    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "resync de la position cliquée");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, ground);
    assert_eq!(state, 9, "la position cliquée reste de l'herbe");

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "pose: Block Update de la face");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(
        property_of(state, "facing"),
        Some("east"),
        "orienté vers l'est"
    );
    assert_eq!(property_of(state, "half"), Some("bottom"));
    assert_eq!(property_of(state, "shape"), Some("straight"));

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "pose: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 1);
}

#[tokio::test]
async fn slab_fuses_to_double_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let slab_item =
        block_item_of_state(default_state_of_name("minecraft:oak_slab").unwrap()).unwrap();
    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, slab_item, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let slab_pos = BlockPos { x: 0, y: -60, z: 0 };

    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08);
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, ground);
    assert_eq!(state, 9);

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08);
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, slab_pos);
    assert_eq!(
        property_of(state, "type"),
        Some("bottom"),
        "dalle basse posée"
    );

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04);
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 1);

    client
        .write_all(&compressed_use_item_on_frame(slab_pos, 1, 2))
        .await
        .unwrap();

    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08, "fusion: un seul block_update pour P");
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, slab_pos, "P figure dans le resync");
    assert_eq!(
        property_of(state, "type"),
        Some("double"),
        "la case P devient double"
    );

    let (ack_id, ack_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04, "fusion: Block Changed Ack");
    let (sequence, _) = read_var_int(&ack_body).unwrap().unwrap();
    assert_eq!(sequence, 2);
}

#[tokio::test]
async fn creative_pick_block_displaces_and_selects_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    for i in 0..9i16 {
        client
            .write_all(&compressed_set_creative_mode_slot_frame(36 + i, 55, 1))
            .await
            .unwrap();
    }

    let grass = BlockPos { x: 0, y: -61, z: 0 };
    client
        .write_all(&compressed_pick_item_from_block_frame(grass, false))
        .await
        .unwrap();

    let (first_id, first_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(first_id, 0x14, "pick: Container Set Slot");
    let (state1, slot1, stack1) = read_container_set_slot(&first_body);
    assert_eq!(
        slot1, 36,
        "première case modifiée: la case choisie (menu 36)"
    );
    assert_eq!(stack1, Some((54, 1)), "l'herbe (objet 54) est placée");

    let (second_id, second_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(second_id, 0x14, "pick: second Container Set Slot");
    let (state2, slot2, stack2) = read_container_set_slot(&second_body);
    assert_eq!(
        slot2, 9,
        "seconde case modifiée: la terre déplacée (menu 9)"
    );
    assert_eq!(stack2, Some((55, 1)), "la terre déplacée (objet 55)");

    assert!(
        state2 > state1,
        "les identifiants d'état sont strictement croissants"
    );

    let (held_id, held_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(held_id, 0x6B, "pick: Set Held Slot après les cases");
    let (selected, _) = read_var_int(&held_body).unwrap().unwrap();
    assert_eq!(selected, 0, "la case choisie courante est la barre 0");
}

async fn read_keep_alive_id(client: &mut TcpStream, buf: &mut Vec<u8>) -> i64 {
    let (id, body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        id, 0x2D,
        "serveur doit envoyer un Keep Alive clientbound 0x2D"
    );
    let (value, _) = read_i64(&body).unwrap().unwrap();
    value
}

async fn try_read_compressed_frame(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    budget: Duration,
) -> Option<(i32, Vec<u8>)> {
    let mut chunk = [0u8; 1024];
    loop {
        if let Some((body, consumed)) = decode_compressed_frame(buf, CLIENT_THRESHOLD).unwrap() {
            let (id, header) = read_var_int(&body).unwrap().unwrap();
            let payload = body[header..].to_vec();
            buf.drain(..consumed);
            if is_background(id, &payload) {
                continue;
            }
            return Some((id, payload));
        }
        let n = match timeout(budget, stream.read(&mut chunk)).await {
            Ok(Ok(n)) => n,
            Ok(Err(err)) => panic!("read error: {err}"),
            Err(_) => return None,
        };
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[tokio::test]
async fn keep_alive_responder_stays_connected_across_intervals() {
    let addr = spawn_server_with_keep_alive(KeepAliveConfig {
        interval: Duration::from_millis(120),
        timeout: Duration::from_millis(600),
        check_period: Duration::from_millis(20),
    })
    .await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let id1 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(id1, 1, "le premier identifiant Keep Alive vaut 1");

    let gap = Duration::from_millis(250);
    let second = try_read_compressed_frame(&mut client, &mut buf, gap).await;
    assert!(second.is_none(), "pas de second Keep Alive avant réponse");

    client
        .write_all(&compressed_keep_alive_frame(id1))
        .await
        .unwrap();

    let id2 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(
        id2,
        id1 + 1,
        "identifiants Keep Alive strictement croissants"
    );
    client
        .write_all(&compressed_keep_alive_frame(id2))
        .await
        .unwrap();

    let id3 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(id3, id2 + 1);
    client
        .write_all(&compressed_keep_alive_frame(id3))
        .await
        .unwrap();

    let id4 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(
        id4,
        id3 + 1,
        "connexion maintenue sur plusieurs intervalles"
    );
}

#[tokio::test]
async fn silent_client_is_disconnected_after_timeout() {
    let addr = spawn_server_with_keep_alive(KeepAliveConfig {
        interval: Duration::from_millis(120),
        timeout: Duration::from_millis(300),
        check_period: Duration::from_millis(20),
    })
    .await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let id1 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(id1, 1);

    let gap = Duration::from_secs(2);
    let frame = try_read_compressed_frame(&mut client, &mut buf, gap).await;
    let (disconnect_id, disconnect_body) = frame.expect("Disconnect play attendu");
    assert_eq!(
        disconnect_id, 0x20,
        "le Disconnect play a l'identifiant 0x20"
    );
    assert_eq!(
        disconnect_body[0], 0x08,
        "le Disconnect play est une chaîne NBT"
    );
    assert!(
        contains_subslice(&disconnect_body, REASON_KEEP_ALIVE_TIMEOUT.as_bytes()),
        "le Disconnect play mentionne le délai de keep alive dépassé"
    );

    expect_clean_eof(&mut client).await;
}

#[tokio::test]
async fn wrong_and_zero_keep_alive_ids_do_not_disconnect() {
    let addr = spawn_server_with_keep_alive(KeepAliveConfig {
        interval: Duration::from_millis(200),
        timeout: Duration::from_millis(800),
        check_period: Duration::from_millis(20),
    })
    .await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_keep_alive_frame(0))
        .await
        .unwrap();
    client
        .write_all(&compressed_keep_alive_frame(999))
        .await
        .unwrap();

    let id1 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(id1, 1, "identifiant ignoré avant tout Keep Alive serveur");

    client
        .write_all(&compressed_keep_alive_frame(id1 + 12345))
        .await
        .unwrap();

    let gap = Duration::from_millis(300);
    let second = try_read_compressed_frame(&mut client, &mut buf, gap).await;
    assert!(
        second.is_none(),
        "identifiant erroné: attente conservée, pas d'envoi"
    );

    client
        .write_all(&compressed_keep_alive_frame(id1))
        .await
        .unwrap();

    let id2 = read_keep_alive_id(&mut client, &mut buf).await;
    assert_eq!(
        id2,
        id1 + 1,
        "surveillance maintenue après réponse correcte"
    );
}

#[tokio::test]
async fn unknown_packet_id_closes() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut body = Vec::new();
    write_var_int(0x7E, &mut body);
    client.write_all(&encode_frame(&body)).await.unwrap();

    let mut scratch = [0u8; 16];
    let closed = client.read(&mut scratch).await.unwrap();
    assert_eq!(closed, 0, "unknown handshake id must close the connection");
}

use std::sync::atomic::{AtomicU64, Ordering};

static WORLD_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_world_dir() -> std::path::PathBuf {
    let seq = WORLD_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("verdigris-it-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn fresh_store() -> Arc<ChunkStore> {
    Arc::new(ChunkStore::new(unique_world_dir()))
}

async fn consume_world_only(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (login_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10, "Commands 0x10");
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22, "Entity Event 0x22");
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    let (set_time_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73, "set_time précède le centre de cache");
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        content_id, 0x12,
        "set_content d'inventaire avant le centre de cache"
    );
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(center_id, 0x60);
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    for _ in 0..289 {
        let (chunk_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(chunk_id, 0x2E);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
}

fn parse_player_info_update(body: &[u8]) -> Vec<u128> {
    assert_eq!(
        body[0], 0xFF,
        "une mise à jour d'ajout utilise le bitset 0xFF"
    );
    let mut cursor = &body[1..];
    let (count, used) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    let mut uuids = Vec::new();
    for _ in 0..count {
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&cursor[..16]);
        uuids.push(u128::from_be_bytes(bytes));
        cursor = &cursor[16..];
        let (_name, used) = read_string(cursor, MAX_USERNAME_LEN).unwrap().unwrap();
        cursor = &cursor[used..];
        let (_props, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        cursor = &cursor[1..];
        let (_gamemode, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        cursor = &cursor[1..];
        let (_latency, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        cursor = &cursor[1..];
        let (_order, used) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[used..];
        cursor = &cursor[1..];
    }
    uuids
}

fn parse_player_info_remove(body: &[u8]) -> Vec<u128> {
    let (count, used) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[used..];
    let mut uuids = Vec::new();
    for _ in 0..count {
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&cursor[..16]);
        uuids.push(u128::from_be_bytes(bytes));
        cursor = &cursor[16..];
    }
    uuids
}

#[derive(Debug, PartialEq)]
struct AddedEntity {
    entity_id: i32,
    uuid: u128,
    entity_type: i32,
    x: f64,
    y: f64,
    z: f64,
}

fn parse_add_entity(body: &[u8]) -> AddedEntity {
    let (entity_id, used) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[used..];
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&cursor[..16]);
    let uuid = u128::from_be_bytes(bytes);
    cursor = &cursor[16..];
    let (entity_type, used) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    let (x, used) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    let (y, used) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    let (z, used) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    assert_eq!(cursor[0], 0x00, "vitesse LpVec3 nulle encodée sur un octet");
    cursor = &cursor[4..];
    let (data, used) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[used..];
    assert_eq!(data, 0, "add_entity data vaut 0");
    assert!(cursor.is_empty(), "add_entity entièrement consommé");
    AddedEntity {
        entity_id,
        uuid,
        entity_type,
        x,
        y,
        z,
    }
}

fn login_entity_id(body: &[u8]) -> i32 {
    i32::from_be_bytes([body[0], body[1], body[2], body[3]])
}

fn parse_remove_entities(body: &[u8]) -> Vec<i32> {
    let (count, used) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[used..];
    let mut ids = Vec::new();
    for _ in 0..count {
        let (id, used) = read_var_int(cursor).unwrap().unwrap();
        ids.push(id);
        cursor = &cursor[used..];
    }
    ids
}

async fn read_spawn_bundle(client: &mut TcpStream, buf: &mut Vec<u8>) -> AddedEntity {
    let (open_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        open_id, 0x00,
        "le bundle d'apparition ouvre par un délimiteur"
    );
    let (add_id, add_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(add_id, 0x01, "puis add_entity 0x01");
    let added = parse_add_entity(&add_body);
    let (data_id, data_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(data_id, 0x65, "puis set_entity_data 0x65");
    let mut expected = Vec::new();
    write_var_int(added.entity_id, &mut expected);
    expected.extend_from_slice(&[0x09, 0x03, 0x41, 0xA0, 0x00, 0x00, 0x10, 0x00, 0x00, 0xFF]);
    assert_eq!(
        data_body, expected,
        "santé 20.0 et apparence du skin par défaut"
    );
    let (close_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(close_id, 0x00, "le bundle se referme par un délimiteur");
    added
}

async fn consume_world_capturing_entity_id(client: &mut TcpStream, buf: &mut Vec<u8>) -> i32 {
    let (login_id, login_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let entity_id = login_entity_id(&login_body);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10, "Commands 0x10");
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22, "Entity Event 0x22");
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    let (set_time_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73, "set_time précède le centre de cache");
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        content_id, 0x12,
        "set_content d'inventaire avant le centre de cache"
    );
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(center_id, 0x60);
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    for _ in 0..289 {
        let (chunk_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(chunk_id, 0x2E);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
    entity_id
}

fn compressed_client_information_frame(skin: u8, main_hand: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x00, &mut body);
    write_string("en_us", &mut body);
    body.push(10);
    write_var_int(0, &mut body);
    body.push(1);
    body.push(skin);
    write_var_int(main_hand, &mut body);
    body.push(0);
    body.push(1);
    write_var_int(0, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_player_command_frame(entity_id: i32, action: i32, data: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x2A, &mut body);
    write_var_int(entity_id, &mut body);
    write_var_int(action, &mut body);
    write_var_int(data, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

async fn drive_to_play_with_skin(client: &mut TcpStream, buf: &mut Vec<u8>, name: &str, skin: u8) {
    drive_to_login_acknowledged(client, buf, name).await;

    client
        .write_all(&compressed_client_information_frame(skin, 1))
        .await
        .unwrap();

    let (known_packs_id, known_packs_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(known_packs_id, 0x0F);
    assert_core_known_packs(&known_packs_body);

    client
        .write_all(&compressed_known_packs_frame(&[(
            "minecraft",
            "core",
            "26.3",
        )]))
        .await
        .unwrap();

    for _ in 0..verdigris_protocol::network::network_data().registries.len() {
        let (registry_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(registry_id, 0x07);
    }

    let (tags_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(tags_id, 0x0E);

    let (finish_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(finish_id, 0x03);

    client
        .write_all(&compressed_finish_configuration_frame())
        .await
        .unwrap();
}

fn parse_set_entity_data(body: &[u8]) -> (i32, Vec<(u8, i64)>) {
    let (entity_id, used) = read_var_int(body).unwrap().unwrap();
    let mut off = used;
    let mut entries = Vec::new();
    loop {
        let index = body[off];
        off += 1;
        if index == 0xFF {
            break;
        }
        let serializer = body[off];
        off += 1;
        let value = match serializer {
            0 => {
                let v = body[off] as i8 as i64;
                off += 1;
                v
            }
            3 => {
                off += 4;
                0
            }
            8 => {
                let v = body[off] as i64;
                off += 1;
                v
            }
            1 | 20 | 42 => {
                let (v, consumed) = read_var_int(&body[off..]).unwrap().unwrap();
                off += consumed;
                v as i64
            }
            other => panic!("sérialiseur inattendu {other}"),
        };
        entries.push((index, value));
    }
    (entity_id, entries)
}

async fn read_until_set_entity_data(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (i32, Vec<(u8, i64)>) {
    loop {
        let (id, body) = read_one_compressed_frame(client, buf).await;
        if id == 0x65 {
            return parse_set_entity_data(&body);
        }
    }
}

async fn read_spawn_bundle_with_meta(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (AddedEntity, Vec<(u8, i64)>) {
    let (open_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(open_id, 0x00, "ouverture du bundle d'apparition");
    let (add_id, add_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(add_id, 0x01, "add_entity 0x01");
    let added = parse_add_entity(&add_body);
    let (data_id, data_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(data_id, 0x65, "set_entity_data 0x65");
    let (entity_id, entries) = parse_set_entity_data(&data_body);
    assert_eq!(entity_id, added.entity_id);
    let (close_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(close_id, 0x00, "fermeture du bundle");
    (added, entries)
}

#[tokio::test]
async fn entity_metadata_skin_crouch_sprint_over_tcp() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let _alice_local = consume_world_capturing_entity_id(&mut alice, &mut buf_a).await;
    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_with_skin(&mut bob, &mut buf_b, "Bob", 0x7F).await;
    let bob_local = consume_world_capturing_entity_id(&mut bob, &mut buf_b).await;
    let (info_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(tab_id, 0x7D);
    let _alice_seen = read_spawn_bundle_with_meta(&mut bob, &mut buf_b).await;

    let (add_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47, "Alice reçoit l'ajout de Bob");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    expect_system_chat(&mut alice, &mut buf_a).await;
    let (bob_seen, bob_meta) = read_spawn_bundle_with_meta(&mut alice, &mut buf_a).await;
    assert_eq!(bob_seen.entity_id, bob_local);
    assert!(
        bob_meta.contains(&(16, 0x7F)),
        "le skin 0x7F de Bob est annoncé à l'apparition: {bob_meta:?}"
    );

    bob.write_all(&compressed_player_input_frame(0x20))
        .await
        .unwrap();
    let (eid, entries) = read_until_set_entity_data(&mut alice, &mut buf_a).await;
    assert_eq!(eid, bob_local);
    assert!(
        entries.contains(&(0, 0x02)),
        "accroupi: flags 0x02 attendu dans {entries:?}"
    );
    assert!(
        entries.contains(&(6, 5)),
        "accroupi: pose CROUCHING 5 attendue dans {entries:?}"
    );

    let (self_eid, self_entries) = read_until_set_entity_data(&mut bob, &mut buf_b).await;
    assert_eq!(self_eid, bob_local, "Bob reçoit sa propre métadonnée");
    assert!(
        self_entries.contains(&(6, 5)),
        "Bob se voit accroupi: {self_entries:?}"
    );

    bob.write_all(&compressed_player_input_frame(0x00))
        .await
        .unwrap();
    let (eid, entries) = read_until_set_entity_data(&mut alice, &mut buf_a).await;
    assert_eq!(eid, bob_local);
    assert!(
        entries.contains(&(0, 0x00)),
        "relâché: flags 0 attendu dans {entries:?}"
    );
    assert!(
        entries.contains(&(6, 0)),
        "relâché: pose STANDING 0 attendue dans {entries:?}"
    );

    bob.write_all(&compressed_player_command_frame(bob_local, 1, 0))
        .await
        .unwrap();
    let (eid, entries) = read_until_set_entity_data(&mut alice, &mut buf_a).await;
    assert_eq!(eid, bob_local);
    assert!(
        entries.contains(&(0, 0x08)),
        "sprint: flags 0x08 attendu dans {entries:?}"
    );
}

#[tokio::test]
async fn two_clients_share_the_tab_list() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_world_only(&mut alice, &mut buf_a).await;

    let (info_id, info_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    assert_eq!(
        parse_player_info_update(&info_body),
        vec![offline_uuid("Alice")],
        "Alice seule se voit à l'entrée"
    );
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_world_only(&mut bob, &mut buf_b).await;

    let (info_id, info_body) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(info_id, 0x47);
    let mut bob_view = parse_player_info_update(&info_body);
    bob_view.sort();
    let mut expected = vec![offline_uuid("Alice"), offline_uuid("Bob")];
    expected.sort();
    assert_eq!(
        bob_view, expected,
        "Bob reçoit une unique mise à jour contenant Alice et Bob"
    );
    let (tab_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(tab_id, 0x7D);

    let (add_id, add_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47);
    assert_eq!(
        parse_player_info_update(&add_body),
        vec![offline_uuid("Bob")],
        "Alice reçoit l'ajout du seul nouveau joueur Bob"
    );
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D, "le pied de liste d'Alice est réactualisé");

    expect_system_chat(&mut alice, &mut buf_a).await;
    let bob_spawn = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(
        bob_spawn.uuid,
        offline_uuid("Bob"),
        "l'apparition suit l'ajout de Bob"
    );

    drop(bob);

    let (remove_id, remove_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(
        remove_id, 0x4E,
        "départ de Bob: Remove Entities avant la liste"
    );
    assert_eq!(
        parse_remove_entities(&remove_body),
        vec![bob_spawn.entity_id],
        "la disparition cible l'entité de Bob"
    );

    let (remove_id, remove_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(remove_id, 0x46, "départ de Bob: Player Info Remove");
    assert_eq!(
        parse_player_info_remove(&remove_body),
        vec![offline_uuid("Bob")],
        "la suppression cible Bob"
    );
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D, "le pied de liste repasse à un seul joueur");
}

#[tokio::test]
async fn two_players_spawn_and_despawn_as_entities() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let alice_local_id = consume_world_capturing_entity_id(&mut alice, &mut buf_a).await;
    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let bob_local_id = consume_world_capturing_entity_id(&mut bob, &mut buf_b).await;
    let (info_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(info_id, 0x47, "Bob reçoit d'abord sa liste de joueurs");
    let (tab_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(tab_id, 0x7D);

    let alice_seen = read_spawn_bundle(&mut bob, &mut buf_b).await;
    assert_eq!(
        alice_seen.uuid,
        offline_uuid("Alice"),
        "l'apparition d'Alice arrive après l'init de Bob"
    );
    assert_eq!(alice_seen.entity_type, 159, "type joueur 159");
    assert_eq!(alice_seen.entity_id, alice_local_id, "même entité qu'Alice");
    assert_ne!(
        alice_seen.entity_id, bob_local_id,
        "l'entité diffère de l'identifiant local de Bob"
    );
    assert_eq!(
        (alice_seen.x, alice_seen.y, alice_seen.z),
        (0.5, -60.0, 0.5),
        "position de spawn d'Alice"
    );

    let (add_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47, "Alice reçoit l'ADD_PLAYER de Bob");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    expect_system_chat(&mut alice, &mut buf_a).await;
    let bob_seen = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(bob_seen.uuid, offline_uuid("Bob"));
    assert_eq!(bob_seen.entity_type, 159);
    assert_eq!(bob_seen.entity_id, bob_local_id);
    assert_ne!(
        bob_seen.entity_id, alice_local_id,
        "l'entité de Bob diffère de l'identifiant local d'Alice"
    );
    assert_eq!((bob_seen.x, bob_seen.y, bob_seen.z), (0.5, -60.0, 0.5));

    drop(bob);

    let (remove_id, remove_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(remove_id, 0x4E, "disparition: Remove Entities d'abord");
    assert_eq!(
        parse_remove_entities(&remove_body),
        vec![bob_seen.entity_id]
    );

    let (info_remove_id, info_remove_body) =
        read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_remove_id, 0x46, "puis Player Info Remove");
    assert_eq!(
        parse_player_info_remove(&info_remove_body),
        vec![offline_uuid("Bob")]
    );
}

#[tokio::test]
async fn join_and_leave_system_messages_over_tcp() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_world_only(&mut alice, &mut buf_a).await;
    expect_player_info_and_tab(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_world_only(&mut bob, &mut buf_b).await;
    expect_player_info_and_tab(&mut bob, &mut buf_b).await;

    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47, "Alice reçoit l'ajout de Bob à la liste");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);
    let (join_id, join_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(
        join_id, 0x7C,
        "Alice reçoit l'arrivée de Bob en System Chat 0x7C"
    );
    assert_eq!(
        join_body,
        system_chat_payload(&player_joined_message("Bob"), false),
        "le NBT décrit multiplayer.player.joined jaune avec le nom Bob"
    );

    let alice_seen = read_spawn_bundle(&mut bob, &mut buf_b).await;
    assert_eq!(
        alice_seen.uuid,
        offline_uuid("Alice"),
        "Bob ne reçoit jamais son propre message d'arrivée, seulement l'apparition d'Alice"
    );

    let bob_seen = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(bob_seen.uuid, offline_uuid("Bob"));

    drop(bob);

    let (remove_id, remove_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(remove_id, 0x4E, "départ: Remove Entities d'abord");
    assert_eq!(
        parse_remove_entities(&remove_body),
        vec![bob_seen.entity_id]
    );
    let (info_remove_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_remove_id, 0x46, "puis Player Info Remove");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D, "puis le pied de liste");
    let (leave_id, leave_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(
        leave_id, 0x7C,
        "enfin le message système de départ en System Chat 0x7C"
    );
    assert_eq!(
        leave_body,
        system_chat_payload(&player_left_message("Bob"), false),
        "le NBT décrit multiplayer.player.left avec le nom Bob"
    );
}

async fn read_gamemode_update(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (id, body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(id, 0x47, "changement de mode: Player Info Update 0x47");
    assert_eq!(body[0], 0x04, "action UPDATE_GAME_MODE 0x04");
}

#[tokio::test]
async fn spectator_mode_hides_and_restores_entity_over_tcp() {
    let registry = creative_registry(4);
    let addr = spawn_server_with_registry(Arc::clone(&registry)).await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let alice_eid = consume_world_capturing_entity_id(&mut alice, &mut buf_a).await;
    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let bob_eid = consume_world_capturing_entity_id(&mut bob, &mut buf_b).await;
    let (info_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(tab_id, 0x7D);

    let alice_seen = read_spawn_bundle(&mut bob, &mut buf_b).await;
    assert_eq!(alice_seen.entity_id, alice_eid, "Bob voit l'entité d'Alice");

    let (add_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);
    expect_system_chat(&mut alice, &mut buf_a).await;
    let bob_seen = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(bob_seen.entity_id, bob_eid, "Alice voit l'entité de Bob");

    let alice_uuid = offline_uuid("Alice");
    let bob_uuid = offline_uuid("Bob");

    apply_gamemode_change(&registry, bob_uuid, 3);
    read_gamemode_update(&mut alice, &mut buf_a).await;
    let (remove_id, remove_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(
        remove_id, 0x4E,
        "Bob spectateur: Remove Entities chez Alice"
    );
    assert_eq!(
        parse_remove_entities(&remove_body),
        vec![bob_eid],
        "la disparition cible l'entité de Bob"
    );
    read_gamemode_update(&mut bob, &mut buf_b).await;

    apply_gamemode_change(&registry, bob_uuid, 0);
    read_gamemode_update(&mut alice, &mut buf_a).await;
    let bob_again = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(
        bob_again.entity_id, bob_eid,
        "retour en survie: Bob réapparaît chez Alice"
    );
    read_gamemode_update(&mut bob, &mut buf_b).await;

    apply_gamemode_change(&registry, alice_uuid, 3);
    read_gamemode_update(&mut bob, &mut buf_b).await;
    let (remove_id, remove_body) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(
        remove_id, 0x4E,
        "Alice spectatrice: Remove Entities chez Bob"
    );
    assert_eq!(parse_remove_entities(&remove_body), vec![alice_eid]);
    read_gamemode_update(&mut alice, &mut buf_a).await;

    apply_gamemode_change(&registry, bob_uuid, 3);
    read_gamemode_update(&mut bob, &mut buf_b).await;
    let alice_again = read_spawn_bundle(&mut bob, &mut buf_b).await;
    assert_eq!(
        alice_again.entity_id, alice_eid,
        "deux spectateurs: Alice réapparaît chez Bob"
    );
    read_gamemode_update(&mut alice, &mut buf_a).await;
}

fn parse_entity_pos(body: &[u8]) -> (i32, i16, i16, i16) {
    let (eid, used) = read_var_int(body).unwrap().unwrap();
    let mut c = &body[used..];
    let (_props, used) = read_var_int(c).unwrap().unwrap();
    c = &c[used..];
    let dx = i16::from_be_bytes([c[0], c[1]]);
    let dy = i16::from_be_bytes([c[2], c[3]]);
    let dz = i16::from_be_bytes([c[4], c[5]]);
    (eid, dx, dy, dz)
}

fn parse_entity_pos_rot(body: &[u8]) -> (i32, i16, u8) {
    let (eid, used) = read_var_int(body).unwrap().unwrap();
    let mut c = &body[used..];
    let (_props, used) = read_var_int(c).unwrap().unwrap();
    c = &c[used..];
    let dx = i16::from_be_bytes([c[0], c[1]]);
    let yaw = c[6];
    (eid, dx, yaw)
}

fn parse_entity_rot(body: &[u8]) -> (i32, u8) {
    let (eid, used) = read_var_int(body).unwrap().unwrap();
    let c = &body[used..];
    (eid, c[1])
}

fn parse_rotate_head(body: &[u8]) -> (i32, u8) {
    let (eid, used) = read_var_int(body).unwrap().unwrap();
    (eid, body[used])
}

struct SpawnedEntity {
    entity_id: i32,
    x: f64,
    y: f64,
    z: f64,
    pitch_byte: u8,
    yaw_byte: u8,
    head_byte: u8,
}

async fn read_spawn_bundle_full(client: &mut TcpStream, buf: &mut Vec<u8>) -> SpawnedEntity {
    loop {
        let (open_id, _) = read_one_compressed_frame(client, buf).await;
        if open_id == 0x00 {
            break;
        }
    }
    let (add_id, add_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(add_id, 0x01, "puis add_entity 0x01");

    let (entity_id, used) = read_var_int(&add_body).unwrap().unwrap();
    let mut c = &add_body[used..];
    c = &c[16..];
    let (_type, used) = read_var_int(c).unwrap().unwrap();
    c = &c[used..];
    let (x, used) = read_f64(c).unwrap().unwrap();
    c = &c[used..];
    let (y, used) = read_f64(c).unwrap().unwrap();
    c = &c[used..];
    let (z, used) = read_f64(c).unwrap().unwrap();
    c = &c[used..];
    assert_eq!(c[0], 0x00, "octet de vitesse nul");
    let pitch_byte = c[1];
    let yaw_byte = c[2];
    let head_byte = c[3];

    let (data_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(data_id, 0x65, "puis set_entity_data 0x65");
    let (close_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(close_id, 0x00, "le bundle se referme par un délimiteur");

    SpawnedEntity {
        entity_id,
        x,
        y,
        z,
        pitch_byte,
        yaw_byte,
        head_byte,
    }
}

#[tokio::test]
async fn observer_receives_movement_rotation_departure_and_return() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let _alice_id = consume_world_capturing_entity_id(&mut alice, &mut buf_a).await;
    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let bob_id = consume_world_capturing_entity_id(&mut bob, &mut buf_b).await;
    let (info_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(&mut bob, &mut buf_b).await;
    assert_eq!(tab_id, 0x7D);

    let (add_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47, "Alice reçoit l'ADD_PLAYER de Bob");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);

    let first = read_spawn_bundle_full(&mut alice, &mut buf_a).await;
    assert_eq!(first.entity_id, bob_id);
    assert_eq!((first.x, first.y, first.z), (0.5, -60.0, 0.5));

    bob.write_all(&compressed_move_player_pos_frame(1.5, -60.0, 0.5, 0x01))
        .await
        .unwrap();
    let dx = loop {
        let (id, body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
        if id == 0x36 {
            let (eid, dx, _, _) = parse_entity_pos(&body);
            if eid == bob_id && dx != 0 {
                break dx;
            }
        } else if id == 0x37 {
            let (eid, dx, _) = parse_entity_pos_rot(&body);
            if eid == bob_id && dx != 0 {
                break dx;
            }
        }
    };
    assert_eq!(
        dx, 4096,
        "un déplacement de +1 bloc X donne un delta quantifié de 4096"
    );

    bob.write_all(&compressed_move_player_rot_frame(90.0, 0.0, 0x01))
        .await
        .unwrap();
    let yaw_byte = loop {
        let (id, body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
        if id == 0x39 {
            let (eid, yaw) = parse_entity_rot(&body);
            if eid == bob_id {
                break yaw;
            }
        } else if id == 0x37 {
            let (eid, _dx, yaw) = parse_entity_pos_rot(&body);
            if eid == bob_id {
                break yaw;
            }
        }
    };
    assert_eq!(yaw_byte, 0x40, "90° se quantifie en 0x40");
    let head_byte = loop {
        let (id, body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
        if id == 0x55 {
            let (eid, head) = parse_rotate_head(&body);
            if eid == bob_id {
                break head;
            }
        }
    };
    assert_eq!(
        head_byte, yaw_byte,
        "la rotation de tête porte le même octet de lacet"
    );

    alice
        .write_all(&compressed_move_player_pos_frame(140.5, -60.0, 0.5, 0x01))
        .await
        .unwrap();
    let removed = loop {
        let (id, body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
        if id == 0x4E {
            break parse_remove_entities(&body);
        }
    };
    assert_eq!(
        removed,
        vec![bob_id],
        "Alice s'éloigne: Bob sort de sa portée (Remove Entities)"
    );

    alice
        .write_all(&compressed_move_player_pos_frame(0.5, -60.0, 0.5, 0x01))
        .await
        .unwrap();
    let back = read_spawn_bundle_full(&mut alice, &mut buf_a).await;
    assert_eq!(back.entity_id, bob_id, "Bob réapparaît comme entité");
    assert_eq!(
        (back.x, back.y, back.z),
        (1.5, -60.0, 0.5),
        "l'apparition utilise la position de base mémorisée de Bob (1.5 après son +1 bloc), \
         jamais le spawn initial 0.5"
    );
    assert_eq!(
        back.yaw_byte, 0x40,
        "l'apparition porte l'angle de lacet de base mémorisé (90°)"
    );
    assert_eq!(back.head_byte, 0x40, "la tête de base suit le lacet");
    assert_eq!(back.pitch_byte, 0x00, "tangage de base nul");
}

fn compressed_punch_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x2E, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn parse_swing(body: &[u8]) -> (i32, i32, i32, i32) {
    let (entity_id, u1) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[u1..];
    let (hand, u2) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[u2..];
    let (anim, u3) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[u3..];
    let (duration, _u4) = read_var_int(cursor).unwrap().unwrap();
    (entity_id, hand, anim, duration)
}

#[allow(clippy::type_complexity)]
fn parse_set_equipment(body: &[u8]) -> (i32, Vec<(i8, Option<(i32, i32)>)>) {
    let (entity_id, used) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[used..];
    let mut entries = Vec::new();
    loop {
        let raw = cursor[0];
        cursor = &cursor[1..];
        let slot = (raw & 0x7F) as i8;
        let has_more = raw & 0x80 != 0;
        let (count, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let stack = if count > 0 {
            let (item, ci) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[ci..];
            let (_added, ca) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[ca..];
            let (_removed, cr) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[cr..];
            Some((item, count))
        } else {
            None
        };
        entries.push((slot, stack));
        if !has_more {
            break;
        }
    }
    (entity_id, entries)
}

async fn expect_player_info_and_tab(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (info_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(info_id, 0x47);
    let (tab_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(tab_id, 0x7D);
}

async fn expect_system_chat(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(id, 0x7C, "message système d'arrivée (System Chat 0x7C)");
}

fn is_movement_frame(id: i32) -> bool {
    matches!(id, 0x36 | 0x37 | 0x39 | 0x55 | 0x23)
}

async fn read_until_id(client: &mut TcpStream, buf: &mut Vec<u8>, wanted: i32) -> Vec<u8> {
    loop {
        let (id, body) = read_one_compressed_frame(client, buf).await;
        if id == wanted {
            return body;
        }
        assert!(
            is_movement_frame(id),
            "frame inattendue {id:#x} en attendant {wanted:#x}"
        );
    }
}

#[allow(clippy::type_complexity)]
async fn read_spawn_bundle_maybe_equipment(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (AddedEntity, Option<(i32, Vec<(i8, Option<(i32, i32)>)>)>) {
    let (open_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(open_id, 0x00, "ouverture du bundle d'apparition");
    let (add_id, add_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(add_id, 0x01, "add_entity 0x01");
    let added = parse_add_entity(&add_body);
    let (data_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(data_id, 0x65, "set_entity_data 0x65");
    let (next_id, next_body) = read_one_compressed_frame(client, buf).await;
    if next_id == 0x68 {
        let equipment = parse_set_equipment(&next_body);
        let (close_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(close_id, 0x00, "fermeture du bundle après l'équipement");
        (added, Some(equipment))
    } else {
        assert_eq!(next_id, 0x00, "fermeture du bundle sans équipement");
        (added, None)
    }
}

#[tokio::test]
async fn swing_and_equipment_broadcast_over_tcp() {
    let addr = spawn_server().await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let alice_id = consume_world_capturing_entity_id(&mut alice, &mut buf_a).await;
    expect_player_info_and_tab(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let bob_id = consume_world_capturing_entity_id(&mut bob, &mut buf_b).await;
    expect_player_info_and_tab(&mut bob, &mut buf_b).await;
    let alice_seen = read_spawn_bundle(&mut bob, &mut buf_b).await;
    assert_eq!(alice_seen.entity_id, alice_id);

    let (add_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(add_id, 0x47, "Alice reçoit l'ADD_PLAYER de Bob");
    let (tab_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(tab_id, 0x7D);
    expect_system_chat(&mut alice, &mut buf_a).await;
    let bob_spawn = read_spawn_bundle(&mut alice, &mut buf_a).await;
    assert_eq!(bob_spawn.entity_id, bob_id);

    bob.write_all(&compressed_punch_frame()).await.unwrap();
    let anim_body = read_until_id(&mut alice, &mut buf_a, 0x7B).await;
    let (swing_eid, hand, anim, duration) = parse_swing(&anim_body);
    assert_eq!(swing_eid, bob_id, "le balancement porte l'entité de Bob");
    assert_eq!(hand, 0, "main principale");
    assert_eq!(anim, 1, "animation whack");
    assert_eq!(duration, 6, "durée de 6 ticks");

    if let Some((id, _)) =
        try_read_compressed_frame(&mut bob, &mut buf_b, Duration::from_millis(200)).await
    {
        assert!(
            is_movement_frame(id),
            "l'émetteur ne reçoit jamais son propre balancement, reçu {id:#x}"
        );
    }

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    bob.write_all(&compressed_set_creative_mode_slot_frame(36, dirt, 1))
        .await
        .unwrap();
    let eq_body = read_until_id(&mut alice, &mut buf_a, 0x68).await;
    let (eid, entries) = parse_set_equipment(&eq_body);
    assert_eq!(eid, bob_id, "Alice reçoit l'équipement de Bob");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, 0, "emplacement main principale (0)");
    assert_eq!(entries[0].1, Some((dirt, 1)), "terre tenue en main");

    bob.write_all(&compressed_set_carried_item_frame(1))
        .await
        .unwrap();
    let eq_body = read_until_id(&mut alice, &mut buf_a, 0x68).await;
    let (eid, entries) = parse_set_equipment(&eq_body);
    assert_eq!(eid, bob_id, "Alice voit la main passer à vide");
    assert_eq!(entries[0].0, 0);
    assert_eq!(entries[0].1, None, "pile vide encodée 00");

    bob.write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();
    let eq_body = read_until_id(&mut alice, &mut buf_a, 0x68).await;
    let (_eid, entries) = parse_set_equipment(&eq_body);
    assert_eq!(entries[0].1, Some((dirt, 1)), "retour sur la terre");

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    let _carol_id = consume_world_capturing_entity_id(&mut carol, &mut buf_c).await;
    expect_player_info_and_tab(&mut carol, &mut buf_c).await;

    let first = read_spawn_bundle_maybe_equipment(&mut carol, &mut buf_c).await;
    let second = read_spawn_bundle_maybe_equipment(&mut carol, &mut buf_c).await;
    let (bob_bundle, alice_bundle) = if first.0.entity_id == bob_id {
        (first, second)
    } else {
        (second, first)
    };

    assert_eq!(bob_bundle.0.uuid, offline_uuid("Bob"));
    let (eq_eid, eq_entries) = bob_bundle
        .1
        .expect("le bundle d'apparition de Bob contient son équipement");
    assert_eq!(eq_eid, bob_id);
    assert_eq!(eq_entries[0].0, 0);
    assert_eq!(
        eq_entries[0].1,
        Some((dirt, 1)),
        "Carol voit Bob tenir la terre dès l'apparition"
    );

    assert_eq!(alice_bundle.0.uuid, offline_uuid("Alice"));
    assert!(
        alice_bundle.1.is_none(),
        "Alice a la main vide: aucun paquet d'équipement à l'apparition"
    );
}

#[tokio::test]
async fn placed_block_persists_across_restart() {
    let base = unique_world_dir();
    let store = std::sync::Arc::new(ChunkStore::new(&base));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server_store = std::sync::Arc::clone(&store);
    let handle = tokio::spawn(async move {
        let _ = run_with_registry(
            listener,
            KeepAliveConfig::default(),
            server_store,
            creative_registry(4),
            async move {
                let _ = shutdown_rx.await;
            },
        )
        .await;
    });

    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, 55, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let placed = BlockPos { x: 0, y: -60, z: 0 };
    client
        .write_all(&compressed_use_item_on_frame(ground, 1, 1))
        .await
        .unwrap();

    let (_, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    let (update_id, update_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(update_id, 0x08);
    let (pos, state) = read_block_update(&update_body);
    assert_eq!(pos, placed);
    assert_eq!(state, 10, "le dirt est posé avant l'arrêt");

    let (ack_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(ack_id, 0x04);

    shutdown_tx.send(()).unwrap();
    handle.await.unwrap();

    let reopened = ChunkStore::new(&base);
    match reopened.load_chunk(0, 0) {
        LoadOutcome::Loaded(column) => {
            let rel = (-60 - WORLD_MIN_Y) as usize;
            assert_eq!(
                column.state_at(0, rel, 0),
                10,
                "le bloc posé est relu à l'identique après redémarrage"
            );
        }
        LoadOutcome::Absent => panic!("chunk absent après redémarrage"),
        LoadOutcome::Rejected => panic!("chunk rejeté après redémarrage"),
    }

    let _ = std::fs::remove_dir_all(&base);
}

fn compressed_move_player_rot_frame(yaw: f32, pitch: f32, flags: u8) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x20, &mut body);
    write_f32(yaw, &mut body);
    write_f32(pitch, &mut body);
    body.push(flags);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_player_input_frame(flags: u8) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x2B, &mut body);
    body.push(flags);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

async fn wait_for_orientation(registry: &PlayerRegistry, uuid: u128, expected: (f32, f32, bool)) {
    for _ in 0..200 {
        if registry.orientation(uuid) == Some(expected) {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "orientation {expected:?} jamais observée, dernière valeur {:?}",
        registry.orientation(uuid)
    );
}

#[tokio::test]
async fn rotation_and_sneak_are_tracked_server_side() {
    let registry = creative_registry(4);
    let addr = spawn_server_with_registry(Arc::clone(&registry)).await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let uuid = offline_uuid("Verdi");
    assert_eq!(
        registry.orientation(uuid),
        Some((0.0, 0.0, false)),
        "orientation initiale au spawn"
    );

    client
        .write_all(&compressed_move_player_rot_frame(90.0, 30.0, 0x01))
        .await
        .unwrap();
    client
        .write_all(&compressed_player_input_frame(0x20))
        .await
        .unwrap();
    wait_for_orientation(&registry, uuid, (90.0, 30.0, true)).await;

    client
        .write_all(&compressed_player_input_frame(0x00))
        .await
        .unwrap();
    wait_for_orientation(&registry, uuid, (90.0, 30.0, false)).await;
}

async fn drain_until_ack(client: &mut TcpStream, buf: &mut Vec<u8>) -> (Vec<(BlockPos, i32)>, i32) {
    let mut updates = Vec::new();
    loop {
        let (id, body) = read_one_compressed_frame(client, buf).await;
        if id == 0x04 {
            let (sequence, _) = read_var_int(&body).unwrap().unwrap();
            return (updates, sequence);
        }
        assert_eq!(id, 0x08, "seuls des block_update precedent l'accuse");
        updates.push(read_block_update(&body));
    }
}

#[tokio::test]
async fn completing_end_portal_ring_over_tcp() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();

    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let frame_item =
        block_item_of_state(default_state_of_name("minecraft:end_portal_frame").unwrap()).unwrap();
    let ender_eye = item_id_of_name("minecraft:ender_eye").unwrap();
    let end_portal = default_state_of_name("minecraft:end_portal").unwrap();

    let y = -60;
    let frames: [(BlockPos, f32); 12] = [
        (
            BlockPos {
                x: -1,
                y: y - 1,
                z: -2,
            },
            180.0,
        ),
        (
            BlockPos {
                x: 0,
                y: y - 1,
                z: -2,
            },
            180.0,
        ),
        (
            BlockPos {
                x: 1,
                y: y - 1,
                z: -2,
            },
            180.0,
        ),
        (
            BlockPos {
                x: -1,
                y: y - 1,
                z: 2,
            },
            0.0,
        ),
        (
            BlockPos {
                x: 0,
                y: y - 1,
                z: 2,
            },
            0.0,
        ),
        (
            BlockPos {
                x: 1,
                y: y - 1,
                z: 2,
            },
            0.0,
        ),
        (
            BlockPos {
                x: -2,
                y: y - 1,
                z: -1,
            },
            90.0,
        ),
        (
            BlockPos {
                x: -2,
                y: y - 1,
                z: 0,
            },
            90.0,
        ),
        (
            BlockPos {
                x: -2,
                y: y - 1,
                z: 1,
            },
            90.0,
        ),
        (
            BlockPos {
                x: 2,
                y: y - 1,
                z: -1,
            },
            -90.0,
        ),
        (
            BlockPos {
                x: 2,
                y: y - 1,
                z: 0,
            },
            -90.0,
        ),
        (
            BlockPos {
                x: 2,
                y: y - 1,
                z: 1,
            },
            -90.0,
        ),
    ];

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, frame_item, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let mut seq = 1;
    for (ground, yaw) in frames {
        client
            .write_all(&compressed_move_player_rot_frame(yaw, 0.0, 0))
            .await
            .unwrap();
        client
            .write_all(&compressed_use_item_on_frame(ground, 1, seq))
            .await
            .unwrap();
        let (updates, ack) = drain_until_ack(&mut client, &mut buf).await;
        assert_eq!(ack, seq, "accuse de pose du cadre");
        let placed = ground.offset(0, 1, 0);
        assert!(
            updates.iter().any(|&(p, _)| p == placed),
            "cadre pose a {placed:?}"
        );
        seq += 1;
    }

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, ender_eye, 1))
        .await
        .unwrap();
    client
        .write_all(&compressed_set_carried_item_frame(0))
        .await
        .unwrap();

    let frame_positions: Vec<BlockPos> = frames
        .iter()
        .map(|(ground, _)| ground.offset(0, 1, 0))
        .collect();
    let last = *frame_positions.last().unwrap();

    for fp in &frame_positions[..frame_positions.len() - 1] {
        client
            .write_all(&compressed_use_item_on_frame(*fp, 1, seq))
            .await
            .unwrap();
        let (updates, ack) = drain_until_ack(&mut client, &mut buf).await;
        assert_eq!(ack, seq);
        assert_eq!(
            updates.len(),
            1,
            "pose d'oeil non finale: seul le cadre est mis a jour"
        );
        assert_eq!(updates[0].0, *fp);
        assert_eq!(property_of(updates[0].1, "eye"), Some("true"));
        seq += 1;
    }

    client
        .write_all(&compressed_use_item_on_frame(last, 1, seq))
        .await
        .unwrap();

    let (id, body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        id, 0x08,
        "12e oeil: le cadre complete est mis a jour en premier"
    );
    let (pos, state) = read_block_update(&body);
    assert_eq!(pos, last, "mise a jour du cadre venant d'etre complete");
    assert_eq!(property_of(state, "eye"), Some("true"));

    let mut interior = Vec::new();
    let ack;
    loop {
        let (id, body) = read_one_compressed_frame(&mut client, &mut buf).await;
        if id == 0x04 {
            let (sequence, _) = read_var_int(&body).unwrap().unwrap();
            ack = sequence;
            break;
        }
        assert_eq!(id, 0x08, "aucun accuse entre les mises a jour interieures");
        interior.push(read_block_update(&body));
    }

    assert_eq!(interior.len(), 9, "neuf mises a jour pour l'interieur 3x3");
    assert_eq!(ack, seq, "un seul accuse 0x04, celui de la pose de l'oeil");

    let mut expected = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            expected.push(BlockPos { x: dx, y, z: dz });
        }
    }
    for cell in &expected {
        let entry = interior
            .iter()
            .find(|&&(p, _)| p == *cell)
            .unwrap_or_else(|| panic!("case interieure {cell:?} manquante"));
        assert_eq!(entry.1, end_portal, "case interieure posee en end_portal");
    }
    let mut keys: Vec<(i32, i32, i32)> = interior.iter().map(|&(p, _)| (p.x, p.y, p.z)).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 9, "les neuf cases sont distinctes");
    for (p, _) in &interior {
        assert!(
            expected.contains(p),
            "mise a jour hors de l'interieur: {p:?}"
        );
    }
}

fn compressed_chat_frame(message: &str, timestamp: i64, salt: i64) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x09, &mut body);
    write_string(message, &mut body);
    write_i64(timestamp, &mut body);
    write_i64(salt, &mut body);
    body.push(0x00);
    body.push(0x00);
    body.extend_from_slice(&[0x00, 0x00, 0x00]);
    body.push(0x01);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_chat_ack_frame(offset: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x06, &mut body);
    write_var_int(offset, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_chat_session_update_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x0A, &mut body);
    body.extend_from_slice(&[0u8; 16]);
    write_i64(0, &mut body);
    write_var_int(4, &mut body);
    body.extend_from_slice(&[0xAB; 4]);
    write_var_int(5, &mut body);
    body.extend_from_slice(&[0xCD; 5]);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

#[derive(Debug)]
struct PlayerChatFrame {
    global_index: i32,
    sender: u128,
    content: String,
    chat_type: i32,
}

fn parse_player_chat(body: &[u8]) -> PlayerChatFrame {
    let (global_index, c) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[c..];
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&cursor[..16]);
    let sender = u128::from_be_bytes(uuid);
    cursor = &cursor[16..];
    let (_index, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    assert_eq!(cursor[0], 0x00, "player_chat non signé");
    cursor = &cursor[1..];
    let (content, c) = read_string(cursor, MAX_STRING_LEN).unwrap().unwrap();
    cursor = &cursor[c..];
    cursor = &cursor[16..];
    let (_last_seen, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    cursor = &cursor[1..];
    let (_filter, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let (chat_type, _c) = read_var_int(cursor).unwrap().unwrap();
    PlayerChatFrame {
        global_index,
        sender,
        content,
        chat_type,
    }
}

async fn read_skipping_until_id(stream: &mut TcpStream, buf: &mut Vec<u8>, want: i32) -> Vec<u8> {
    loop {
        let (id, body) = read_one_compressed_frame(stream, buf).await;
        if id == want {
            return body;
        }
    }
}

async fn spawn_server_with_permission(level: u8) -> SocketAddr {
    spawn_server_with_registry(creative_registry(level)).await
}

async fn two_players_in_play() -> (SocketAddr, TcpStream, Vec<u8>, TcpStream, Vec<u8>) {
    let addr = spawn_server_with_permission(0).await;
    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_empty_world(&mut bob, &mut buf_b).await;

    (addr, alice, buf_a, bob, buf_b)
}

fn compressed_command_frame(command: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_string(command, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

async fn read_until_gamemode_update(stream: &mut TcpStream, buf: &mut Vec<u8>) {
    loop {
        let (id, body) = read_one_compressed_frame(stream, buf).await;
        if id == 0x47 && body[0] == 0x04 {
            return;
        }
    }
}

#[tokio::test]
async fn gamemode_command_packets_order_and_targets() {
    let addr = spawn_server_with_permission(4).await;
    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_empty_world(&mut bob, &mut buf_b).await;

    alice
        .write_all(&compressed_command_frame("gamemode survival"))
        .await
        .unwrap();
    let abilities = read_skipping_until_id(&mut alice, &mut buf_a, 0x41).await;
    assert_eq!(abilities[0], 0x00, "survie: capacités sans vol");
    let (info_id, info_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(
        info_id, 0x47,
        "player_info_update suit directement les capacités"
    );
    assert_eq!(info_body[0], 0x04, "action UPDATE_GAME_MODE");
    let (event_id, event_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(event_id, 0x27, "game_event suit le player_info_update");
    assert_eq!(
        event_body,
        vec![0x03, 0x00, 0x00, 0x00, 0x00],
        "event 3, survie 0.0"
    );
    let (chat_id, chat_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(chat_id, 0x7C, "message de succès en dernier");
    assert!(contains_subslice(
        &chat_body,
        b"commands.gamemode.success.self"
    ));
    read_until_gamemode_update(&mut bob, &mut buf_b).await;

    alice
        .write_all(&compressed_command_frame("gamemode creative"))
        .await
        .unwrap();
    let abilities = read_skipping_until_id(&mut alice, &mut buf_a, 0x41).await;
    assert_eq!(abilities[0], 0x0D, "créatif: capacités de vol");
    let (info_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(info_id, 0x47);
    let (event_id, event_body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(event_id, 0x27);
    assert_eq!(
        event_body,
        vec![0x03, 0x3f, 0x80, 0x00, 0x00],
        "event 3, créatif 1.0"
    );
    let (chat_id, _) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(chat_id, 0x7C);

    alice
        .write_all(&compressed_command_frame("gamemode creative"))
        .await
        .unwrap();
    while let Some((id, _)) =
        try_read_compressed_frame(&mut alice, &mut buf_a, Duration::from_millis(200)).await
    {
        assert_ne!(id, 0x41, "mode déjà actif: aucune capacité renvoyée");
        assert_ne!(id, 0x27, "mode déjà actif: aucun game_event");
    }

    alice
        .write_all(&compressed_command_frame("gamemode survival Bob"))
        .await
        .unwrap();
    let abilities = read_skipping_until_id(&mut bob, &mut buf_b, 0x41).await;
    assert_eq!(abilities[0], 0x00, "Bob passe en survie");
    let bob_feedback = read_skipping_until_id(&mut bob, &mut buf_b, 0x7C).await;
    assert!(
        contains_subslice(&bob_feedback, b"gameMode.changed"),
        "Bob reçoit le message gameMode.changed"
    );
    let alice_feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&alice_feedback, b"commands.gamemode.success.other"),
        "Alice reçoit le succès pour autrui"
    );
}

fn decode_set_time(body: &[u8]) -> (i64, Vec<(i32, i64)>) {
    let (game_time, c) = read_i64(body).unwrap().unwrap();
    let mut cursor = &body[c..];
    let (count, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let mut clocks = Vec::new();
    for _ in 0..count {
        let (id, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let (total, c) = read_var_long(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        cursor = &cursor[8..];
        clocks.push((id, total));
    }
    (game_time, clocks)
}

async fn read_set_time_with_clock(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (i64, Vec<(i32, i64)>) {
    loop {
        let body = read_skipping_until_id(stream, buf, 0x73).await;
        let decoded = decode_set_time(&body);
        if !decoded.1.is_empty() {
            return decoded;
        }
    }
}

async fn read_command_feedback(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    needle: &[u8],
) -> Vec<u8> {
    loop {
        let body = read_skipping_until_id(stream, buf, 0x7C).await;
        if contains_subslice(&body, needle) {
            return body;
        }
    }
}

async fn consume_join_clear(client: &mut TcpStream, buf: &mut Vec<u8>) -> (i64, Vec<(i32, i64)>) {
    let (login_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10);
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22);
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, game_event_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    assert_eq!(game_event_body[0], 13);
    let (set_time_id, set_time_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73, "set_time complet avant le premier chunk");
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        content_id, 0x12,
        "set_content d'inventaire avant le centre de cache"
    );
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        center_id, 0x60,
        "météo Clear: aucun game_event entre set_time et le centre de cache"
    );
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    for _ in 0..289 {
        let (chunk_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(chunk_id, 0x2E);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
    decode_set_time(&set_time_body)
}

async fn consume_join_rain(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let (login_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10);
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22);
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, game_event_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    assert_eq!(game_event_body[0], 13);
    let (set_time_id, set_time_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73);
    let (_, clocks) = decode_set_time(&set_time_body);
    assert_eq!(clocks.len(), 2, "set_time complet à la connexion");
    let (ge1_id, ge1_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(ge1_id, 0x27, "météo Rain: game_event après le set_time");
    assert_eq!(ge1_body, vec![0x01, 0x00, 0x00, 0x00, 0x00]);
    let (ge7_id, ge7_body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(ge7_id, 0x27);
    assert_eq!(ge7_body, vec![0x07, 0x3f, 0x80, 0x00, 0x00]);
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(
        content_id, 0x12,
        "set_content d'inventaire après la météo, avant le centre de cache"
    );
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(center_id, 0x60, "la météo précède le premier chunk");
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    for _ in 0..289 {
        let (chunk_id, _) = read_one_compressed_frame(client, buf).await;
        assert_eq!(chunk_id, 0x2E);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
}

#[tokio::test]
async fn time_and_weather_commands_over_tcp() {
    let addr = spawn_server_with_permission(4).await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    let (_game_time, clocks) = consume_join_clear(&mut alice, &mut buf_a).await;
    assert_eq!(clocks.len(), 2, "les deux horloges sont transmises");
    assert_eq!(clocks[0].0, 0, "première horloge: identifiant overworld 0");
    assert_eq!(clocks[1].0, 1, "seconde horloge: identifiant the_end 1");

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let _ = consume_join_clear(&mut bob, &mut buf_b).await;

    alice
        .write_all(&compressed_command_frame("time set 13000"))
        .await
        .unwrap();
    read_command_feedback(&mut alice, &mut buf_a, b"commands.time.set.absolute").await;
    let (_, a_clocks) = read_set_time_with_clock(&mut alice, &mut buf_a).await;
    assert_eq!(
        a_clocks,
        vec![(0, 13000)],
        "Alice reçoit l'horloge 0 à 13000"
    );
    let (_, b_clocks) = read_set_time_with_clock(&mut bob, &mut buf_b).await;
    assert_eq!(b_clocks, vec![(0, 13000)], "Bob aussi");

    alice
        .write_all(&compressed_command_frame("time set day"))
        .await
        .unwrap();
    read_command_feedback(&mut alice, &mut buf_a, b"commands.time.set.time_marker").await;
    let (_, a_clocks) = read_set_time_with_clock(&mut alice, &mut buf_a).await;
    assert_eq!(a_clocks.len(), 1);
    assert_eq!(a_clocks[0].0, 0);
    assert_eq!(
        a_clocks[0].1.rem_euclid(24000),
        1000,
        "l'horloge avance au prochain marqueur day"
    );
    let (_, b_clocks) = read_set_time_with_clock(&mut bob, &mut buf_b).await;
    assert_eq!(b_clocks[0].1.rem_euclid(24000), 1000);

    alice
        .write_all(&compressed_command_frame("weather rain"))
        .await
        .unwrap();
    read_command_feedback(&mut alice, &mut buf_a, b"commands.weather.set.rain").await;
    let ge = read_skipping_until_id(&mut alice, &mut buf_a, 0x27).await;
    assert_eq!(
        ge,
        vec![0x01, 0x00, 0x00, 0x00, 0x00],
        "Alice: game_event 1 (0.0)"
    );
    let ge = read_skipping_until_id(&mut alice, &mut buf_a, 0x27).await;
    assert_eq!(
        ge,
        vec![0x07, 0x3f, 0x80, 0x00, 0x00],
        "Alice: game_event 7 (1.0)"
    );
    let ge = read_skipping_until_id(&mut bob, &mut buf_b, 0x27).await;
    assert_eq!(
        ge,
        vec![0x01, 0x00, 0x00, 0x00, 0x00],
        "Bob: game_event 1 (0.0)"
    );
    let ge = read_skipping_until_id(&mut bob, &mut buf_b, 0x27).await;
    assert_eq!(
        ge,
        vec![0x07, 0x3f, 0x80, 0x00, 0x00],
        "Bob: game_event 7 (1.0)"
    );

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    consume_join_rain(&mut carol, &mut buf_c).await;

    alice
        .write_all(&compressed_command_frame("weather clear"))
        .await
        .unwrap();
    read_command_feedback(&mut alice, &mut buf_a, b"commands.weather.set.clear").await;
    for (stream, buf, who) in [
        (&mut alice, &mut buf_a, "Alice"),
        (&mut bob, &mut buf_b, "Bob"),
        (&mut carol, &mut buf_c, "Carol"),
    ] {
        let ge = read_skipping_until_id(stream, buf, 0x27).await;
        assert_eq!(
            ge,
            vec![0x02, 0x00, 0x00, 0x00, 0x00],
            "{who}: game_event 2 (0.0)"
        );
        let ge = read_skipping_until_id(stream, buf, 0x27).await;
        assert_eq!(
            ge,
            vec![0x07, 0x00, 0x00, 0x00, 0x00],
            "{who}: game_event 7 (0.0)"
        );
    }
}

#[tokio::test]
async fn chat_global_index_is_per_connection() {
    let (addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;
    let alice_uuid = offline_uuid("Alice");
    let bob_uuid = offline_uuid("Bob");

    alice
        .write_all(&compressed_chat_frame("hello world", 0x1111, 0x2222))
        .await
        .unwrap();
    let a0 = parse_player_chat(&read_skipping_until_id(&mut alice, &mut buf_a, 0x42).await);
    let b0 = parse_player_chat(&read_skipping_until_id(&mut bob, &mut buf_b, 0x42).await);
    assert_eq!(
        a0.global_index, 0,
        "le premier player_chat d'Alice porte l'index 0"
    );
    assert_eq!(
        b0.global_index, 0,
        "le premier player_chat de Bob porte l'index 0"
    );
    assert_eq!(a0.sender, alice_uuid);
    assert_eq!(b0.sender, alice_uuid);
    assert_eq!(a0.content, "hello world");
    assert_eq!(b0.content, "hello world");
    assert_eq!(a0.chat_type, 1, "type de chat minecraft:chat (holder 1)");
    assert_eq!(b0.chat_type, 1);

    bob.write_all(&compressed_chat_frame("salut", 0, 0))
        .await
        .unwrap();
    let a1 = parse_player_chat(&read_skipping_until_id(&mut alice, &mut buf_a, 0x42).await);
    let b1 = parse_player_chat(&read_skipping_until_id(&mut bob, &mut buf_b, 0x42).await);
    assert_eq!(a1.global_index, 1, "deuxième player_chat reçu par Alice");
    assert_eq!(b1.global_index, 1, "deuxième player_chat reçu par Bob");
    assert_eq!(a1.sender, bob_uuid);
    assert_eq!(a1.content, "salut");

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    consume_empty_world(&mut carol, &mut buf_c).await;

    alice
        .write_all(&compressed_chat_frame("encore", 0, 0))
        .await
        .unwrap();
    let c0 = parse_player_chat(&read_skipping_until_id(&mut carol, &mut buf_c, 0x42).await);
    assert_eq!(
        c0.global_index, 0,
        "le premier player_chat reçu par Carol porte l'index 0"
    );
    assert_eq!(c0.content, "encore");
}

#[tokio::test]
async fn chat_illegal_characters_disconnects_and_notifies_others() {
    let (_addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;

    alice
        .write_all(&compressed_chat_frame("a\u{a7}b", 0, 0))
        .await
        .unwrap();

    let disconnect = read_skipping_until_id(&mut alice, &mut buf_a, 0x20).await;
    assert_eq!(
        disconnect[0], 0x0A,
        "disconnect play = composant NBT compound"
    );
    assert!(
        contains_subslice(&disconnect, b"multiplayer.disconnect.illegal_characters"),
        "la clé de déconnexion attendue est présente"
    );

    let left = read_skipping_until_id(&mut bob, &mut buf_b, 0x7C).await;
    assert!(
        contains_subslice(&left, b"multiplayer.player.left"),
        "Bob reçoit le message de départ d'Alice"
    );

    expect_clean_eof(&mut alice).await;
}

#[tokio::test]
async fn chat_command_illegal_characters_disconnects() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_string("say a\u{7f}b", &mut body);
    client
        .write_all(&encode_compressed_frame(&body, CLIENT_THRESHOLD))
        .await
        .unwrap();

    let disconnect = read_skipping_until_id(&mut client, &mut buf, 0x20).await;
    assert!(
        contains_subslice(&disconnect, b"multiplayer.disconnect.illegal_characters"),
        "une commande à caractères interdits déconnecte aussi"
    );
    expect_clean_eof(&mut client).await;
}

#[tokio::test]
async fn chat_command_replies_unknown_command() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_string("nope", &mut body);
    client
        .write_all(&encode_compressed_frame(&body, CLIENT_THRESHOLD))
        .await
        .unwrap();

    let system = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&system, b"command.unknown.command"),
        "une commande inconnue répond command.unknown.command"
    );
}

#[tokio::test]
async fn teleport_is_refused_below_permission_two() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, "Lowly").await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_command_frame("tp 0 100 0"))
        .await
        .unwrap();

    let system = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&system, b"command.unknown.command"),
        "/tp sous le niveau 2 est traité comme commande inconnue"
    );
    while let Some((id, _)) =
        try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(200)).await
    {
        assert_ne!(
            id, 0x49,
            "aucune téléportation n'est exécutée sans permission"
        );
    }
}

#[tokio::test]
async fn chat_spam_disconnects_after_broadcasting_last_message() {
    let (_addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;

    let burst: Vec<u8> = (0..11)
        .flat_map(|i| compressed_chat_frame(&format!("m{i}"), 0, 0))
        .collect();
    alice.write_all(&burst).await.unwrap();

    let mut alice_chats = 0;
    let disconnect;
    loop {
        let (id, body) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
        if id == 0x42 {
            alice_chats += 1;
        } else if id == 0x20 {
            disconnect = body;
            break;
        }
    }
    assert!(
        alice_chats >= 1,
        "le message qui atteint le seuil est diffusé avant l'éjection"
    );
    assert!(
        contains_subslice(&disconnect, b"disconnect.spam"),
        "l'éjection anti-spam utilise la clé disconnect.spam"
    );

    let mut bob_chats = 0;
    while bob_chats < alice_chats {
        read_skipping_until_id(&mut bob, &mut buf_b, 0x42).await;
        bob_chats += 1;
    }
    assert_eq!(
        bob_chats, alice_chats,
        "Bob reçoit chaque message accepté, dont le dernier précédant l'éjection"
    );

    expect_clean_eof(&mut alice).await;
}

#[tokio::test]
async fn chat_ack_and_session_update_produce_no_frame() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_chat_ack_frame(0))
        .await
        .unwrap();
    client
        .write_all(&compressed_chat_session_update_frame())
        .await
        .unwrap();

    let silence =
        try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(
        silence.is_none(),
        "chat_ack et chat_session_update ne produisent aucune trame sortante"
    );

    client
        .write_all(&compressed_chat_frame("ping", 0, 0))
        .await
        .unwrap();
    let chat = parse_player_chat(&read_skipping_until_id(&mut client, &mut buf, 0x42).await);
    assert_eq!(
        chat.content, "ping",
        "le chat fonctionne toujours après les paquets ignorés"
    );
    assert_eq!(chat.global_index, 0);
}

fn compressed_chat_command_frame(command: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_string(command, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_chat_command_signed_frame(command: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x08, &mut body);
    write_string(command, &mut body);
    write_i64(0, &mut body);
    write_i64(0, &mut body);
    write_var_int(0, &mut body);
    body.push(0x00);
    body.extend_from_slice(&[0x00, 0x00, 0x00]);
    body.push(0x01);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_command_suggestion_frame(id: i32, text: &str) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x0F, &mut body);
    write_var_int(id, &mut body);
    write_string(text, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn commands_root_literals(body: &[u8]) -> Vec<String> {
    let (count, c) = read_var_int(body).unwrap().unwrap();
    let mut cursor = &body[c..];
    let mut flags_of = Vec::new();
    let mut children_of = Vec::new();
    let mut name_of = Vec::new();
    for _ in 0..count {
        let flags = cursor[0];
        cursor = &cursor[1..];
        let (nchildren, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let mut children = Vec::new();
        for _ in 0..nchildren {
            let (child, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            children.push(child as usize);
        }
        if flags & 0x08 != 0 {
            let (_redirect, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
        }
        let name = if flags & 0x03 != 0 {
            let (len, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            let text = String::from_utf8(cursor[..len as usize].to_vec()).unwrap();
            cursor = &cursor[len as usize..];
            text
        } else {
            String::new()
        };
        if flags & 0x03 == 0x02 {
            let (parser, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            match parser {
                3 => {
                    let pflags = cursor[0];
                    cursor = &cursor[1..];
                    if pflags & 0x01 != 0 {
                        cursor = &cursor[4..];
                    }
                    if pflags & 0x02 != 0 {
                        cursor = &cursor[4..];
                    }
                }
                5 => {
                    let (_, c) = read_var_int(cursor).unwrap().unwrap();
                    cursor = &cursor[c..];
                }
                6 => cursor = &cursor[1..],
                0x2b => cursor = &cursor[4..],
                _ => {}
            }
        }
        if flags & 0x10 != 0 {
            let (len, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            cursor = &cursor[len as usize..];
        }
        flags_of.push(flags);
        children_of.push(children);
        name_of.push(name);
    }
    let (root, _) = read_var_int(cursor).unwrap().unwrap();
    children_of[root as usize]
        .iter()
        .map(|&i| name_of[i].clone())
        .collect()
}

#[tokio::test]
async fn commands_packet_precedes_entity_event_and_filters_for_level_zero() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;

    let (login_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(abilities_id, 0x41);

    consume_update_recipes(&mut client, &mut buf).await;
    let (commands_id, commands_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(
        commands_id, 0x10,
        "le premier paquet de commandes précède tout"
    );
    let literals = commands_root_literals(&commands_body);
    assert_eq!(
        literals,
        vec!["help", "list", "msg", "tell", "w"],
        "un joueur niveau 0 ne voit que les commandes sociales"
    );

    let (entity_event_id, entity_event_body) =
        read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(entity_event_id, 0x22, "puis le niveau de permission");
    consume_recipe_book(&mut client, &mut buf).await;
    assert_eq!(
        *entity_event_body.last().unwrap(),
        24,
        "le statut d'un joueur niveau 0 vaut 24"
    );
}

#[tokio::test]
async fn permission_change_reemits_commands_then_entity_event() {
    let registry = creative_registry(0);
    let registry_handle = Arc::clone(&registry);
    let addr = spawn_server_with_registry(registry).await;

    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    broadcast_permission_change(&registry_handle, offline_uuid("Verdi"), 4);

    let commands_body = read_skipping_until_id(&mut client, &mut buf, 0x10).await;
    let literals = commands_root_literals(&commands_body);
    assert!(
        literals.contains(&"gamemode".to_owned()),
        "l'arbre reflète le nouveau niveau: {literals:?}"
    );

    let entity_event_body = read_skipping_until_id(&mut client, &mut buf, 0x22).await;
    assert_eq!(
        *entity_event_body.last().unwrap(),
        28,
        "le statut d'un opérateur niveau 4 vaut 28"
    );
}

#[tokio::test]
async fn list_command_reports_players() {
    let (_addr, mut alice, mut buf_a, _bob, _buf_b) = two_players_in_play().await;

    alice
        .write_all(&compressed_chat_command_frame("list"))
        .await
        .unwrap();

    let system = loop {
        let body = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
        if contains_subslice(&body, b"commands.list.players") {
            break body;
        }
    };
    assert!(contains_subslice(&system, b"Alice"));
    assert!(contains_subslice(&system, b"Bob"));
}

#[tokio::test]
async fn unknown_command_sends_error_then_context() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_chat_command_frame("frobnicate"))
        .await
        .unwrap();

    let first = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&first, b"command.unknown.command"),
        "première ligne: erreur inconnue"
    );
    let second = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&second, b"command.context.here"),
        "seconde ligne: contexte d'erreur"
    );
}

#[tokio::test]
async fn time_command_is_unknown_for_level_zero() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_chat_command_frame("time set day"))
        .await
        .unwrap();

    let system = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&system, b"command.unknown.command"),
        "time est absent de l'arbre d'un joueur niveau 0"
    );
}

#[tokio::test]
async fn msg_command_sends_incoming_and_outgoing() {
    let (_addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;
    let alice_uuid = offline_uuid("Alice");

    alice
        .write_all(&compressed_chat_command_signed_frame("msg Bob psst"))
        .await
        .unwrap();

    let to_bob = parse_player_chat(&read_skipping_until_id(&mut bob, &mut buf_b, 0x42).await);
    assert_eq!(to_bob.content, "psst");
    assert_eq!(to_bob.sender, alice_uuid);
    assert_eq!(to_bob.chat_type, 3, "msg_command_incoming (holder 3)");

    let to_alice = parse_player_chat(&read_skipping_until_id(&mut alice, &mut buf_a, 0x42).await);
    assert_eq!(to_alice.content, "psst");
    assert_eq!(to_alice.chat_type, 4, "msg_command_outgoing (holder 4)");
}

#[tokio::test]
async fn oversized_command_disconnects() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let mut body = Vec::new();
    write_var_int(0x07, &mut body);
    write_string(&"a".repeat(32768), &mut body);
    client
        .write_all(&encode_compressed_frame(&body, CLIENT_THRESHOLD))
        .await
        .unwrap();

    let disconnect = read_skipping_until_id(&mut client, &mut buf, 0x20).await;
    assert!(
        contains_subslice(&disconnect, b"Paquet invalide"),
        "une commande au-delà de 32767 est rejetée au décodage"
    );
}

#[tokio::test]
async fn oversized_suggestion_is_ignored() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_command_suggestion_frame(7, &"a".repeat(300)))
        .await
        .unwrap();

    let silence =
        try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(
        silence.is_none(),
        "une suggestion trop longue est ignorée silencieusement"
    );
}

#[tokio::test]
async fn suggestion_returns_sorted_gamemodes() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_command_suggestion_frame(1, "/gamemode "))
        .await
        .unwrap();

    let payload = read_skipping_until_id(&mut client, &mut buf, 0x0F).await;
    let mut expected = vec![0x01, 0x0a, 0x00, 0x04];
    for name in ["adventure", "creative", "spectator", "survival"] {
        expected.push(name.len() as u8);
        expected.extend_from_slice(name.as_bytes());
        expected.push(0x00);
    }
    assert_eq!(payload, expected, "les quatre modes triés sans infobulle");
}

#[tokio::test]
async fn burst_of_suggestions_collapses_to_last_id() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let mut batch = Vec::new();
    for id in 1..=10 {
        batch.extend_from_slice(&compressed_command_suggestion_frame(id, "/gamemode "));
    }
    client.write_all(&batch).await.unwrap();
    sleep(Duration::from_millis(500)).await;

    let mut responded = Vec::new();
    while let Some((id, payload)) =
        try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(200)).await
    {
        if id == 0x0F {
            let (req_id, _) = read_var_int(&payload).unwrap().unwrap();
            responded.push(req_id);
        }
    }
    assert!(
        responded.contains(&10),
        "l'identifiant 10 reçoit une réponse"
    );
    for req_id in &responded {
        assert!(
            *req_id == 1 || *req_id == 10,
            "toute réponse porte l'identifiant 1 ou 10, obtenu {req_id}"
        );
    }
}

#[tokio::test]
async fn spaced_suggestions_each_get_a_response() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let mut seen = Vec::new();
    for id in 1..=3 {
        client
            .write_all(&compressed_command_suggestion_frame(id, "/gamemode "))
            .await
            .unwrap();
        sleep(Duration::from_millis(100)).await;
        loop {
            let (fid, payload) =
                try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(500))
                    .await
                    .expect("une réponse de suggestion est attendue");
            if fid == 0x0F {
                let (req_id, _) = read_var_int(&payload).unwrap().unwrap();
                seen.push(req_id);
                break;
            }
        }
    }
    assert_eq!(
        seen,
        vec![1, 2, 3],
        "chaque requête espacée reçoit sa réponse"
    );
}

#[tokio::test]
async fn command_spam_disconnects_level_zero_player() {
    let addr = spawn_server_with_permission(0).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let burst = compressed_chat_command_frame("list").repeat(11);
    client.write_all(&burst).await.unwrap();

    let disconnect = read_skipping_until_id(&mut client, &mut buf, 0x20).await;
    assert!(
        contains_subslice(&disconnect, b"disconnect.spam"),
        "une rafale de commandes éjecte un joueur non opérateur"
    );
    expect_clean_eof(&mut client).await;
}

fn parse_player_position(body: &[u8]) -> (i32, f64, f64, f64) {
    let mut cursor = body;
    let (id, consumed) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (x, consumed) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (y, consumed) = read_f64(cursor).unwrap().unwrap();
    cursor = &cursor[consumed..];
    let (z, _) = read_f64(cursor).unwrap().unwrap();
    (id, x, y, z)
}

#[tokio::test]
async fn teleport_rejects_non_finite_coordinates_without_publishing() {
    let addr = spawn_server_with_permission(4).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, "Alice").await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_command_frame("tp NaN 100 0"))
        .await
        .unwrap();

    let system = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    assert!(
        contains_subslice(&system, b"argument.pos.missing.double"),
        "une coordonnée non finie est refusée par une erreur de syntaxe"
    );
    while let Some((id, _)) =
        try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(200)).await
    {
        assert_ne!(
            id, 0x49,
            "aucune téléportation n'est publiée pour des coordonnées non finies"
        );
    }
}

#[tokio::test]
async fn teleport_self_player_and_remote_over_tcp() {
    let addr = spawn_server_with_permission(4).await;
    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_empty_world(&mut bob, &mut buf_b).await;

    alice
        .write_all(&compressed_command_frame("tp 0 100 0"))
        .await
        .unwrap();
    let position = read_skipping_until_id(&mut alice, &mut buf_a, 0x49).await;
    let (teleport_id, x, y, z) = parse_player_position(&position);
    assert_ne!(
        teleport_id, 1,
        "l'identifiant de téléportation n'est pas celui du spawn"
    );
    assert_eq!(
        (x, y, z),
        (0.5, 100.0, 0.5),
        "entiers x,z centrés, y intact"
    );
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&feedback, b"commands.teleport.success.location.single"),
        "retour location.single"
    );
    assert!(contains_subslice(&feedback, b"100.000000"));

    alice
        .write_all(&compressed_move_player_pos_frame(24.5, 100.0, 0.5, 0x01))
        .await
        .unwrap();
    while let Some((id, _)) =
        try_read_compressed_frame(&mut alice, &mut buf_a, Duration::from_millis(300)).await
    {
        assert_ne!(
            id, 0x60,
            "un déplacement avant l'accusé ne recentre aucun chunk"
        );
    }

    alice
        .write_all(&compressed_accept_teleportation_frame(
            teleport_id,
            0.5,
            100.0,
            0.5,
            0.0,
            0.0,
        ))
        .await
        .unwrap();
    alice
        .write_all(&compressed_move_player_pos_frame(24.5, 100.0, 0.5, 0x01))
        .await
        .unwrap();
    let _ = read_skipping_until_id(&mut alice, &mut buf_a, 0x60).await;

    bob.write_all(&compressed_move_player_pos_frame(8.5, -60.0, 4.5, 0x01))
        .await
        .unwrap();
    sleep(Duration::from_millis(150)).await;

    alice
        .write_all(&compressed_command_frame("tp Bob"))
        .await
        .unwrap();
    let position = read_skipping_until_id(&mut alice, &mut buf_a, 0x49).await;
    let (teleport_id, x, y, z) = parse_player_position(&position);
    assert_ne!(teleport_id, 1);
    assert_eq!(
        (x, y, z),
        (8.5, -60.0, 4.5),
        "Alice rejoint la position publiée de Bob"
    );
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&feedback, b"commands.teleport.success.entity.single"),
        "retour entity.single"
    );
    assert!(contains_subslice(&feedback, b"Bob"));

    alice
        .write_all(&compressed_command_frame("tp Bob 0 80 0"))
        .await
        .unwrap();
    let position = read_skipping_until_id(&mut bob, &mut buf_b, 0x49).await;
    let (bob_teleport_id, bx, by, bz) = parse_player_position(&position);
    assert_ne!(
        bob_teleport_id, 1,
        "Bob reçoit un identifiant de téléportation distant"
    );
    assert_eq!(
        (bx, by, bz),
        (0.5, 80.0, 0.5),
        "Bob est amené à la position centrée"
    );
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&feedback, b"commands.teleport.success.location.single"),
        "retour location.single pour une cible distante vers des coordonnées"
    );
    assert!(contains_subslice(&feedback, b"Bob"));
}

async fn read_give_slot(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (i16, Option<(i32, i32)>) {
    let body = read_skipping_until_id(stream, buf, 0x14).await;
    let (_state_id, slot, stack) = read_container_set_slot(&body);
    (slot, stack)
}

#[tokio::test]
async fn give_command_distributes_items_over_tcp() {
    let addr = spawn_server_with_permission(4).await;
    let diamond = item_id_of_name("minecraft:diamond").unwrap();
    let ender_pearl = item_id_of_name("minecraft:ender_pearl").unwrap();

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_empty_world(&mut bob, &mut buf_b).await;

    alice
        .write_all(&compressed_command_frame("give Alice minecraft:diamond 5"))
        .await
        .unwrap();
    let (slot, stack) = read_give_slot(&mut alice, &mut buf_a).await;
    assert_eq!(slot, 36, "diamants en première case de la barre");
    assert_eq!(stack, Some((diamond, 5)));
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(contains_subslice(
        &feedback,
        b"commands.give.success.single"
    ));

    alice
        .write_all(&compressed_command_frame("give Alice diamond 70"))
        .await
        .unwrap();
    let (slot, stack) = read_give_slot(&mut alice, &mut buf_a).await;
    assert_eq!(slot, 36);
    assert_eq!(stack, Some((diamond, 64)), "la pile existante monte à 64");
    let (slot, stack) = read_give_slot(&mut alice, &mut buf_a).await;
    assert_eq!(slot, 37);
    assert_eq!(stack, Some((diamond, 11)), "le reste de 70 cumulé: 11");
    let _ = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;

    alice
        .write_all(&compressed_command_frame(
            "give Bob minecraft:ender_pearl 20",
        ))
        .await
        .unwrap();
    let (slot, stack) = read_give_slot(&mut bob, &mut buf_b).await;
    assert_eq!(slot, 36);
    assert_eq!(stack, Some((ender_pearl, 16)), "perles plafonnées à 16");
    let (slot, stack) = read_give_slot(&mut bob, &mut buf_b).await;
    assert_eq!(slot, 37);
    assert_eq!(stack, Some((ender_pearl, 4)));
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&feedback, b"commands.give.success.single"),
        "l'auteur reçoit son retour pour un don à autrui"
    );

    alice
        .write_all(&compressed_command_frame("give Alice ender_pearl 1601"))
        .await
        .unwrap();
    let feedback = read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    assert!(
        contains_subslice(&feedback, b"commands.give.failed.toomanyitems"),
        "au-delà du plafond 16x100 = 1600, l'échec est signalé"
    );
    while let Some((id, _)) =
        try_read_compressed_frame(&mut alice, &mut buf_a, Duration::from_millis(200)).await
    {
        assert_ne!(id, 0x14, "aucun paquet d'inventaire envoyé en cas d'échec");
    }
}

async fn next_diffused_block_update(client: &mut TcpStream, buf: &mut Vec<u8>) -> (BlockPos, i32) {
    let body = read_skipping_until_id(client, buf, 0x08).await;
    read_block_update(&body)
}

async fn next_diffused_pair(client: &mut TcpStream, buf: &mut Vec<u8>) -> Vec<(BlockPos, i32)> {
    let mut changes = Vec::new();
    while changes.len() < 2 {
        match read_one_compressed_frame(client, buf).await {
            (0x08, body) => changes.push(read_block_update(&body)),
            (0x56, body) => changes.extend(read_section_blocks_update(&body)),
            _ => {}
        }
    }
    changes.sort_by_key(|(pos, _)| pos.y);
    changes
}

fn read_section_blocks_update(body: &[u8]) -> Vec<(BlockPos, i32)> {
    let section = i64::from_be_bytes(body[..8].try_into().unwrap());
    let corner = BlockPos {
        x: (section >> 42) as i32 * 16,
        y: (section << 44 >> 44) as i32 * 16,
        z: (section << 22 >> 42) as i32 * 16,
    };
    let (count, used) = read_var_int(&body[8..]).unwrap().unwrap();
    let mut rest = &body[8 + used..];
    (0..count)
        .map(|_| {
            let (entry, used) = read_var_int(rest).unwrap().unwrap();
            rest = &rest[used..];
            let pos = corner.offset(entry >> 8 & 15, entry & 15, entry >> 4 & 15);
            (pos, entry >> 12)
        })
        .collect()
}

async fn assert_no_diffused_block_update(client: &mut TcpStream, buf: &mut Vec<u8>) {
    while let Some((id, _)) =
        try_read_compressed_frame(client, buf, Duration::from_millis(300)).await
    {
        assert!(![0x08, 0x56].contains(&id), "diffusion de bloc inattendue");
    }
}

async fn collect_world_chunks(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> std::collections::HashMap<(i32, i32), Vec<u8>> {
    let (login_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(login_id, 0x32);
    let (abilities_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(abilities_id, 0x41);
    consume_update_recipes(client, buf).await;
    let (commands_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(commands_id, 0x10);
    let (entity_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(entity_event_id, 0x22);
    consume_recipe_book(client, buf).await;
    let (position_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(position_id, 0x49);
    let (game_event_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(game_event_id, 0x27);
    let (set_time_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(set_time_id, 0x73);
    let (content_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(content_id, 0x12);
    let (center_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(center_id, 0x60);
    let (batch_start_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_start_id, 0x0C);
    let mut map = std::collections::HashMap::new();
    for _ in 0..289 {
        let (chunk_id, body) = read_one_compressed_frame(client, buf).await;
        assert_eq!(
            chunk_id, 0x2E,
            "aucune diffusion avant les chunks du tardif"
        );
        map.insert(chunk_coords(&body), body);
    }
    let (batch_finished_id, _) = read_one_compressed_frame(client, buf).await;
    assert_eq!(batch_finished_id, 0x0B);
    map
}

#[tokio::test]
async fn block_change_diffuses_only_effective_writes_over_tcp() {
    let (_addr, mut alice, mut buf_a, mut bob, _buf_b) = two_players_in_play().await;
    let dirt = item_id_of_name("minecraft:dirt").unwrap();

    let slot = compressed_set_creative_mode_slot_frame(36, dirt, 1);
    bob.write_all(&slot).await.unwrap();
    let carry = compressed_set_carried_item_frame(0);
    bob.write_all(&carry).await.unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let placed = BlockPos { x: 0, y: -60, z: 0 };

    let place = compressed_use_item_on_frame(ground, 1, 1);
    bob.write_all(&place).await.unwrap();
    let (pos, state) = next_diffused_block_update(&mut alice, &mut buf_a).await;
    assert_eq!(pos, placed, "Alice recoit la seule ecriture effective");
    assert_eq!(state, 10, "le dirt diffuse porte l'etat relu");
    assert_no_diffused_block_update(&mut alice, &mut buf_a).await;

    let dig = compressed_player_action_frame(0, placed, 1, 2);
    bob.write_all(&dig).await.unwrap();
    let (pos, state) = next_diffused_block_update(&mut alice, &mut buf_a).await;
    assert_eq!(pos, placed);
    assert_eq!(state, 0, "la casse diffuse l'air");

    let air = BlockPos { x: 0, y: -55, z: 0 };
    let dig_air = compressed_player_action_frame(0, air, 1, 3);
    bob.write_all(&dig_air).await.unwrap();
    assert_no_diffused_block_update(&mut alice, &mut buf_a).await;

    let water_bucket = item_id_of_name("minecraft:water_bucket").unwrap();
    let water = default_state_of_name("minecraft:water").unwrap();
    let bucket = compressed_set_creative_mode_slot_frame(36, water_bucket, 1);
    bob.write_all(&bucket).await.unwrap();
    let carry = compressed_set_carried_item_frame(0);
    bob.write_all(&carry).await.unwrap();
    let pour = compressed_use_item_frame(0, 4, 0.0, 90.0);
    bob.write_all(&pour).await.unwrap();
    let (pos, state) = next_diffused_block_update(&mut alice, &mut buf_a).await;
    assert_eq!(pos, placed, "le seau diffuse la source posee");
    assert_eq!(state, water);
}

#[tokio::test]
async fn door_lifecycle_diffuses_both_halves_over_tcp() {
    let (_addr, mut alice, mut buf_a, mut bob, _buf_b) = two_players_in_play().await;
    let door_item =
        block_item_of_state(default_state_of_name("minecraft:oak_door").unwrap()).unwrap();

    let slot = compressed_set_creative_mode_slot_frame(36, door_item, 1);
    bob.write_all(&slot).await.unwrap();
    let carry = compressed_set_carried_item_frame(0);
    bob.write_all(&carry).await.unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let lower = BlockPos { x: 0, y: -60, z: 0 };
    let upper = BlockPos { x: 0, y: -59, z: 0 };

    let place = compressed_use_item_on_frame(ground, 1, 1);
    bob.write_all(&place).await.unwrap();
    let halves = next_diffused_pair(&mut alice, &mut buf_a).await;
    assert_eq!([halves[0].0, halves[1].0], [lower, upper], "pose");
    assert_eq!(property_of(halves[0].1, "half"), Some("lower"));
    assert_eq!(property_of(halves[1].1, "half"), Some("upper"));

    let open = compressed_use_item_on_frame(lower, 1, 2);
    bob.write_all(&open).await.unwrap();
    let halves = next_diffused_pair(&mut alice, &mut buf_a).await;
    assert_eq!([halves[0].0, halves[1].0], [lower, upper], "ouverture");
    for (_, state) in halves {
        assert_eq!(property_of(state, "open"), Some("true"));
    }

    let break_top = compressed_player_action_frame(0, upper, 1, 3);
    bob.write_all(&break_top).await.unwrap();
    let halves = next_diffused_pair(&mut alice, &mut buf_a).await;
    assert_eq!(halves, [(lower, 0), (upper, 0)], "casse par le haut");
}

#[tokio::test]
async fn refused_actions_do_not_diffuse_over_tcp() {
    let (_addr, mut alice, mut buf_a, mut bob, _buf_b) = two_players_in_play().await;

    let grass = BlockPos { x: 0, y: -61, z: 0 };
    let noop = compressed_use_item_on_frame(grass, 1, 1);
    bob.write_all(&noop).await.unwrap();
    assert_no_diffused_block_update(&mut alice, &mut buf_a).await;

    let far = BlockPos {
        x: 40,
        y: -61,
        z: 0,
    };
    let dig_far = compressed_player_action_frame(0, far, 1, 2);
    bob.write_all(&dig_far).await.unwrap();
    assert_no_diffused_block_update(&mut alice, &mut buf_a).await;

    let dig = compressed_player_action_frame(0, grass, 1, 3);
    bob.write_all(&dig).await.unwrap();
    let (pos, state) = next_diffused_block_update(&mut alice, &mut buf_a).await;
    assert_eq!(pos, grass, "la casse effective est diffusee");
    assert_eq!(state, 0);
}

#[tokio::test]
async fn late_joiner_reads_live_state_over_tcp() {
    let addr = spawn_server().await;

    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    let bob_chunks = collect_world_chunks(&mut bob, &mut buf_b).await;
    expect_player_info_and_tab(&mut bob, &mut buf_b).await;

    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    let slot = compressed_set_creative_mode_slot_frame(36, dirt, 1);
    alice.write_all(&slot).await.unwrap();
    let carry = compressed_set_carried_item_frame(0);
    alice.write_all(&carry).await.unwrap();

    let ground = BlockPos { x: 0, y: -61, z: 0 };
    let placed = BlockPos { x: 0, y: -60, z: 0 };
    let place = compressed_use_item_on_frame(ground, 1, 1);
    alice.write_all(&place).await.unwrap();
    let (pos, state) = next_diffused_block_update(&mut bob, &mut buf_b).await;
    assert_eq!(pos, placed);
    assert_eq!(state, 10, "Bob voit la pose d'Alice");

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    let carol_chunks = collect_world_chunks(&mut carol, &mut buf_c).await;

    assert_ne!(
        carol_chunks[&(0, 0)],
        bob_chunks[&(0, 0)],
        "le chunk modifie reflete l'etat courant pour le tardif"
    );
    assert_eq!(
        carol_chunks[&(1, 0)],
        bob_chunks[&(1, 0)],
        "un chunk non modifie reste identique entre les deux joueurs"
    );
}

fn write_hashed(body: &mut Vec<u8>, stack: Option<(i32, i32)>) {
    match stack {
        None => body.push(0x00),
        Some((item, count)) => {
            body.push(0x01);
            write_var_int(item, body);
            write_var_int(count, body);
            write_var_int(0, body);
            write_var_int(0, body);
        }
    }
}

fn compressed_container_click_frame(
    container_id: i32,
    state_id: i32,
    slot: i16,
    button: i8,
    mode: i32,
    changed: &[(i16, Option<(i32, i32)>)],
    carried: Option<(i32, i32)>,
) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x12, &mut body);
    write_var_int(container_id, &mut body);
    write_var_int(state_id, &mut body);
    write_u16(slot as u16, &mut body);
    body.push(button as u8);
    write_var_int(mode, &mut body);
    write_var_int(changed.len() as i32, &mut body);
    for &(s, stack) in changed {
        write_u16(s as u16, &mut body);
        write_hashed(&mut body, stack);
    }
    write_hashed(&mut body, carried);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_container_close_frame(container_id: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x13, &mut body);
    write_var_int(container_id, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

fn compressed_malformed_container_click_frame() -> Vec<u8> {
    let mut body = Vec::new();
    write_var_int(0x12, &mut body);
    write_var_int(0, &mut body);
    write_var_int(0, &mut body);
    write_u16(0, &mut body);
    body.push(0x00);
    write_var_int(0, &mut body);
    write_var_int(200, &mut body);
    encode_compressed_frame(&body, CLIENT_THRESHOLD)
}

type ItemSpec = Option<(i32, i32)>;
type ContainerContent = (i32, i32, Vec<ItemSpec>, ItemSpec);

fn read_item_stack_nc(cursor: &mut &[u8]) -> ItemSpec {
    let (count, c) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[c..];
    if count <= 0 {
        return None;
    }
    let (item, c) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[c..];
    let (_added, c) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[c..];
    let (_removed, c) = read_var_int(cursor).unwrap().unwrap();
    *cursor = &cursor[c..];
    Some((item, count))
}

fn read_container_content(body: &[u8]) -> ContainerContent {
    let mut cursor = body;
    let (window, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let (state_id, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let (len, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let mut items = Vec::new();
    for _ in 0..len {
        items.push(read_item_stack_nc(&mut cursor));
    }
    let carried = read_item_stack_nc(&mut cursor);
    (window, state_id, items, carried)
}

async fn read_join_inventory_content(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (i32, Vec<ItemSpec>, ItemSpec) {
    loop {
        let (id, body) = read_one_compressed_frame(client, buf).await;
        if id == 0x12 {
            let (window, state_id, items, carried) = read_container_content(&body);
            assert_eq!(window, 0, "set_content de connexion sur la fenêtre 0");
            return (state_id, items, carried);
        }
    }
}

async fn consume_give_feedback(client: &mut TcpStream, buf: &mut Vec<u8>) {
    let _ = read_skipping_until_id(client, buf, 0x7C).await;
}

#[tokio::test]
async fn t1_join_inventory_content_is_fifty_empty_bytes() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;

    for want in [0x32, 0x41, 0x88, 0x10, 0x22, 0x4D, 0x4B, 0x49, 0x27, 0x73] {
        let (id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
        assert_eq!(id, want, "séquence de connexion");
    }

    let (content_id, content_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(content_id, 0x12, "set_content d'inventaire après set_time");
    let mut expected = vec![0x00, 0x01, 0x2e];
    expected.extend_from_slice(&[0u8; 47]);
    assert_eq!(
        content_body, expected,
        "fenêtre 0, state 1, 46 cases vides, curseur vide: 50 octets"
    );

    let (center_id, _) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(center_id, 0x60, "le centre de cache suit le set_content");
}

async fn survival_player_with_dirt(name: &str) -> (TcpStream, Vec<u8>, i32) {
    let addr = spawn_server_with_permission(4).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, name).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_command_frame("gamemode survival"))
        .await
        .unwrap();
    let _ = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    client
        .write_all(&compressed_command_frame(&format!(
            "give {name} minecraft:dirt 10"
        )))
        .await
        .unwrap();
    let (slot, stack) = read_give_slot(&mut client, &mut buf).await;
    assert_eq!(slot, 36, "la terre arrive en première case de la barre");
    assert_eq!(stack, Some((dirt, 10)));
    consume_give_feedback(&mut client, &mut buf).await;
    (client, buf, dirt)
}

#[tokio::test]
async fn t2_correct_prediction_yields_no_correction() {
    let (mut client, mut buf, dirt) = survival_player_with_dirt("Alice").await;
    client
        .write_all(&compressed_container_click_frame(
            0,
            2,
            36,
            0,
            0,
            &[(36, None)],
            Some((dirt, 10)),
        ))
        .await
        .unwrap();
    let quiet = try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(
        quiet.is_none(),
        "prédiction exacte: aucune trame correctrice"
    );
}

#[tokio::test]
async fn t3_misprediction_sends_slot_and_cursor_corrections() {
    let (mut client, mut buf, dirt) = survival_player_with_dirt("Alice").await;
    client
        .write_all(&compressed_container_click_frame(0, 2, 36, 0, 0, &[], None))
        .await
        .unwrap();

    let (slot_id, slot_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(slot_id, 0x14, "la case mal prédite est corrigée");
    let (_state, slot, stack) = read_container_set_slot(&slot_body);
    assert_eq!(slot, 36);
    assert_eq!(stack, None, "la case 36 est désormais vide");

    let (cursor_id, cursor_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(cursor_id, 0x62, "le curseur mal prédit est corrigé");
    assert_eq!(read_item_stack_nc(&mut &cursor_body[..]), Some((dirt, 10)));
}

#[tokio::test]
async fn t4_state_mismatch_resyncs_full_window() {
    let (mut client, mut buf, dirt) = survival_player_with_dirt("Alice").await;
    client
        .write_all(&compressed_container_click_frame(
            0,
            99,
            36,
            0,
            0,
            &[],
            None,
        ))
        .await
        .unwrap();

    let (id, body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(id, 0x12, "state périmé: resynchronisation par set_content");
    let (window, state_id, items, carried) = read_container_content(&body);
    assert_eq!(window, 0);
    assert_eq!(state_id, 3, "state tiré après join(1) et give(2)");
    assert!(items.iter().all(Option::is_none), "fenêtre vidée");
    assert_eq!(carried, Some((dirt, 10)), "la terre est passée au curseur");
}

#[tokio::test]
async fn t5_foreign_container_is_silent() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_container_click_frame(5, 1, 36, 0, 0, &[], None))
        .await
        .unwrap();
    let quiet = try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(quiet.is_none(), "fenêtre non nulle: aucune réponse");
}

#[tokio::test]
async fn t6_slot_past_window_is_silent() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_container_click_frame(0, 1, 46, 0, 0, &[], None))
        .await
        .unwrap();
    let quiet = try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(quiet.is_none(), "case hors fenêtre: aucune réponse");
}

#[tokio::test]
async fn t7_creative_clone_fills_cursor() {
    let addr = spawn_server_with_permission(4).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, "Alice").await;
    consume_empty_world(&mut client, &mut buf).await;

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    client
        .write_all(&compressed_command_frame("give Alice minecraft:dirt 3"))
        .await
        .unwrap();
    let (slot, _) = read_give_slot(&mut client, &mut buf).await;
    assert_eq!(slot, 36);
    consume_give_feedback(&mut client, &mut buf).await;

    client
        .write_all(&compressed_container_click_frame(0, 2, 36, 0, 3, &[], None))
        .await
        .unwrap();
    let (cursor_id, cursor_body) = read_one_compressed_frame(&mut client, &mut buf).await;
    assert_eq!(cursor_id, 0x62, "CLONE en créatif remplit le curseur");
    assert_eq!(
        read_item_stack_nc(&mut &cursor_body[..]),
        Some((dirt, 64)),
        "le curseur reçoit une pile pleine"
    );
}

#[tokio::test]
async fn t8_malformed_click_disconnects() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_malformed_container_click_frame())
        .await
        .unwrap();
    expect_clean_eof(&mut client).await;
}

#[tokio::test]
async fn t9_reconnection_resets_state_to_one() {
    let addr = spawn_server().await;

    let mut first = TcpStream::connect(addr).await.unwrap();
    let mut buf_first = Vec::new();
    drive_to_play_named(&mut first, &mut buf_first, "Alice").await;
    let (state_first, _, _) = read_join_inventory_content(&mut first, &mut buf_first).await;
    assert_eq!(state_first, 1, "première session: set_content en state 1");
    drop(first);

    let mut second = TcpStream::connect(addr).await.unwrap();
    let mut buf_second = Vec::new();
    drive_to_play_named(&mut second, &mut buf_second, "Bob").await;
    let (state_second, _, _) = read_join_inventory_content(&mut second, &mut buf_second).await;
    assert_eq!(state_second, 1, "chaque nouvelle session repart en state 1");
}

#[tokio::test]
async fn t10_close_empty_window_is_silent() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    client
        .write_all(&compressed_container_close_frame(0))
        .await
        .unwrap();
    let quiet = try_read_compressed_frame(&mut client, &mut buf, Duration::from_millis(300)).await;
    assert!(
        quiet.is_none(),
        "fermeture d'une fenêtre vide: aucune trame"
    );
}

fn shortcut_pos() -> BlockPos {
    BlockPos { x: 0, y: 0, z: 0 }
}

async fn expect_silence(client: &mut TcpStream, buf: &mut Vec<u8>, label: &str) {
    let quiet = try_read_compressed_frame(client, buf, Duration::from_millis(200)).await;
    assert!(quiet.is_none(), "{label}");
}

const ITEM_ENTITY_FRAMES: [i32; 8] = [0x00, 0x01, 0x23, 0x36, 0x37, 0x4E, 0x65, 0x67];

async fn expect_only_ground_items(client: &mut TcpStream, buf: &mut Vec<u8>, label: &str) {
    expect_only_ground_items_or(&[], client, buf, label).await;
}

async fn expect_only_ground_items_or(
    others: &[i32],
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
    label: &str,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match try_read_compressed_frame(client, buf, left).await {
            Some((id, _)) => assert!(
                ITEM_ENTITY_FRAMES.contains(&id) || others.contains(&id),
                "{label}: {id:#04x}"
            ),
            None => return,
        }
    }
}

async fn read_set_slot(
    client: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> (i32, i16, Option<(i32, i32)>) {
    let (id, body) = read_one_compressed_frame(client, buf).await;
    assert_eq!(id, 0x14, "container_set_slot attendu");
    read_container_set_slot(&body)
}

#[tokio::test]
async fn t11_keyboard_drops_fall_to_the_ground_and_empty_the_selection() {
    let (mut client, mut buf, dirt) = survival_player_with_dirt("Alice").await;

    client
        .write_all(&compressed_player_action_frame(5, shortcut_pos(), 1, 0))
        .await
        .unwrap();
    let single = next_ground_item(&mut client, &mut buf).await;
    assert_eq!(single.stack, Some((dirt, 1)));
    expect_only_ground_items(&mut client, &mut buf, "Q sans trame de menu").await;

    client
        .write_all(&compressed_player_action_frame(4, shortcut_pos(), 1, 0))
        .await
        .unwrap();
    let rest = next_ground_item(&mut client, &mut buf).await;
    assert_eq!(rest.stack, Some((dirt, 9)));
    expect_only_ground_items(&mut client, &mut buf, "Ctrl+Q sans trame de menu").await;

    client
        .write_all(&compressed_container_click_frame(
            0,
            99,
            36,
            0,
            0,
            &[],
            None,
        ))
        .await
        .unwrap();
    let body = read_skipping_until_id(&mut client, &mut buf, 0x12).await;
    let (window, state_id, items, carried) = read_container_content(&body);
    assert_eq!(window, 0);
    assert_eq!(state_id, 3, "state tiré après join(1) et give(2)");
    assert!(
        items.iter().all(Option::is_none),
        "inventaire vidé par les jets"
    );
    assert_eq!(carried, None);
}

#[tokio::test]
async fn t12_offhand_swap_orders_and_states() {
    let addr = spawn_server().await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    let stone = item_id_of_name("minecraft:stone").unwrap();

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, dirt, 10))
        .await
        .unwrap();
    client
        .write_all(&compressed_player_action_frame(7, shortcut_pos(), 1, 0))
        .await
        .unwrap();
    assert_eq!(read_set_slot(&mut client, &mut buf).await, (2, 36, None));
    assert_eq!(
        read_set_slot(&mut client, &mut buf).await,
        (3, 45, Some((dirt, 10)))
    );

    client
        .write_all(&compressed_container_click_frame(0, 3, 10, 0, 0, &[], None))
        .await
        .unwrap();
    expect_silence(&mut client, &mut buf, "clic bien prédit muet").await;

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, dirt, 10))
        .await
        .unwrap();
    client
        .write_all(&compressed_player_action_frame(7, shortcut_pos(), 1, 0))
        .await
        .unwrap();
    expect_silence(&mut client, &mut buf, "contenus identiques: aucun échange").await;

    client
        .write_all(&compressed_set_creative_mode_slot_frame(36, stone, 5))
        .await
        .unwrap();
    client
        .write_all(&compressed_player_action_frame(7, shortcut_pos(), 0, -1))
        .await
        .unwrap();
    assert_eq!(
        read_set_slot(&mut client, &mut buf).await,
        (4, 36, Some((dirt, 10)))
    );
    assert_eq!(
        read_set_slot(&mut client, &mut buf).await,
        (5, 45, Some((stone, 5)))
    );
    expect_silence(
        &mut client,
        &mut buf,
        "séquence négative: connexion ouverte",
    )
    .await;
}

#[tokio::test]
async fn t13_neighbour_actions_and_spectator_are_silent() {
    let addr = spawn_server_with_permission(4).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, "Alice").await;
    consume_empty_world(&mut client, &mut buf).await;

    for action in [6, 8] {
        client
            .write_all(&compressed_player_action_frame(
                action,
                shortcut_pos(),
                1,
                0,
            ))
            .await
            .unwrap();
    }
    expect_silence(&mut client, &mut buf, "actions voisines muettes").await;

    client
        .write_all(&compressed_command_frame("gamemode spectator"))
        .await
        .unwrap();
    let _ = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    for action in [4, 5, 7] {
        client
            .write_all(&compressed_player_action_frame(
                action,
                shortcut_pos(),
                1,
                0,
            ))
            .await
            .unwrap();
    }
    expect_silence(&mut client, &mut buf, "spectateur: raccourcis muets").await;

    client
        .write_all(&compressed_command_frame("gamemode survival"))
        .await
        .unwrap();
    let _ = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    client
        .write_all(&compressed_container_click_frame(0, 1, 10, 0, 0, &[], None))
        .await
        .unwrap();
    expect_silence(
        &mut client,
        &mut buf,
        "retour survie: clic bien prédit muet",
    )
    .await;
}

#[tokio::test]
async fn t14_creative_slot_writes_and_rejections() {
    let addr = spawn_server_with_permission(4).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play_named(&mut client, &mut buf, "Alice").await;
    consume_empty_world(&mut client, &mut buf).await;

    let dirt = item_id_of_name("minecraft:dirt").unwrap();
    let stone = item_id_of_name("minecraft:stone").unwrap();
    let helmet = item_id_of_name("minecraft:diamond_helmet").unwrap();
    let pearl = item_id_of_name("minecraft:ender_pearl").unwrap();

    for frame in [
        compressed_set_creative_mode_slot_frame(1, dirt, 1),
        compressed_set_creative_mode_slot_frame(5, helmet, 1),
        compressed_set_creative_mode_slot_frame(37, pearl, 16),
        compressed_set_creative_mode_slot_frame(45, stone, 64),
        compressed_set_creative_mode_slot_frame(0, stone, 1),
        compressed_set_creative_mode_slot_frame(46, stone, 1),
        compressed_set_creative_mode_slot_frame(37, pearl, 17),
        compressed_set_creative_mode_slot_frame(-1, stone, 64),
    ] {
        client.write_all(&frame).await.unwrap();
    }
    assert_eq!(
        read_skipping_until_id(&mut client, &mut buf, 0x14).await,
        [0, 2, 0, 0, 0],
        "la case résultat suit l'écriture dans la grille"
    );
    client
        .write_all(&compressed_container_click_frame(0, 2, 20, 0, 0, &[], None))
        .await
        .unwrap();
    let thrown = next_ground_item(&mut client, &mut buf).await;
    assert_eq!(thrown.stack, Some((stone, 64)), "case -1 jetée au sol");
    expect_only_ground_items_or(
        &[SOUND],
        &mut client,
        &mut buf,
        "cases créatives et clic prédit sans trame de menu",
    )
    .await;

    client
        .write_all(&compressed_container_click_frame(
            0,
            99,
            20,
            0,
            0,
            &[],
            None,
        ))
        .await
        .unwrap();
    let body = read_skipping_until_id(&mut client, &mut buf, 0x12).await;
    let (window, state_id, items, carried) = read_container_content(&body);
    assert_eq!(window, 0);
    assert_eq!(state_id, 3);
    assert_eq!(items[1], Some((dirt, 1)));
    assert_eq!(items[5], Some((helmet, 1)));
    assert_eq!(items[37], Some((pearl, 16)), "pile invalide 17 ignorée");
    assert_eq!(items[45], Some((stone, 64)));
    assert_eq!(
        items.iter().filter(|cell| cell.is_some()).count(),
        4,
        "seules les quatre cases valides sont écrites"
    );
    assert_eq!(carried, None);

    client
        .write_all(&compressed_command_frame("gamemode survival"))
        .await
        .unwrap();
    let _ = read_skipping_until_id(&mut client, &mut buf, 0x7C).await;
    client
        .write_all(&compressed_set_creative_mode_slot_frame(9, stone, 1))
        .await
        .unwrap();
    expect_only_ground_items(&mut client, &mut buf, "hors créatif: case créative muette").await;

    client
        .write_all(&compressed_container_click_frame(
            0,
            99,
            20,
            0,
            0,
            &[],
            None,
        ))
        .await
        .unwrap();
    let body = read_skipping_until_id(&mut client, &mut buf, 0x12).await;
    let (_window, state_id, items, carried) = read_container_content(&body);
    assert_eq!(state_id, 4);
    assert_eq!(items[1], Some((dirt, 1)));
    assert_eq!(items[5], Some((helmet, 1)));
    assert_eq!(items[37], Some((pearl, 16)));
    assert_eq!(items[45], Some((stone, 64)));
    assert_eq!(items.iter().filter(|cell| cell.is_some()).count(), 4);
    assert_eq!(carried, None);
}

fn block_entity_list(body: &[u8]) -> &[u8] {
    let mut cursor = &body[8..];
    let (heightmaps, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    for _ in 0..heightmaps {
        let (_type, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let (longs, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c + longs as usize * 8..];
    }
    let (data_len, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c + data_len as usize..];
    let count = cursor[0] as usize;
    &cursor[..1 + count * 5]
}

async fn next_frame_except_keep_alive(stream: &mut TcpStream, buf: &mut Vec<u8>) -> (i32, Vec<u8>) {
    loop {
        let (id, body) = read_one_compressed_frame(stream, buf).await;
        if id != 0x2D {
            return (id, body);
        }
    }
}

async fn start_stored_server(
    store: &Arc<ChunkStore>,
) -> (
    SocketAddr,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server_store = Arc::clone(store);
    let handle = tokio::spawn(async move {
        let _ = run_with_registry(
            listener,
            KeepAliveConfig::default(),
            server_store,
            creative_registry(4),
            async move {
                let _ = stopped.await;
            },
        )
        .await;
    });
    (addr, stop, handle)
}

fn loaded_origin_chunk(store: &ChunkStore) -> verdigris_protocol::ChunkColumn {
    match store.load_chunk(0, 0) {
        LoadOutcome::Loaded(column) => column,
        LoadOutcome::Absent => panic!("chunk absent"),
        LoadOutcome::Rejected => panic!("chunk rejeté"),
    }
}

const CHEST_BREAK_TIME_BY_HAND: Duration = Duration::from_millis(3750);

#[tokio::test]
async fn containers_reach_late_joiners_until_broken_in_survival_over_tcp() {
    let addr = spawn_server_with_permission(4).await;
    let mut alice = TcpStream::connect(addr).await.unwrap();
    let mut buf_a = Vec::new();
    drive_to_play_named(&mut alice, &mut buf_a, "Alice").await;
    consume_empty_world(&mut alice, &mut buf_a).await;
    let mut bob = TcpStream::connect(addr).await.unwrap();
    let mut buf_b = Vec::new();
    drive_to_play_named(&mut bob, &mut buf_b, "Bob").await;
    consume_empty_world(&mut bob, &mut buf_b).await;

    for command in [
        "gamemode survival",
        "give Alice minecraft:chest 1",
        "give Alice minecraft:barrel 1",
        "give Alice minecraft:crafting_table 1",
    ] {
        alice
            .write_all(&compressed_command_frame(command))
            .await
            .unwrap();
        read_skipping_until_id(&mut alice, &mut buf_a, 0x7C).await;
    }

    for (slot, x, placed_state) in [(0, 2, 5544), (1, 3, 24100), (2, 4, 6866)] {
        let ground = BlockPos { x, y: -61, z: 0 };
        let placed = BlockPos { x, y: -60, z: 0 };
        alice
            .write_all(&compressed_set_carried_item_frame(slot))
            .await
            .unwrap();
        alice
            .write_all(&compressed_use_item_on_frame(ground, 1, slot as i32 + 1))
            .await
            .unwrap();
        assert_eq!(
            next_diffused_block_update(&mut alice, &mut buf_a).await,
            (ground, 9)
        );
        assert_eq!(
            next_diffused_block_update(&mut alice, &mut buf_a).await,
            (placed, placed_state)
        );
        read_skipping_until_id(&mut alice, &mut buf_a, 0x04).await;
        assert_eq!(
            next_diffused_block_update(&mut bob, &mut buf_b).await,
            (placed, placed_state)
        );
    }

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    let chunks = collect_world_chunks(&mut carol, &mut buf_c).await;
    assert_eq!(
        block_entity_list(&chunks[&(0, 0)]),
        [
            0x02, 0x20, 0xff, 0xc4, 0x01, 0x00, 0x30, 0xff, 0xc4, 0x1a, 0x00
        ]
    );
    assert_eq!(block_entity_list(&chunks[&(1, 0)]), [0x00]);
    assert_eq!(block_entity_list(&chunks[&(-1, 0)]), [0x00]);

    let chest = BlockPos { x: 2, y: -60, z: 0 };
    alice
        .write_all(&compressed_move_player_pos_frame(0.5, -60.0, 0.5, 1))
        .await
        .unwrap();
    alice
        .write_all(&compressed_player_action_frame(0, chest, 1, 4))
        .await
        .unwrap();
    read_skipping_until_id(&mut alice, &mut buf_a, 0x04).await;
    sleep(CHEST_BREAK_TIME_BY_HAND).await;
    alice
        .write_all(&compressed_player_action_frame(3, chest, 1, 5))
        .await
        .unwrap();
    assert_eq!(
        next_diffused_block_update(&mut alice, &mut buf_a).await,
        (chest, 0)
    );
    read_skipping_until_id(&mut alice, &mut buf_a, 0x04).await;
    assert_eq!(
        next_diffused_block_update(&mut bob, &mut buf_b).await,
        (chest, 0)
    );

    let mut dave = TcpStream::connect(addr).await.unwrap();
    let mut buf_d = Vec::new();
    drive_to_play_named(&mut dave, &mut buf_d, "Dave").await;
    let chunks = collect_world_chunks(&mut dave, &mut buf_d).await;
    assert_eq!(
        block_entity_list(&chunks[&(0, 0)]),
        [0x01, 0x30, 0xff, 0xc4, 0x1a, 0x00]
    );
}

#[tokio::test]
async fn filled_container_survives_restart_and_scatters_when_broken_over_tcp() {
    let base = unique_world_dir();
    let store = Arc::new(ChunkStore::new(&base));
    let chest_item = item_id_of_name("minecraft:chest").unwrap();
    let ground = BlockPos { x: 2, y: -61, z: 0 };
    let chest = BlockPos { x: 2, y: -60, z: 0 };
    let rel = (-60 - WORLD_MIN_Y) as usize;

    let (addr, stop, handle) = start_stored_server(&store).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    consume_empty_world(&mut client, &mut buf).await;
    for frame in [
        compressed_set_creative_mode_slot_frame(36, chest_item, 1),
        compressed_set_carried_item_frame(0),
        compressed_use_item_on_frame(ground, 1, 1),
    ] {
        client.write_all(&frame).await.unwrap();
    }
    read_skipping_until_id(&mut client, &mut buf, 0x04).await;
    stop.send(()).unwrap();
    handle.await.unwrap();

    let mut column = loaded_origin_chunk(&store);
    assert_eq!(column.state_at(2, rel, 0), 5544);
    assert_eq!(column.block_entities().count(), 1);
    let entity = column.block_entity(2, -60, 0).unwrap();
    assert_eq!(entity.kind(), 1);
    assert_eq!(entity.non_empty_slots().count(), 0);
    let stone = ItemStack::new(1, 64);
    let sword = ItemStack::new(item_id_of_name("minecraft:diamond_sword").unwrap(), 1);
    assert!(column.set_block_entity_slot(2, -60, 0, 0, stone));
    assert!(column.set_block_entity_slot(2, -60, 0, 26, sword));
    store.save_chunk(0, 0, &column).unwrap();
    assert_eq!(loaded_origin_chunk(&store), column);

    let (addr, stop, handle) = start_stored_server(&store).await;
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut buf = Vec::new();
    drive_to_play(&mut client, &mut buf).await;
    let chunks = collect_world_chunks(&mut client, &mut buf).await;
    expect_player_info_and_tab(&mut client, &mut buf).await;
    assert_eq!(
        block_entity_list(&chunks[&(0, 0)]),
        [0x01, 0x20, 0xff, 0xc4, 0x01, 0x00]
    );
    client
        .write_all(&compressed_player_action_frame(0, chest, 1, 1))
        .await
        .unwrap();
    let (id, body) = next_frame_except_keep_alive(&mut client, &mut buf).await;
    assert_eq!(id, 0x08);
    assert_eq!(read_block_update(&body), (chest, 0));
    let (id, _) = next_frame_except_keep_alive(&mut client, &mut buf).await;
    assert_eq!(id, 0x04);
    let mut fallen = std::collections::BTreeMap::new();
    while fallen.values().sum::<i32>() < 65 {
        let (item, count) = next_ground_item(&mut client, &mut buf).await.stack.unwrap();
        *fallen.entry(item).or_insert(0) += count;
    }
    let sword = item_id_of_name("minecraft:diamond_sword").unwrap();
    assert_eq!(
        fallen,
        std::collections::BTreeMap::from([(1, 64), (sword, 1)])
    );
    stop.send(()).unwrap();
    handle.await.unwrap();

    let column = loaded_origin_chunk(&store);
    assert_eq!(column.state_at(2, rel, 0), 0);
    assert_eq!(column.block_entities().count(), 0);

    let _ = std::fs::remove_dir_all(&base);
}

async fn next_slot_change(client: &mut TcpStream, buf: &mut Vec<u8>) -> (i32, i16, ItemSpec) {
    let body = read_skipping_until_id(client, buf, 0x14).await;
    let mut cursor = body.as_slice();
    let (window, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let (_state, c) = read_var_int(cursor).unwrap().unwrap();
    cursor = &cursor[c..];
    let slot = i16::from_be_bytes([cursor[0], cursor[1]]);
    cursor = &cursor[2..];
    (window, slot, read_item_stack_nc(&mut cursor))
}

#[tokio::test]
async fn shared_chest_syncs_viewers_and_closes_when_broken_over_tcp() {
    let (_addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;
    let chest_item = item_id_of_name("minecraft:chest").unwrap();
    let chest = BlockPos { x: 2, y: -60, z: 0 };
    for frame in [
        compressed_set_creative_mode_slot_frame(36, chest_item, 1),
        compressed_set_creative_mode_slot_frame(37, 1, 64),
        compressed_set_carried_item_frame(0),
        compressed_use_item_on_frame(BlockPos { x: 2, y: -61, z: 0 }, 1, 1),
    ] {
        alice.write_all(&frame).await.unwrap();
    }
    read_skipping_until_id(&mut alice, &mut buf_a, 0x04).await;
    next_diffused_block_update(&mut bob, &mut buf_b).await;

    for (client, buf, sequence) in [(&mut alice, &mut buf_a, 2), (&mut bob, &mut buf_b, 1)] {
        client
            .write_all(&compressed_use_item_on_frame(chest, 1, sequence))
            .await
            .unwrap();
        let screen = read_skipping_until_id(client, buf, 0x3C).await;
        assert_eq!(screen[..2], [1, 2], "fenêtre 1, generic_9x3");
        assert!(contains_subslice(&screen, b"container.chest"));
        let (id, body) = read_one_compressed_frame(client, buf).await;
        assert_eq!(id, 0x12, "le contenu suit l'écran");
        let (window, state_id, items, carried) = read_container_content(&body);
        assert_eq!((window, state_id, items.len()), (1, 1, 63));
        assert_eq!(carried, None);
        read_skipping_until_id(client, buf, 0x04).await;
    }

    alice
        .write_all(&compressed_container_click_frame(
            1,
            1,
            55,
            0,
            1,
            &[(0, Some((1, 64))), (55, None)],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        next_slot_change(&mut bob, &mut buf_b).await,
        (1, 0, Some((1, 64)))
    );

    bob.write_all(&compressed_container_click_frame(
        1,
        2,
        0,
        0,
        1,
        &[(0, None), (62, Some((1, 64)))],
        None,
    ))
    .await
    .unwrap();
    assert_eq!(
        next_slot_change(&mut alice, &mut buf_a).await,
        (1, 0, None),
        "Alice ne reçoit que le retrait de Bob"
    );

    alice
        .write_all(&compressed_player_action_frame(0, chest, 1, 3))
        .await
        .unwrap();
    for (client, buf) in [(&mut alice, &mut buf_a), (&mut bob, &mut buf_b)] {
        let body = read_skipping_until_id(client, buf, 0x11).await;
        assert_eq!(body, [1], "la fenêtre du coffre cassé se ferme");
    }
}

struct GroundItem {
    entity_id: i32,
    pos: [f64; 3],
    stack: ItemSpec,
}

async fn next_ground_item(client: &mut TcpStream, buf: &mut Vec<u8>) -> GroundItem {
    let (entity_id, rest) = loop {
        let body = read_skipping_until_id(client, buf, 0x01).await;
        let (entity_id, used) = read_var_int(&body).unwrap().unwrap();
        if body[used + 16] == 72 {
            break (entity_id, body[used + 16..].to_vec());
        }
    };
    let pos = std::array::from_fn(|axis| {
        f64::from_be_bytes(rest[1 + axis * 8..9 + axis * 8].try_into().unwrap())
    });
    let (id, data) = read_one_compressed_frame(client, buf).await;
    assert_eq!(id, 0x65, "les données suivent l'apparition");
    let (described, used) = read_var_int(&data).unwrap().unwrap();
    assert_eq!(described, entity_id);
    assert_eq!(data[used..used + 2], [0x08, 0x07]);
    let mut cursor = &data[used + 2..];
    let stack = read_item_stack_nc(&mut cursor);
    assert_eq!(cursor, [0xFF]);
    assert_eq!(read_one_compressed_frame(client, buf).await.0, 0x00);
    GroundItem {
        entity_id,
        pos,
        stack,
    }
}

async fn resting_place(client: &mut TcpStream, buf: &mut Vec<u8>, entity_id: i32) -> [f64; 3] {
    loop {
        let body = read_skipping_until_id(client, buf, 0x23).await;
        let (id, used) = read_var_int(&body).unwrap().unwrap();
        if id == entity_id && body.last() == Some(&1) {
            return std::array::from_fn(|axis| {
                f64::from_be_bytes(
                    body[used + 1 + axis * 8..used + 9 + axis * 8]
                        .try_into()
                        .unwrap(),
                )
            });
        }
    }
}

#[tokio::test]
async fn thrown_item_is_seen_by_all_then_picked_up_over_tcp() {
    let (addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;
    for frame in [
        compressed_set_creative_mode_slot_frame(36, 1, 5),
        compressed_set_carried_item_frame(0),
        compressed_player_action_frame(5, BlockPos { x: 0, y: 0, z: 0 }, 0, 0),
    ] {
        alice.write_all(&frame).await.unwrap();
    }
    let thrown = next_ground_item(&mut alice, &mut buf_a).await;
    assert_eq!(thrown.stack, Some((1, 1)));
    assert!((thrown.pos[1] - (-60.0 + 1.62 - 0.3)).abs() < 1e-9);
    let seen = next_ground_item(&mut bob, &mut buf_b).await;
    assert_eq!((seen.entity_id, seen.pos), (thrown.entity_id, thrown.pos));

    let landed = resting_place(&mut alice, &mut buf_a, thrown.entity_id).await;
    assert_eq!(landed[1], -60.0, "posé exactement sur le sol");
    assert!((2.5..5.5).contains(&landed[2]), "{landed:?}");
    assert_eq!(
        resting_place(&mut bob, &mut buf_b, thrown.entity_id).await,
        landed
    );

    let mut carol = TcpStream::connect(addr).await.unwrap();
    let mut buf_c = Vec::new();
    drive_to_play_named(&mut carol, &mut buf_c, "Carol").await;
    let late = next_ground_item(&mut carol, &mut buf_c).await;
    assert_eq!(late.pos[1], landed[1]);
    assert!(late.pos[2] >= landed[2], "l'objet a glissé vers l'avant");
    assert_eq!(
        late.entity_id, thrown.entity_id,
        "un nouveau venu voit l'objet"
    );

    alice
        .write_all(&compressed_move_player_pos_frame(0.5, -60.0, landed[2], 1))
        .await
        .unwrap();
    let take = read_skipping_until_id(&mut alice, &mut buf_a, 0x7F).await;
    let (taken, used) = read_var_int(&take).unwrap().unwrap();
    assert_eq!(taken, thrown.entity_id);
    assert_eq!(take.last(), Some(&1), "une unité ramassée");
    let collector = read_var_int(&take[used..]).unwrap().unwrap().0;
    assert_ne!(collector, taken);
    let (id, slot) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!(id, 0x14, "la case suit le ramassage");
    assert_eq!(read_container_set_slot(&slot).1, 36);
    assert_eq!(read_container_set_slot(&slot).2, Some((1, 5)));
    let (id, removed) = read_one_compressed_frame(&mut alice, &mut buf_a).await;
    assert_eq!((id, parse_remove_entities(&removed)), (0x4E, vec![taken]));

    assert_eq!(
        read_skipping_until_id(&mut bob, &mut buf_b, 0x7F).await,
        take
    );
    let removed = read_skipping_until_id(&mut bob, &mut buf_b, 0x4E).await;
    assert_eq!(parse_remove_entities(&removed), vec![taken]);
}

#[tokio::test]
async fn broken_chest_scatters_its_content_over_tcp() {
    let (_addr, mut alice, mut buf_a, mut bob, mut buf_b) = two_players_in_play().await;
    let chest_item = item_id_of_name("minecraft:chest").unwrap();
    let chest = BlockPos { x: 3, y: -60, z: 3 };
    for frame in [
        compressed_set_creative_mode_slot_frame(36, chest_item, 1),
        compressed_set_creative_mode_slot_frame(37, 1, 64),
        compressed_set_carried_item_frame(0),
        compressed_use_item_on_frame(BlockPos { x: 3, y: -61, z: 3 }, 1, 1),
        compressed_use_item_on_frame(chest, 1, 2),
        compressed_container_click_frame(1, 1, 55, 0, 1, &[(0, Some((1, 64))), (55, None)], None),
        compressed_player_action_frame(0, chest, 1, 3),
    ] {
        alice.write_all(&frame).await.unwrap();
    }
    for (client, buf) in [(&mut alice, &mut buf_a), (&mut bob, &mut buf_b)] {
        let mut total = 0;
        while total < 64 {
            let item = next_ground_item(client, buf).await;
            let (id, count) = item.stack.unwrap();
            assert_eq!(id, 1);
            assert!((3.1..3.9).contains(&item.pos[0]) && (3.1..3.9).contains(&item.pos[2]));
            total += count;
        }
        assert_eq!(total, 64, "rien ne se perd ni ne se duplique");
    }
}
