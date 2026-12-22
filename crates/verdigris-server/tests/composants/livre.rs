use verdigris_protocol::recipe_display::{recipe_book_add_payload, update_recipes_payload};
use verdigris_protocol::recipes::recipe_book;

use super::*;

const UNLOCKS: &str = include_str!("../data/livre-26.3.txt");
const JOIN_FRAMES: [i32; 5] = [
    clientbound::UPDATE_RECIPES,
    clientbound::RECIPE_BOOK_SETTINGS,
    clientbound::RECIPE_BOOK_ADD,
    clientbound::ENTITY_EVENT,
    clientbound::COMMANDS,
];
const BOOK_FRAMES: [i32; 3] = [
    clientbound::RECIPE_BOOK_ADD,
    clientbound::CONTAINER_SET_SLOT,
    clientbound::SET_CURSOR_ITEM,
];

impl Client {
    async fn before(&mut self, last: i32, kept: &[i32]) -> Vec<Frame> {
        let mut frames = Vec::new();
        let search = async {
            loop {
                let frame = self.next().await.expect("connexion fermée");
                if frame.0 == last {
                    return;
                }
                if kept.contains(&frame.0) {
                    frames.push(frame);
                }
            }
        };
        if timeout(Duration::from_secs(60), search).await.is_err() {
            panic!("paquet {last:#04x} jamais reçu");
        }
        frames
    }

    async fn use_held(&mut self, yaw: f32, pitch: f32) {
        self.sequence += 1;
        let mut body = vec![0];
        write_var_int(self.sequence, &mut body);
        write_f32(yaw, &mut body);
        write_f32(pitch, &mut body);
        self.send(serverbound::USE_ITEM, &body).await;
    }
}

fn captured(recipe: &str) -> Frame {
    let line = UNLOCKS.lines().find_map(|line| line.strip_prefix(recipe));
    let hex = line.unwrap().trim_start();
    let bytes = (0..hex.len() / 2)
        .map(|index| u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).unwrap())
        .collect();
    (clientbound::RECIPE_BOOK_ADD, bytes)
}

fn unlock(recipe: &str) -> Frame {
    let recipe = recipe_book().recipe(recipe).unwrap();
    let payload = recipe_book_add_payload([(recipe, 3)], false);
    (clientbound::RECIPE_BOOK_ADD, payload)
}

#[tokio::test]
async fn a_new_player_joins_with_every_property_set_and_an_empty_book() {
    let server = Server::start("livre").await;
    let mut alice = Client::enter(server.addr, "Alice").await;
    let frames = alice.before(clientbound::TAB_LIST, &JOIN_FRAMES).await;
    let order: Vec<i32> = frames.iter().map(|frame| frame.0).collect();
    assert_eq!(
        order,
        [
            clientbound::UPDATE_RECIPES,
            clientbound::COMMANDS,
            clientbound::ENTITY_EVENT,
            clientbound::RECIPE_BOOK_SETTINGS,
            clientbound::RECIPE_BOOK_ADD,
        ]
    );
    assert_eq!(frames[0].1, update_recipes_payload());
    assert_eq!(frames[3].1, [0; 8]);
    assert_eq!(frames[4].1, [0, 1]);
    server.discard().await;
}

#[tokio::test]
async fn recipes_unlock_before_the_slots_that_earned_them() {
    let server = Server::start("deblocage").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let first = alice.until(clientbound::RECIPE_BOOK_ADD).await;
    assert_eq!(first, captured("crafting_table").1);

    alice.command("give Alice minecraft:oak_log 1").await;
    let given = alice
        .before(clientbound::CONTAINER_SET_SLOT, &BOOK_FRAMES)
        .await;
    assert_eq!(given, ["charcoal", "oak_planks", "oak_wood"].map(captured));

    for case in [1, 3] {
        let plank = ItemStack::new(id("minecraft:oak_planks"), 1);
        alice.creative_slot(case, &plank).await;
    }
    alice.settle().await;
    alice.click(0, 0, 0, PICKUP).await;
    let crafted = alice.settle_on(&BOOK_FRAMES).await;
    assert_eq!(crafted[0], unlock("minecraft:stick"));
    let button = ItemStack::new(id("minecraft:oak_button"), 1);
    let left = container_set_slot_payload(0, 5, 0, button);
    assert_eq!(crafted[1], (clientbound::CONTAINER_SET_SLOT, left));

    let mut seen = Vec::new();
    write_var_int(1421, &mut seen);
    alice
        .send(serverbound::RECIPE_BOOK_SEEN_RECIPE, &seen)
        .await;
    alice
        .send(serverbound::RECIPE_BOOK_CHANGE_SETTINGS, &[0, 1, 0])
        .await;
    assert!(alice.settle_on(&BOOK_FRAMES).await.is_empty());

    let bucket = ItemStack::new(id("minecraft:water_bucket"), 1);
    alice.creative_slot(37, &bucket).await;
    alice.hold(1).await;
    alice.use_held(0.0, 90.0).await;
    for boat in ["acacia_boat", "bamboo_raft", "birch_boat"] {
        let expected = unlock(&format!("minecraft:{boat}")).1;
        while alice.until(clientbound::RECIPE_BOOK_ADD).await != expected {}
    }
    server.discard().await;
}
