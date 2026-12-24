use tokio::sync::mpsc::unbounded_channel;
use verdigris_protocol::Component;
use verdigris_protocol::survival::OVERWORLD;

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

#[tokio::test]
async fn whole_results_match_the_reference_server() {
    let script: Vec<(String, String, i32)> = serde_json::from_str(RESULTS).unwrap();
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    bench.enter("Alice").await;
    bench.enter("Chef").await;
    for line in SETTING {
        bench.ask(line).await;
    }
    let (voice, _lines) = unbounded_channel();
    let source = Source {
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
    };
    let mut wrong = Vec::new();
    for (line, wanted, expected) in &script {
        let outcome = perform(&bench.realm, source.clone(), line).await;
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
