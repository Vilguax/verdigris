use serde_json::{Value, json};
use verdigris_protocol::commands::full_tree;
use verdigris_protocol::offline_uuid;

use super::bench::Bench;
use crate::commands::complete;

const NO_ENTITY: &str = "No entity was found";
const NO_PLAYER: &str = "No player was found";
const TOO_MANY_PLAYERS: &str =
    "Only one player is allowed, but the provided selector allows more than one";

async fn pair() -> Bench {
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    bench.enter("Alice").await;
    bench.enter("Bob").await;
    bench
}

#[tokio::test]
async fn answers_match_the_reference_server_without_players() {
    let bench = Bench::open(&[]).await;
    let unknown = "Unknown or incomplete command. See below for error";
    let empty = "There are 0 of a max of 30 players online: ";
    bench
        .answers(&[
            ("list", empty),
            ("/list", empty),
            ("banlist", "There are no bans"),
            ("stopp", &format!("{unknown}stopp<--[HERE]")),
            ("", &format!("{unknown}<--[HERE]")),
            ("  list", &format!("{unknown}  list<--[HERE]")),
            ("kick", &format!("{unknown}kick<--[HERE]")),
            ("kick Personne", NO_PLAYER),
            ("ban-ip pasuneip", "Invalid IP address or unknown player"),
            ("pardon-ip abc", "Invalid IP address"),
            (
                "gamemode creative",
                "A player is required to run this command here",
            ),
            ("tp 1 2 3", "An entity is required to run this command here"),
            ("kill", "An entity is required to run this command here"),
            (
                "time set day",
                "Set minecraft:overworld to time marker minecraft:day",
            ),
            ("weather rain", "Set the weather to rain"),
            ("say salut", ""),
            ("help op", "/op <targets>"),
        ])
        .await;
    assert!(bench.ask("help").await.contains("/list [uuids]"));
}

#[tokio::test]
async fn commands_reach_the_players_they_name() {
    let mut bench = pair().await;
    bench
        .answers(&[
            (
                "list",
                "There are 2 of a max of 30 players online: Alice, Bob",
            ),
            (
                "gamemode creative Alice",
                "Set Alice's game mode to Creative Mode",
            ),
            (
                "give @a diamond_sword 2",
                "Gave 2 [Diamond Sword] to 2 players",
            ),
            (
                "tp Alice 1.5 70 -2.25",
                "Teleported Alice to 1.500000, 70.000000, -2.250000",
            ),
            ("tp Bob Alice", "Teleported Bob to Alice"),
            (
                "tp Bob @a",
                "Incorrect argument for commandtp Bob @a<--[HERE]",
            ),
        ])
        .await;
    let place = |name| bench.registry.sheet_of(offline_uuid(name)).unwrap().pos;
    assert_eq!(place("Bob"), [1.5, 70.0, -2.25]);
    bench.heard_by_all().await;
    bench
        .answers(&[
            ("msg Bob deux mots", "You whisper to Bob: deux mots"),
            ("say bonjour", ""),
        ])
        .await;
    let expected = json!([
        ["disguised_chat", 3, "Rcon", null, "deux mots"],
        ["disguised_chat", 5, "Rcon", null, "bonjour"],
    ]);
    assert_eq!(Value::from(bench.heard("Bob").await), expected);
}

#[tokio::test]
async fn a_dead_player_is_still_named_by_kill_but_not_by_entity_selectors() {
    let mut bench = pair().await;
    bench
        .answers(&[
            ("kill Personne", NO_ENTITY),
            ("kill Alice", "Killed Alice"),
            ("kill Alice", "Killed Alice"),
            ("kill @e[name=Alice]", NO_ENTITY),
            ("/kill @a", "Killed 2 entities"),
            ("kill @e", NO_ENTITY),
        ])
        .await;
    let deaths = bench.heard("Bob").await;
    assert_eq!(deaths.len(), 2, "une annonce par mort : {deaths:?}");
    bench.revive("Alice").await;
    bench.answers(&[("kill @e", "Killed Alice")]).await;
}

#[tokio::test]
async fn difficulty_is_read_then_changed_for_everyone() {
    let bench = Bench::open(&[]).await;
    bench
        .answers(&[
            ("difficulty", "The difficulty is Easy"),
            (
                "difficulty easy",
                "The difficulty did not change; it is already set to Easy",
            ),
            ("difficulty hard", "The difficulty has been set to Hard"),
            ("difficulty", "The difficulty is Hard"),
            (
                "difficulty extreme",
                "Incorrect argument for command...ifficulty extreme<--[HERE]",
            ),
        ])
        .await;
}

#[tokio::test]
async fn experience_is_given_and_read_from_the_console() {
    let mut bench = pair().await;
    bench.enter("Chef").await;
    let above =
        "Cannot set experience points above the maximum points for the player's current level";
    bench
        .answers(&[
            ("xp add Bob 7", "Gave 7 experience points to Bob"),
            (
                "xp set @a 20 levels",
                "Set 20 experience levels on 3 players",
            ),
            (
                "experience query Bob levels",
                "Bob has 20 experience levels",
            ),
            ("xp set Bob 1000", above),
            (
                "xp query @a points",
                &format!("{TOO_MANY_PLAYERS}xp query @a points<--[HERE]"),
            ),
            ("xp add Personne 1", NO_PLAYER),
            (
                "xp set Bob",
                "Unknown or incomplete command. See below for errorxp set Bob<--[HERE]",
            ),
        ])
        .await;
    assert_eq!(bench.heard("Chef").await.len(), 2);
}

#[tokio::test]
async fn operators_hear_the_console_unless_told_not_to() {
    for announces in [true, false] {
        let mut bench = Bench::open(&[("Chef", 4)]).await;
        bench.enter("Chef").await;
        for input in ["save-off", "list", "save-off"] {
            crate::rcon::execute(&bench.registry, announces, input).await;
        }
        let heard = bench.heard("Chef").await;
        assert_eq!(heard.len(), usize::from(announces));
    }
}

#[tokio::test]
async fn random_picks_one_player_and_ties_follow_the_order_of_arrival() {
    let bench = pair().await;
    let names = ["Alice", "Bob"].map(|name| format!("Set {name}'s game mode to Creative Mode"));
    for _ in 0..32 {
        bench.ask("gamemode survival @a").await;
        let answer = bench.ask("gamemode creative @r").await;
        assert!(names.contains(&answer), "{answer}");
    }
    bench.ask("gamemode survival @a").await;
    assert_eq!(bench.ask("gamemode creative @p").await, names[0]);
}

#[test]
fn every_branch_of_the_tree_has_its_handler() {
    let tree = crate::commands::tree();
    let mut waiting: Vec<(usize, String)> = vec![(0, String::new())];
    let mut seen = std::collections::HashSet::new();
    while let Some((id, way)) = waiting.pop() {
        let node = tree.node(id);
        assert!(
            !node.executable || crate::commands::table::handler(&way).is_some(),
            "{way} n'a pas d'exécuteur"
        );
        for &child in &node.children {
            if seen.insert((id, child)) {
                let way = format!("{way} {}", tree.node(child).name);
                waiting.push((child, way.trim_start().to_owned()));
            }
        }
    }
    assert!(tree.payload(4).len() < full_tree().payload(4).len());
}

#[tokio::test]
async fn completions_depend_on_the_lists_and_on_the_level() {
    let bench = pair().await;
    bench.ask("op Alice").await;
    bench.ask("whitelist add Bob").await;
    let offered = |level, input: &str| -> Vec<String> {
        let found = complete(&bench.registry, level, input);
        found
            .options
            .into_iter()
            .map(|option| option.text)
            .collect()
    };
    assert_eq!(offered(4, "/op "), ["Bob"]);
    assert_eq!(offered(4, "/deop "), ["Alice", "Chef"]);
    assert_eq!(offered(4, "/whitelist add "), ["Alice"]);
    assert_eq!(offered(4, "/whitelist remove "), ["Bob"]);
    assert_eq!(offered(0, "/msg "), ["Alice", "Bob"]);
    assert_eq!(offered(2, "/msg @").len(), 6);
    assert!(offered(0, "/msg @").is_empty());
    assert!(offered(0, "/gamemode ").is_empty());
}
