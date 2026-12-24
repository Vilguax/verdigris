use std::collections::HashSet;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;
use verdigris_protocol::offline_uuid;

use super::bench::Bench;
use crate::commands::visit::PATIENCE;
use crate::registry::{ControlMsg, Outbound, allocate_entity_id};

fn deaf(bench: &Bench, name: &str) -> UnboundedReceiver<Outbound> {
    let (sender, inbox) = unbounded_channel();
    let (uuid, place) = (offline_uuid(name), (0.5, -60.0, 0.5));
    let entity_id = allocate_entity_id();
    let name = name.to_owned();
    bench
        .registry
        .register(uuid, entity_id, place, name, 0, 0, sender);
    bench.registry.update_sent_chunks(uuid, &HashSet::new());
    bench.registry.activate(uuid);
    inbox
}

async fn visited(inbox: &mut UnboundedReceiver<Outbound>) {
    while let Some(outbound) = inbox.recv().await {
        if let Outbound::Control(ControlMsg::Visit(_)) = outbound {
            return;
        }
    }
}

#[tokio::test]
async fn silent_players_hold_a_command_for_a_bounded_time_only() {
    let bench = Bench::open(&[]).await;
    let _inboxes = ["Un", "Deux", "Trois"].map(|name| deaf(&bench, name));
    let began = Instant::now();
    let given = bench.ask("give @a stone").await;
    let waited = began.elapsed();
    assert_eq!(given, "Gave 1 [Stone] to 3 players");
    assert!(waited >= PATIENCE && waited < PATIENCE * 3, "{waited:?}");
    assert_eq!(bench.ask("difficulty").await, "The difficulty is Easy");
}

#[tokio::test]
async fn a_departure_frees_the_command_that_waited_for_it() {
    let bench = Bench::open(&[]).await;
    let mut inbox = deaf(&bench, "Muet");
    let leaves = async {
        visited(&mut inbox).await;
        drop(inbox);
    };
    let began = Instant::now();
    let (given, ()) = tokio::join!(bench.ask("give Muet stone"), leaves);
    assert_eq!(given, "Gave 1 [Stone] to Muet");
    assert!(began.elapsed() < PATIENCE, "{:?}", began.elapsed());
}
