use verdigris_protocol::nbtfile::{Compound, Tag, TagList};
use verdigris_protocol::offline_uuid;
use verdigris_protocol::recipe_display::{
    place_ghost_recipe_payload, recipe_book_add_payload, update_recipes_payload,
};
use verdigris_protocol::recipes::recipe_book;
use verdigris_server::PlayerStore;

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

const PLACED_FRAMES: [i32; 2] = [
    clientbound::PLACE_GHOST_RECIPE,
    clientbound::CONTAINER_SET_SLOT,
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

    async fn place_recipe(&mut self, display: i32, use_max: bool) -> Vec<Frame> {
        let mut body = vec![1];
        write_var_int(display, &mut body);
        body.push(use_max.into());
        self.send(serverbound::PLACE_RECIPE, &body).await;
        self.settle_on(&PLACED_FRAMES).await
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
            clientbound::ENTITY_EVENT,
            clientbound::COMMANDS,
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

#[tokio::test]
async fn the_book_fills_the_table_or_shows_a_ghost() {
    let server = Server::start("remplissage").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    let table = BlockPos { x: 2, y: -60, z: 0 };
    for (case, name, count) in [
        (36, "minecraft:crafting_table", 1),
        (37, "minecraft:cobblestone", 3),
        (38, "minecraft:oak_planks", 9),
    ] {
        let stack = ItemStack::new(id(name), count);
        alice.creative_slot(case, &stack).await;
    }
    let furnace = unlock("minecraft:furnace").1;
    while alice.until(clientbound::RECIPE_BOOK_ADD).await != furnace {}
    alice.use_item_on(table.offset(0, -1, 0)).await;
    alice.settle().await;
    alice.use_item_on(table).await;
    alice.until(clientbound::CONTAINER_SET_CONTENT).await;

    let set = |state, slot, name: &str, count| {
        let stack = match count {
            0 => ItemStack::Empty,
            _ => ItemStack::new(id(name), count),
        };
        let payload = container_set_slot_payload(1, state, slot, stack);
        (clientbound::CONTAINER_SET_SLOT, payload)
    };
    let planks = "minecraft:oak_planks";
    let mut filled = vec![set(2, 0, "minecraft:crafting_table", 1)];
    filled.extend(
        (3..)
            .zip([1, 2, 4, 5])
            .map(|(s, slot)| set(s, slot, planks, 1)),
    );
    filled.push(set(7, 39, planks, 5));
    assert_eq!(alice.place_recipe(339, false).await, filled);

    let furnace = recipe_book().recipe("minecraft:furnace").unwrap();
    let mut emptied = vec![
        set(8, 0, planks, 0),
        (
            clientbound::PLACE_GHOST_RECIPE,
            place_ghost_recipe_payload(1, furnace, 657),
        ),
    ];
    emptied.extend(
        (9..)
            .zip([1, 2, 4, 5])
            .map(|(s, slot)| set(s, slot, planks, 0)),
    );
    emptied.push(set(13, 39, planks, 9));
    assert_eq!(alice.place_recipe(657, true).await, emptied);

    for unusable in [0, -1, 1746] {
        assert!(alice.place_recipe(unusable, false).await.is_empty());
    }
    server.discard().await;
}

fn stored_book(root: &Compound) -> &Compound {
    root.get("recipeBook").unwrap().as_compound().unwrap()
}

#[tokio::test]
async fn the_book_comes_back_from_the_player_file() {
    let dir = std::env::temp_dir().join(format!("verdigris-livre-fichier-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = PlayerStore::new(&dir);
    let players = || Server::players().with_player_store(PlayerStore::new(&dir));
    let server = Server::serve(dir.clone(), players()).await;
    let mut alice = Client::join(server.addr, "Alice").await;
    alice.until(clientbound::RECIPE_BOOK_ADD).await;
    alice.command("give Alice minecraft:oak_log 1").await;
    alice.until(clientbound::CONTAINER_SET_SLOT).await;
    let mut seen = Vec::new();
    write_var_int(339, &mut seen);
    alice
        .send(serverbound::RECIPE_BOOK_SEEN_RECIPE, &seen)
        .await;
    for change in [[0, 1, 0], [3, 0, 1]] {
        alice
            .send(serverbound::RECIPE_BOOK_CHANGE_SETTINGS, &change)
            .await;
    }
    alice.settle().await;
    server.close().await;

    let uuid = offline_uuid("Alice");
    let mut root = store.load(uuid).unwrap().root;
    let mut book = stored_book(&root).clone();
    let list = |names: &[&str]| {
        let ids: Vec<String> = names
            .iter()
            .map(|name| format!("minecraft:{name}"))
            .collect();
        Tag::List(TagList::texts(ids.iter().map(String::as_str)))
    };
    let known = list(&["charcoal", "crafting_table", "oak_planks", "oak_wood"]);
    let highlight = list(&["charcoal", "oak_planks", "oak_wood"]);
    assert_eq!(book.get("recipes"), Some(&known));
    assert_eq!(book.get("toBeDisplayed"), Some(&highlight));
    for (name, value) in [
        ("isGuiOpen", 1),
        ("isFilteringCraftable", 0),
        ("isFurnaceGuiOpen", 0),
        ("isSmokerFilteringCraftable", 1),
    ] {
        assert_eq!(book.get(name), Some(&Tag::Byte(value)), "{name}");
    }
    let with_unknown = [
        "charcoal",
        "crafting_table",
        "inconnue",
        "oak_planks",
        "oak_wood",
    ];
    book.set("recipes", list(&with_unknown));
    root.set("recipeBook", Tag::Compound(book));
    store.save(uuid, &root).unwrap();

    let server = Server::serve(dir.clone(), players()).await;
    let mut alice = Client::enter(server.addr, "Alice").await;
    let frames = alice.before(clientbound::TAB_LIST, &JOIN_FRAMES).await;
    assert_eq!(frames[3].1, [1, 0, 0, 0, 0, 0, 0, 1]);
    let recipes = [
        ("charcoal", 2),
        ("crafting_table", 0),
        ("oak_planks", 2),
        ("oak_wood", 2),
    ];
    let recipes = recipes.map(|(name, flags)| {
        let id = format!("minecraft:{name}");
        (recipe_book().recipe(&id).unwrap(), flags)
    });
    assert_eq!(frames[4].1, recipe_book_add_payload(recipes, true));
    alice.command("give Alice minecraft:bedrock 1").await;
    let silent = alice
        .before(clientbound::CONTAINER_SET_SLOT, &BOOK_FRAMES)
        .await;
    assert!(silent.is_empty());
    server.discard().await;
}
