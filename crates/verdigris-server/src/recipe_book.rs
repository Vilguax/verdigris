use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use tracing::warn;
use verdigris_protocol::nbtfile::{Compound, Tag, TagList};
use verdigris_protocol::play::packet_ids::clientbound;
use verdigris_protocol::recipe_display::{
    BOOK_TYPES, BookSettings, ChangeBookSettings, HIGHLIGHT_FLAG, NOTIFICATION_FLAG,
    recipe_book_add_payload, recipe_book_settings_payload,
};
use verdigris_protocol::recipes::{Recipe, recipe_book};
use verdigris_protocol::{GameMode, World, block_id_of_name, block_of_state};

use crate::player::PlayerState;
use crate::surroundings::{loaded_states, touched};

const KNOWN_KEY: &str = "recipes";
const HIGHLIGHT_KEY: &str = "toBeDisplayed";
const SETTING_KEYS: [[&str; 2]; BOOK_TYPES] = [
    ["isGuiOpen", "isFilteringCraftable"],
    ["isFurnaceGuiOpen", "isFurnaceFilteringCraftable"],
    [
        "isBlastingFurnaceGuiOpen",
        "isBlastingFurnaceFilteringCraftable",
    ],
    ["isSmokerGuiOpen", "isSmokerFilteringCraftable"],
];

pub(crate) type BookFrame = (i32, Vec<u8>);

struct Unlocks {
    by_item: HashMap<i32, Vec<usize>>,
    crowded: Vec<(usize, usize)>,
    in_water: Vec<usize>,
    at_once: Vec<usize>,
}

static UNLOCKS: LazyLock<Unlocks> = LazyLock::new(|| {
    let mut unlocks = Unlocks {
        by_item: HashMap::new(),
        crowded: Vec::new(),
        in_water: Vec::new(),
        at_once: Vec::new(),
    };
    let book = recipe_book();
    for unlock in book.unlocks() {
        let Some(recipe) = book.index_of(&unlock.recipe) else {
            continue;
        };
        for &item in unlock.items.iter().flat_map(|criterion| criterion.items()) {
            unlocks.by_item.entry(item).or_default().push(recipe);
        }
        if let Some(min) = unlock.slots_min {
            unlocks.crowded.push((recipe, min as usize));
        }
        if unlock.enter_water {
            unlocks.in_water.push(recipe);
        }
        if unlock.tick {
            unlocks.at_once.push(recipe);
        }
    }
    unlocks
});

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerBook {
    known: BTreeSet<usize>,
    highlight: BTreeSet<usize>,
    settings: [BookSettings; BOOK_TYPES],
    held: Vec<i32>,
    news: Vec<BookFrame>,
}

fn read_recipes(stored: &Compound, name: &str) -> BTreeSet<usize> {
    let entries = stored.get(name).and_then(Tag::as_list).unwrap_or(&[]);
    let mut recipes = BTreeSet::new();
    for entry in entries {
        let id = entry.as_text();
        match id.as_deref().and_then(|id| recipe_book().index_of(id)) {
            Some(index) => {
                recipes.insert(index);
            }
            None => warn!(champ = name, recette = ?id, "recette inconnue ignorée"),
        }
    }
    recipes
}

fn write_recipes(recipes: &BTreeSet<usize>) -> Tag {
    let all = recipe_book().recipes();
    let ids = recipes.iter().map(|&index| all[index].id.as_str());
    Tag::List(TagList::texts(ids))
}

impl PlayerBook {
    pub(crate) fn read(stored: &Compound) -> Self {
        let flag = |name| stored.get(name).and_then(Tag::as_i32).unwrap_or(0) != 0;
        Self {
            known: read_recipes(stored, KNOWN_KEY),
            highlight: read_recipes(stored, HIGHLIGHT_KEY),
            settings: SETTING_KEYS.map(|[open, filtering]| BookSettings {
                open: flag(open),
                filtering: flag(filtering),
            }),
            ..Self::default()
        }
    }

    pub(crate) fn write(&self, stored: &mut Compound) {
        stored.set(KNOWN_KEY, write_recipes(&self.known));
        stored.set(HIGHLIGHT_KEY, write_recipes(&self.highlight));
        for ([open, filtering], settings) in SETTING_KEYS.iter().zip(&self.settings) {
            stored.set(open, Tag::Byte(settings.open.into()));
            stored.set(filtering, Tag::Byte(settings.filtering.into()));
        }
    }

    pub(crate) fn greeting(&self) -> [BookFrame; 2] {
        let recipes = recipe_book().recipes();
        let known = self.known.iter().map(|index| {
            let highlighted = self.highlight.contains(index);
            (&recipes[*index], u8::from(highlighted) * HIGHLIGHT_FLAG)
        });
        [
            (
                clientbound::RECIPE_BOOK_SETTINGS,
                recipe_book_settings_payload(&self.settings),
            ),
            (
                clientbound::RECIPE_BOOK_ADD,
                recipe_book_add_payload(known, true),
            ),
        ]
    }

    pub(crate) fn known_recipe(&self, display: i32) -> Option<&'static Recipe> {
        let index = recipe_book().index_of_display(display)?;
        self.known
            .contains(&index)
            .then(|| &recipe_book().recipes()[index])
    }

    pub(crate) fn permits(&self, recipe: &Recipe) -> bool {
        let index = recipe_book().index_of(&recipe.id);
        recipe.displays.is_empty() || index.is_some_and(|index| self.known.contains(&index))
    }

    pub(crate) fn see(&mut self, display: i32) {
        if let Some(index) = recipe_book().index_of_display(display) {
            self.highlight.remove(&index);
        }
    }

    pub(crate) fn configure(&mut self, change: ChangeBookSettings) {
        if let Some(settings) = self.settings.get_mut(change.book) {
            *settings = change.settings;
        }
    }

    pub(crate) fn award_used(&mut self, ids: impl IntoIterator<Item = &'static str>) {
        let recipes = ids.into_iter().filter_map(|id| recipe_book().index_of(id));
        self.award(recipes);
    }

    fn award(&mut self, recipes: impl IntoIterator<Item = usize>) {
        let all = recipe_book().recipes();
        let fresh: Vec<usize> = recipes
            .into_iter()
            .filter(|&index| !all[index].displays.is_empty() && self.known.insert(index))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let entries = fresh.iter().map(|&index| {
            let notified = u8::from(all[index].show_notification) * NOTIFICATION_FLAG;
            (&all[index], notified | HIGHLIGHT_FLAG)
        });
        let payload = recipe_book_add_payload(entries, false);
        self.news.push((clientbound::RECIPE_BOOK_ADD, payload));
        self.highlight.extend(fresh);
    }

    fn award_each<'a>(&mut self, recipes: impl IntoIterator<Item = &'a usize>) {
        for &index in recipes {
            self.award([index]);
        }
    }

    fn observe(&mut self, held: Vec<i32>) {
        if held == self.held {
            return;
        }
        let mut earned: BTreeSet<usize> = held
            .iter()
            .filter_map(|item| UNLOCKS.by_item.get(item))
            .flatten()
            .copied()
            .collect();
        let crowded = UNLOCKS.crowded.iter().filter(|(_, min)| held.len() >= *min);
        earned.extend(crowded.map(|(recipe, _)| recipe));
        self.award_each(&earned);
        self.held = held;
    }
}

impl PlayerState {
    pub(crate) fn book_news(&mut self) -> Vec<BookFrame> {
        self.observe_inventory();
        std::mem::take(&mut self.book.news)
    }

    pub(crate) fn tick_book(&mut self, world: &World) -> Vec<BookFrame> {
        self.observe_inventory();
        self.book.award_each(&UNLOCKS.at_once);
        let mut boats = UNLOCKS.in_water.iter();
        if boats.any(|recipe| !self.book.known.contains(recipe)) && self.touches_water(world) {
            self.book.award_each(&UNLOCKS.in_water);
        }
        std::mem::take(&mut self.book.news)
    }

    fn observe_inventory(&mut self) {
        let worn = self.menu.armor.iter().chain([&self.menu.offhand]);
        let slots = self.inventory.slots.iter().chain(worn);
        let held = slots.flatten().map(|slot| slot.item).collect();
        self.book.observe(held);
    }

    fn touches_water(&self, world: &World) -> bool {
        let water = block_id_of_name("minecraft:water");
        let state = loaded_states(world);
        self.mode != GameMode::Spectator
            && touched(&self.body_box()).any(|cell| Some(block_of_state(state(cell))) == water)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Inventory, ItemSlot, SPAWN};
    use verdigris_protocol::{ClickType, default_state_of_name, item_id_of_name, with_property};

    fn index(id: &str) -> usize {
        recipe_book().index_of(&format!("minecraft:{id}")).unwrap()
    }

    fn book(known: &[&str], highlight: &[&str]) -> PlayerBook {
        PlayerBook {
            known: known.iter().copied().map(index).collect(),
            highlight: highlight.iter().copied().map(index).collect(),
            ..PlayerBook::default()
        }
    }

    fn add(recipes: &[(&str, u8)], replace: bool) -> BookFrame {
        let recipes = recipes
            .iter()
            .map(|(id, flags)| (&recipe_book().recipes()[index(id)], *flags));
        let payload = recipe_book_add_payload(recipes, replace);
        (clientbound::RECIPE_BOOK_ADD, payload)
    }

    fn entries(recipes: &[(&str, u8)]) -> BookFrame {
        add(recipes, true)
    }

    fn unlocked(ids: &[&str]) -> Vec<BookFrame> {
        ids.iter().map(|id| add(&[(id, 3)], false)).collect()
    }

    fn pile(name: &str) -> Option<ItemSlot> {
        let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        Some(ItemSlot::new(item, 1))
    }

    fn player(items: &[&str]) -> PlayerState {
        let mut inventory = Inventory::new();
        for (slot, name) in inventory.slots.iter_mut().zip(items) {
            *slot = pile(name);
        }
        PlayerState::with_inventory(GameMode::Survival, SPAWN, inventory)
    }

    const BOATS: [&str; 11] = [
        "acacia_boat",
        "bamboo_raft",
        "birch_boat",
        "cherry_boat",
        "dark_oak_boat",
        "jungle_boat",
        "mangrove_boat",
        "oak_boat",
        "pale_oak_boat",
        "poplar_boat",
        "spruce_boat",
    ];

    #[test]
    fn a_log_unlocks_its_three_recipes_one_packet_each() {
        let mut player = player(&["oak_log"]);
        let expected = unlocked(&["charcoal", "oak_planks", "oak_wood"]);
        assert_eq!(player.book_news(), expected);
        assert!(player.book_news().is_empty());
        assert_eq!(player.book.known, player.book.highlight);

        player.inventory.slots[0] = None;
        assert!(player.book_news().is_empty());
        player.menu.offhand = pile("oak_log");
        assert!(player.book_news().is_empty());
        assert_eq!(player.book.known.len(), 3);
    }

    #[test]
    fn a_known_recipe_is_not_announced_again() {
        let mut player = player(&["oak_log"]);
        player.book = book(&["oak_planks"], &[]);
        assert_eq!(player.book_news(), unlocked(&["charcoal", "oak_wood"]));
        assert_eq!(player.book.highlight.len(), 2);
    }

    #[test]
    fn one_criterion_is_enough() {
        for item in ["flint", "feather"] {
            let mut player = player(&[item]);
            player.book_news();
            assert!(player.book.known.contains(&index("arrow")), "{item}");
        }
        let mut player = player(&[]);
        player.menu.armor[0] = pile("birch_planks");
        player.book_news();
        assert!(player.book.known.contains(&index("stick")));
    }

    #[test]
    fn ten_occupied_slots_unlock_the_chest() {
        let mut player = player(&["bedrock"; 9]);
        assert!(player.book_news().is_empty());
        player.menu.offhand = pile("bedrock");
        assert_eq!(player.book_news(), unlocked(&["chest"]));
    }

    #[test]
    fn crafting_unlocks_the_recipe_used_unless_it_is_special() {
        let mut player = player(&[]);
        player.menu_set(1, pile("oak_planks"));
        player.menu_set(3, pile("oak_planks"));
        player.container_click(0, 0, ClickType::Pickup);
        assert_eq!(player.menu.cursor.as_ref().map(|slot| slot.count), Some(4));
        assert_eq!(player.book_news(), unlocked(&["stick"]));
        assert!(player.book.highlight.contains(&index("stick")));

        player.menu.cursor = None;
        player.menu_set(1, pile("paper"));
        player.menu_set(2, pile("gunpowder"));
        player.container_click(0, 0, ClickType::Pickup);
        let rocket = pile("firework_rocket").unwrap().item;
        assert_eq!(
            player.menu.cursor.as_ref().map(|slot| slot.item),
            Some(rocket)
        );
        assert!(player.book_news().is_empty());
    }

    #[test]
    fn a_furnace_announces_every_recipe_in_one_packet() {
        let mut book = book(&["charcoal"], &[]);
        book.award_used(["minecraft:charcoal", "minecraft:glass", "minecraft:stone"]);
        assert_eq!(book.news, [add(&[("glass", 3), ("stone", 3)], false)]);
        book.news.clear();
        book.award_used(["minecraft:glass"]);
        assert!(book.news.is_empty());
    }

    #[test]
    fn the_first_tick_unlocks_the_table_and_water_the_boats() {
        let world = World::flat().unwrap();
        let mut player = player(&[]);
        let (x, y, z) = (
            player.pos.0 as i32,
            player.pos.1 as i32,
            player.pos.2 as i32,
        );
        let table = add(&[("crafting_table", 2)], false);
        assert_eq!(player.tick_book(&world), [table]);
        assert!(player.tick_book(&world).is_empty());
        assert!(!world.is_chunk_loaded(x.div_euclid(16), z.div_euclid(16)));

        let slab = default_state_of_name("minecraft:oak_slab").unwrap();
        let slab = with_property(slab, "waterlogged", "true").unwrap();
        let lava = default_state_of_name("minecraft:lava").unwrap();
        for state in [slab, lava] {
            world.set_state(x, y, z, state as u16);
            assert!(player.tick_book(&world).is_empty());
        }
        world.set_state(x, y, z, 0);
        world.set_state(
            x,
            y + 1,
            z,
            default_state_of_name("minecraft:water").unwrap() as u16,
        );
        player.mode = GameMode::Spectator;
        assert!(player.tick_book(&world).is_empty());
        player.mode = GameMode::Creative;
        assert_eq!(player.tick_book(&world), unlocked(&BOATS));
        assert!(player.tick_book(&world).is_empty());
    }

    #[test]
    fn a_new_player_receives_an_empty_book() {
        assert_eq!(
            PlayerBook::default().greeting(),
            [
                (clientbound::RECIPE_BOOK_SETTINGS, vec![0; 8]),
                (clientbound::RECIPE_BOOK_ADD, vec![0, 1]),
            ]
        );
    }

    #[test]
    fn known_recipes_are_sent_in_display_order_with_their_highlight() {
        let mut book = book(&["stick", "map_cloning", "crafting_table"], &["stick"]);
        let [_, sent] = book.greeting();
        assert_eq!(
            sent,
            entries(&[("crafting_table", 0), ("map_cloning", 0), ("stick", 2)])
        );
        assert_eq!(sent.1[0], 10);

        let stick = recipe_book().recipes()[index("stick")].displays[0];
        assert_eq!(stick, 1421);
        book.see(stick);
        assert_eq!(
            book.greeting()[1],
            entries(&[("crafting_table", 0), ("map_cloning", 0), ("stick", 0)])
        );
    }

    #[test]
    fn unknown_displays_are_ignored() {
        let mut book = book(&["stick"], &["stick"]);
        for display in [-1, 0, 1420, 1746, i32::MAX] {
            book.see(display);
        }
        assert_eq!(book.greeting()[1], entries(&[("stick", 2)]));
    }

    #[test]
    fn each_station_keeps_its_own_settings() {
        let mut book = PlayerBook::default();
        let change = |book, open, filtering| ChangeBookSettings {
            book,
            settings: BookSettings { open, filtering },
        };
        book.configure(change(0, true, true));
        assert_eq!(book.greeting()[0].1, [1, 1, 0, 0, 0, 0, 0, 0]);
        book.configure(change(3, false, true));
        book.configure(change(0, true, false));
        assert_eq!(book.greeting()[0].1, [1, 0, 0, 0, 0, 0, 0, 1]);
    }
}
