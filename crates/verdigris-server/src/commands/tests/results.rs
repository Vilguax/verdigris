use tokio::sync::mpsc::unbounded_channel;
use verdigris_protocol::survival::OVERWORLD;
use verdigris_protocol::{Component, offline_uuid};

use super::bench::Bench;
use crate::commands::run::perform;
use crate::commands::source::{Source, Voice};

const RESULTS: &str = include_str!("../../../../../tests-data/commands/results.json");
const SETTING: [&str; 7] = [
    "gamemode creative Chef",
    "gamemode survival Alice",
    "tp Alice 0.5 -60 0.5",
    "tp Chef 8.5 -60 8.5",
    "time set 18000",
    "difficulty easy",
    "gamerule random_tick_speed 0",
];

fn remote() -> Source {
    let (voice, _) = unbounded_channel();
    Source {
        name: Component::text("Rcon"),
        entity: None,
        pos: [0.0, -60.0, 0.0],
        yaw: 0.0,
        pitch: 0.0,
        eyes: 0.0,
        dimension: OVERWORLD,
        level: 4,
        silent: false,
        announces: true,
        seal: None,
        voice: Voice::Remote(voice),
    }
}

#[tokio::test]
async fn whole_results_match_the_reference_server() {
    let script: Vec<(String, String, i32)> = serde_json::from_str(RESULTS).unwrap();
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    bench.enter("Alice").await;
    bench.enter("Chef").await;
    for line in SETTING {
        bench.ask(line).await;
    }
    let mut wrong = Vec::new();
    for (line, wanted, expected) in &script {
        let outcome = perform(&bench.realm, remote(), line).await;
        let told = match wanted.as_str() {
            "result" => outcome.unwrap_or_default(),
            _ => i32::from(outcome.is_some()),
        };
        if told != *expected {
            wrong.push(format!(
                "{line} ({wanted}) : officiel {expected}, ici {told}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn an_imposed_default_mode_changes_everyone_silently() {
    for (forced, results) in [(false, [0, 0, 0]), (true, [1, 2, 0])] {
        let mut bench = Bench::with(&[], |registry, access| {
            let registry = registry.with_forced_gamemode(forced);
            registry.with_access(access.with_white_list(false))
        })
        .await;
        for name in ["Alice", "Verdi"] {
            bench.enter(name).await;
        }
        bench.ask("gamemode creative Alice").await;
        bench.heard("Alice").await;
        for (mode, expected) in ["creative", "adventure", "adventure"].iter().zip(results) {
            let line = format!("defaultgamemode {mode}");
            assert_eq!(
                perform(&bench.realm, remote(), &line).await,
                Some(expected),
                "{line} {forced}"
            );
        }
        let expected = if forced { [2, 2] } else { [1, 0] };
        let modes = ["Alice", "Verdi"].map(|name| {
            let sheet = bench.registry.sheet_of(offline_uuid(name));
            sheet.unwrap().mode
        });
        assert_eq!(modes, expected);
        assert!(bench.heard("Alice").await.is_empty());
    }
}
