use verdigris_protocol::play::packet_ids::clientbound as play_cb;

use super::bench::{Bench, Heard};
use crate::rules::Rule;

const ON: [u8; 4] = [0x3f, 0x80, 0, 0];

fn sent(id: i32, told: &[u8]) -> Heard {
    (id, told.to_vec())
}

#[tokio::test]
async fn a_change_reaches_the_players_before_the_news() {
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    bench.enter("Chef").await;
    bench.enter("Alice").await;
    bench.received("Chef").await;
    let events = [("immediate_respawn", 11), ("limited_crafting", 12)];
    for (rule, event) in events {
        bench.ask(&format!("gamerule {rule} true")).await;
        let told = [&[event][..], &ON].concat();
        let (chef, alice) = (bench.received("Chef").await, bench.received("Alice").await);
        assert_eq!(chef[0], sent(play_cb::GAME_EVENT, &told), "{rule}");
        assert_eq!(chef[1].0, play_cb::SYSTEM_CHAT);
        assert_eq!(alice, [sent(play_cb::GAME_EVENT, &told)]);
        bench.ask(&format!("gamerule {rule} true")).await;
        assert!(bench.received("Alice").await.is_empty());
        bench.ask(&format!("gamerule {rule} false")).await;
        let told = [event, 0, 0, 0, 0];
        assert_eq!(
            bench.received("Alice").await,
            [sent(play_cb::GAME_EVENT, &told)]
        );
        bench.received("Chef").await;
    }
}

#[tokio::test]
async fn reduced_debug_goes_to_each_player_with_its_own_number() {
    let mut bench = Bench::open(&[]).await;
    bench.enter("Alice").await;
    bench.enter("Bob").await;
    for (value, event) in [("true", 22), ("false", 23)] {
        bench
            .ask(&format!("gamerule reduced_debug_info {value}"))
            .await;
        for sheet in bench.registry.sheets() {
            let told = [&sheet.entity_id.to_be_bytes()[..], &[event]].concat();
            let expected = [sent(play_cb::ENTITY_EVENT, &told)];
            assert_eq!(bench.received(&sheet.name).await, expected);
        }
    }
}

#[tokio::test]
async fn an_arriving_client_is_told_the_rules_in_force() {
    let bench = Bench::open(&[]).await;
    let told = |bench: &Bench| {
        let rules = bench.registry.login_rules();
        [
            rules.reduced_debug,
            rules.death_screen,
            rules.limited_crafting,
        ]
    };
    assert_eq!(told(&bench), [false, true, false]);
    for rule in [
        "reduced_debug_info",
        "immediate_respawn",
        "limited_crafting",
    ] {
        bench.ask(&format!("gamerule {rule} true")).await;
    }
    assert_eq!(told(&bench), [true, false, true]);
}

#[tokio::test]
async fn feedback_off_silences_success_but_not_failure() {
    let mut bench = Bench::open(&[("Chef", 4), ("Second", 4)]).await;
    bench.enter("Chef").await;
    bench.enter("Second").await;
    bench.received("Chef").await;
    bench
        .say_as("Chef", "gamerule send_command_feedback false")
        .await;
    assert!(!bench.registry.rules.allows(Rule::SendCommandFeedback));
    bench.say_as("Chef", "gamerule pvp").await;
    assert_eq!(bench.heard_by_all().await, serde_json::json!({}));
    bench.say_as("Chef", "gamerule pvp true").await;
    assert_eq!(bench.heard("Chef").await.len(), 1);
    assert_eq!(
        bench.ask("gamerule pvp").await,
        "Game rule pvp is currently set to true"
    );
}
