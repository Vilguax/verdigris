use verdigris_protocol::commands::{Fault, full_tree};

use crate::english::plain_text;

const CORPUS: &str = include_str!("../../../../tests-data/commands/reading.json");
const KNOWN_GAPS: &str = include_str!("../../../../tests-data/commands/reading-gaps.txt");
const HIGHEST_LEVEL: u8 = 4;

fn answer(input: &str, fault: &Fault) -> String {
    fault.lines(input).iter().map(plain_text).collect()
}

#[test]
fn every_line_reads_like_the_reference_server() {
    let corpus: Vec<(String, Option<String>)> = serde_json::from_str(CORPUS).unwrap();
    let gaps: Vec<&str> = KNOWN_GAPS.lines().collect();
    let mut wrong = Vec::new();
    let mut met = 0;
    for (line, expected) in &corpus {
        let ours = full_tree()
            .read(line, HIGHEST_LEVEL)
            .err()
            .map(|fault| answer(line, &fault));
        let known = gaps.contains(&line.as_str());
        met += usize::from(known);
        if (ours == *expected) == known {
            wrong.push(format!(
                "{line}\n  officiel {expected:?}\n  ici      {ours:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} sur {}\n{}",
        wrong.len(),
        corpus.len(),
        wrong.join("\n")
    );
    assert_eq!(met, gaps.len());
}
