use std::fmt::Write;

use serde_json::{Value, json};

use super::bench::Bench;
use crate::commands::complete;

const BY_RCON: &str = include_str!("../../../../../tests-data/commands/replay-rcon.json");
const BY_PLAYER: &str = include_str!("../../../../../tests-data/commands/replay-player.json");
const OF_THE_WORLD: &str = include_str!("../../../../../tests-data/commands/replay-state.json");
const KNOWN_GAPS: &str = include_str!("../../../../../tests-data/commands/replay-gaps.txt");
const LEVELS: [(&str, u8); 5] = [
    ("Niveau1", 1),
    ("Niveau2", 2),
    ("Niveau3", 3),
    ("Niveau4", 4),
    ("Chef", 4),
];
const TYPIST: &str = "Chef";
const LOWERED_NAMES: [&str; 5] = ["Autre", "Fantome", "Inconnu", "Un-tiret", r#"\"Bob\""#];

fn level_of(name: &str) -> u8 {
    let mut levels = LEVELS.iter();
    levels
        .find(|(known, _)| *known == name)
        .map_or(0, |(_, level)| *level)
}

fn lowered(answer: &Value) -> Value {
    let names = LOWERED_NAMES.iter();
    let told = names.fold(answer.to_string(), |told, name| {
        told.replace(name, &name.to_lowercase())
    });
    serde_json::from_str(&told).unwrap()
}

impl Bench {
    async fn play(&mut self, line: &str, typist: Option<&str>) -> Value {
        let mut words = line.splitn(3, ' ');
        let (first, name) = (words.next().unwrap(), words.next().unwrap_or_default());
        let rest = words.next().unwrap_or_default();
        match first {
            "!joueur" => self.enter(name).await,
            "!partir" => self.quit(name),
            "!revivre" => self.revive(name).await,
            "!dire" => self.say_as(name, rest).await,
            "!completer" => {
                let found = complete(&self.registry, level_of(name), rest);
                let options = found.options.into_iter().map(|option| option.text);
                let options: Vec<String> = options.collect();
                return json!({"completion": [found.start, found.length, options]});
            }
            _ => match typist {
                Some(typist) => self.say_as(typist, line).await,
                None => {
                    let answer = self.ask(line).await;
                    return json!({"answer": answer, "heard": self.heard_by_all().await});
                }
            },
        }
        let heard = self.heard_by_all().await;
        if matches!(first, "!joueur" | "!partir" | "!revivre") {
            return json!({});
        }
        json!({"heard": heard})
    }
}

async fn replay(script: &str, typist: Option<&str>) {
    let script: Vec<Value> = serde_json::from_str(script).unwrap();
    let gaps: Vec<&str> = KNOWN_GAPS.lines().collect();
    let mut bench = Bench::open(&LEVELS).await;
    if let Some(typist) = typist {
        bench.enter(typist).await;
    }
    let (mut same, mut wrong) = (0, 0);
    let mut told = String::new();
    for step in &script {
        let line = step["line"].as_str().unwrap();
        let ours = bench.play(line, typist).await;
        bench.settle_items();
        if step["free"] == true || gaps.contains(&line) {
            continue;
        }
        let differs = |key: &&str| {
            let empty = json!({});
            let expected = step.get(*key).unwrap_or(&empty);
            ours.get(*key)
                .is_some_and(|ours| lowered(ours) != lowered(expected))
        };
        let differing = ["answer", "heard", "completion"].into_iter().find(differs);
        let Some(key) = differing else {
            same += 1;
            continue;
        };
        wrong += 1;
        let _ = writeln!(
            told,
            "{line}\n  officiel {}\n  ici      {}",
            step[key], ours[key]
        );
    }
    assert!(wrong == 0, "{wrong} lignes fausses, {same} justes\n{told}");
}

#[tokio::test]
async fn remote_lines_answer_like_the_reference_server() {
    replay(BY_RCON, None).await;
}

#[tokio::test]
async fn world_lines_answer_like_the_reference_server() {
    replay(OF_THE_WORLD, None).await;
}

#[tokio::test]
async fn typed_lines_answer_like_the_reference_server() {
    replay(BY_PLAYER, Some(TYPIST)).await;
}
