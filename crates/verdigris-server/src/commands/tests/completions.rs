use serde_json::{Value, json};
use verdigris_protocol::commands::Completion;
use verdigris_protocol::{Component, Content};

use super::bench::Bench;
use crate::commands::complete;

const OFFICIAL: &str = include_str!("../../../../../tests-data/commands/completions.json");

fn key(tooltip: &Component) -> &str {
    match &tooltip.content {
        Content::Translatable { key, .. } => key,
        Content::Text(text) => text,
    }
}

fn told(option: &Completion) -> Value {
    match &option.tooltip {
        Some(tooltip) => json!([option.text, key(tooltip)]),
        None => json!(option.text),
    }
}

#[tokio::test]
async fn completions_match_the_reference_server() {
    let bench = Bench::open(&[]).await;
    let script: Vec<Value> = serde_json::from_str(OFFICIAL).unwrap();
    assert_eq!(script.len(), 156);
    for step in script {
        let line = step["line"].as_str().unwrap();
        let found = complete(&bench.registry, 4, line);
        let ours = json!({
            "line": line,
            "start": found.start,
            "length": found.length,
            "options": found.options.iter().map(told).collect::<Vec<Value>>(),
        });
        assert_eq!(ours, step, "{line:?}");
    }
}
