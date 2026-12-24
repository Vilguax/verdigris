use serde_json::{Value, json};
use verdigris_protocol::offline_uuid;

use super::bench::Bench;
use crate::access::{BANNED_IPS_FILE, BANNED_PLAYERS_FILE};
use crate::core_link::CoreRequest;
use crate::server_config::{OPS_FILE, PROPERTIES_FILE, WHITELIST_FILE};

const NOBODY: &str = "No player was found";
const DEFAULT_REASON: &str = "Banned by an operator.";

async fn expelled(bench: &mut Bench, name: &str) -> Option<Value> {
    let mut lines = bench.heard(name).await.into_iter();
    lines
        .find(|line| line[0] == "disconnect")
        .map(|line| line[1].clone())
}

fn keyed(key: &str) -> Option<Value> {
    Some(json!({"translate": key}))
}

#[tokio::test]
async fn names_resolve_to_connected_then_cached_then_offline_players() {
    let prepare = |registry: crate::registry::PlayerRegistry, access| {
        registry.with_op_level(3).with_access(access)
    };
    let mut bench = Bench::with(&[], prepare).await;
    bench.enter("Verdi").await;
    bench.registry.remember(77, "Ancien");
    bench
        .answers(&[
            ("op verdi", "Made Verdi a server operator"),
            (
                "op Verdi",
                "Nothing changed. The player is already an operator",
            ),
            ("whitelist add ANCIEN", "Added Ancien to the whitelist"),
            ("whitelist add Absent", "Added absent to the whitelist"),
            (
                "whitelist add nom-libre",
                "Added nom-libre to the whitelist",
            ),
            (
                "whitelist remove NOM-LIBRE",
                "Removed nom-libre from the whitelist",
            ),
            ("whitelist add @a[name=Personne]", NOBODY),
        ])
        .await;
    assert!(bench.file(OPS_FILE).contains("\"level\": 3"));
    let access = bench.registry.access().unwrap();
    assert!(access.listed(77, false));
    assert!(access.listed(offline_uuid("absent"), false));
    assert!(!access.listed(offline_uuid("Absent"), false));
    bench
        .answers(&[
            (
                "whitelist remove absent",
                "Removed absent from the whitelist",
            ),
            ("whitelist remove absent", "Player is not whitelisted"),
            (
                "whitelist list",
                "There are 1 whitelisted player(s): Ancien",
            ),
            ("deop VERDI", "Made Verdi no longer a server operator"),
            (
                "deop Verdi",
                "Nothing changed. The player is not an operator",
            ),
        ])
        .await;
}

#[tokio::test]
async fn an_address_ban_expels_everyone_behind_it() {
    let mut bench = Bench::open(&[]).await;
    for (name, address) in [
        ("Un", "10.0.0.1"),
        ("Deux", "10.0.0.1"),
        ("Trois", "10.0.0.3"),
    ] {
        bench.enter_from(name, address).await;
    }
    assert_eq!(
        bench.ask("ban-ip un trop de bruit").await,
        "Banned IP 10.0.0.1: trop de bruitThis ban affects 2 player(s): Un, Deux"
    );
    for (name, reason) in [
        ("Un", keyed("multiplayer.disconnect.ip_banned")),
        ("Deux", keyed("multiplayer.disconnect.ip_banned")),
        ("Trois", None),
    ] {
        assert_eq!(expelled(&mut bench, name).await, reason, "{name}");
    }
    assert!(bench.file(BANNED_IPS_FILE).contains("\"ip\": \"10.0.0.1\""));
    let separator = "Expected whitespace to end one argument, but found trailing data";
    bench
        .answers(&[
            (
                "ban-ip 10.0.0.1",
                "Nothing changed. That IP is already banned",
            ),
            ("ban-ip Personne", "Invalid IP address or unknown player"),
            ("pardon-ip Un", "Invalid IP address"),
            (
                "pardon-ip 10.0.0.9",
                "Nothing changed. That IP isn't banned",
            ),
            ("ban-ip ::1", &format!("{separator}ban-ip ::1<--[HERE]")),
            ("pardon-ip 10.0.0.1", "Unbanned IP 10.0.0.1"),
        ])
        .await;
}

#[tokio::test]
async fn the_ban_list_names_target_source_and_reason() {
    let mut bench = Bench::open(&[]).await;
    bench.enter("Verdi").await;
    bench.answers(&[("banlist", "There are no bans")]).await;
    let banned = format!("Banned Verdi: {DEFAULT_REASON}");
    bench.answers(&[("ban verdi", &banned)]).await;
    let reason = keyed("multiplayer.disconnect.banned");
    assert_eq!(expelled(&mut bench, "Verdi").await, reason);
    let player = format!("Verdi was banned by Rcon: {DEFAULT_REASON}");
    let address = "10.0.0.9 was banned by Rcon: Vilain";
    bench
        .answers(&[
            ("ban Verdi", "Nothing changed. The player is already banned"),
            ("ban-ip 10.0.0.9 Vilain", "Banned IP 10.0.0.9: Vilain"),
            ("banlist", &format!("There are 2 ban(s):{player}{address}")),
            ("banlist players", &format!("There are 1 ban(s):{player}")),
            ("banlist ips", &format!("There are 1 ban(s):{address}")),
            ("pardon VERDI", "Unbanned Verdi"),
            ("pardon Verdi", "Nothing changed. The player isn't banned"),
        ])
        .await;
    assert_eq!(bench.file(BANNED_PLAYERS_FILE), "[]");
}

#[tokio::test]
async fn an_enforced_white_list_expels_those_who_leave_it() {
    let prepare = |registry: crate::registry::PlayerRegistry,
                   access: crate::access::AccessLists| {
        registry.with_access(access.with_white_list(false).with_enforcement(true))
    };
    let mut bench = Bench::with(&[("Chef", 4)], prepare).await;
    for name in ["Chef", "Verdi", "Autre"] {
        bench.enter(name).await;
    }
    bench
        .answers(&[("whitelist add Verdi", "Added Verdi to the whitelist")])
        .await;
    assert_eq!(expelled(&mut bench, "Autre").await, None, "liste inactive");
    bench
        .answers(&[("whitelist on", "Whitelist is now turned on")])
        .await;
    let reason = keyed("multiplayer.disconnect.not_whitelisted");
    assert_eq!(expelled(&mut bench, "Autre").await, reason);
    assert_eq!(expelled(&mut bench, "Verdi").await, None);
    assert!(bench.file(PROPERTIES_FILE).contains("white-list=true"));
    bench.write(WHITELIST_FILE, "[]");
    bench
        .answers(&[
            ("whitelist on", "Whitelist is already turned on"),
            ("whitelist reload", "Reloaded the whitelist"),
        ])
        .await;
    assert_eq!(expelled(&mut bench, "Verdi").await, reason);
    assert_eq!(
        expelled(&mut bench, "Chef").await,
        None,
        "un opérateur reste"
    );
    bench
        .answers(&[
            ("whitelist off", "Whitelist is now turned off"),
            ("whitelist off", "Whitelist is already turned off"),
            ("whitelist list", "There are no whitelisted players"),
        ])
        .await;
}

#[tokio::test]
async fn other_operators_hear_about_successes_only() {
    let mut bench = Bench::open(&[("Chef", 4), ("Adjoint", 3)]).await;
    for name in ["Chef", "Verdi", "Adjoint"] {
        bench.enter(name).await;
    }
    bench.say_as("Chef", "banlist").await;
    bench.say_as("Chef", "pardon Absent").await;
    let heard = bench.heard_by_all().await;
    let hearers: Vec<&String> = heard.as_object().unwrap().keys().collect();
    assert_eq!(hearers, ["Chef"]);
    bench.say_as("Chef", "whitelist add Absent").await;
    let success = json!({"translate": "commands.whitelist.add.success", "with": ["absent"]});
    let news = json!({
        "translate": "chat.type.admin",
        "color": "gray",
        "italic": 1,
        "with": ["<Chef>", success],
    });
    let expected = json!({
        "Adjoint": [["system_chat", news]],
        "Chef": [["system_chat", success]],
    });
    assert_eq!(bench.heard_by_all().await, expected);
}

#[tokio::test]
async fn kick_reaches_one_player_or_all_of_them() {
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    for name in ["Chef", "Verdi"] {
        bench.enter(name).await;
    }
    let unknown = "Unknown selector type '@i'kick @inconnu<--[HERE]";
    bench
        .answers(&[
            ("kick verdi  Dehors  vite", "Kicked Verdi:  Dehors  vite"),
            ("kick Absent", NOBODY),
            ("kick @inconnu", unknown),
        ])
        .await;
    let reason = Some(json!(" Dehors  vite"));
    assert_eq!(expelled(&mut bench, "Verdi").await, reason);
    assert_eq!(expelled(&mut bench, "Chef").await, None);
    bench.enter("Verdi").await;
    let kicked = "Kicked Chef: Kicked by an operatorKicked Verdi: Kicked by an operator";
    bench.answers(&[("kick @a", kicked)]).await;
    for name in ["Chef", "Verdi"] {
        let reason = keyed("multiplayer.disconnect.kicked");
        assert_eq!(expelled(&mut bench, name).await, reason, "{name}");
    }
}

#[tokio::test]
async fn saving_and_stopping_go_through_the_world_loop() {
    let bench = Bench::open(&[]).await;
    let saving = "Saving the game (this may take a moment!)";
    let saved = format!("{saving}Saved the game");
    let failed = format!("{saving}Unable to save the game (is there enough disk space?)");
    let mut requests = bench.registry.core.attach();
    let world = tokio::spawn(async move {
        for healthy in [true, false] {
            match requests.recv().await {
                Some(CoreRequest::SaveChunks(done)) => done.send(healthy).unwrap(),
                _ => panic!("sauvegarde attendue"),
            }
        }
        matches!(requests.recv().await, Some(CoreRequest::Stop))
    });
    bench
        .answers(&[
            ("save-all flush", &saved),
            ("save-all", &failed),
            ("stop", "Stopping the server"),
            ("save-all", &failed),
        ])
        .await;
    assert!(world.await.unwrap());
    for (input, expected, active) in [
        ("save-on", "Saving is already turned on", true),
        ("save-off", "Automatic saving is now disabled", false),
        ("save-off", "Saving is already turned off", false),
        ("save-on", "Automatic saving is now enabled", true),
    ] {
        assert_eq!(bench.ask(input).await, expected);
        assert_eq!(bench.registry.core.autosave(), active, "{input}");
    }
}

#[tokio::test]
async fn malformed_commands_change_nothing() {
    let bench = Bench::open(&[]).await;
    let before = bench.file(OPS_FILE);
    let unknown = "Unknown or incomplete command. See below for error";
    let wrong = "Incorrect argument for command";
    bench
        .answers(&[
            ("op", &format!("{unknown}op<--[HERE]")),
            ("ban-ip", &format!("{unknown}ban-ip<--[HERE]")),
            ("whitelist", &format!("{unknown}whitelist<--[HERE]")),
            ("whitelist add", &format!("{unknown}...telist add<--[HERE]")),
            ("op a b", &format!("{wrong}op a b<--[HERE]")),
            ("banlist x", &format!("{wrong}banlist x<--[HERE]")),
            ("banlist ips x", &format!("{wrong}...nlist ips x<--[HERE]")),
            ("stop tout", &format!("{wrong}stop tout<--[HERE]")),
            ("whitelist xé", &format!("{wrong}whitelist xé<--[HERE]")),
        ])
        .await;
    assert_eq!(bench.file(OPS_FILE), before);
}

#[tokio::test]
async fn sanctions_fail_without_access_lists() {
    let bench = Bench::with(&[], |registry, _| registry).await;
    let failed = "An unexpected error occurred while trying to execute that command";
    bench.answers(&[("op Verdi", failed)]).await;
}
