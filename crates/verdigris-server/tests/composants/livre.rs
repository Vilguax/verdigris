use verdigris_protocol::recipe_display::update_recipes_payload;

use super::*;

const BOOK_FRAMES: [i32; 5] = [
    clientbound::UPDATE_RECIPES,
    clientbound::RECIPE_BOOK_SETTINGS,
    clientbound::RECIPE_BOOK_ADD,
    clientbound::ENTITY_EVENT,
    clientbound::COMMANDS,
];

impl Client {
    async fn greeting(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        loop {
            let frame = self.next().await.expect("connexion fermée");
            if frame.0 == clientbound::TAB_LIST {
                return frames;
            }
            if BOOK_FRAMES.contains(&frame.0) {
                frames.push(frame);
            }
        }
    }
}

#[tokio::test]
async fn a_new_player_joins_with_every_property_set_and_an_empty_book() {
    let server = Server::start("livre").await;
    let mut alice = Client::enter(server.addr, "Alice").await;
    let frames = alice.greeting().await;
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
