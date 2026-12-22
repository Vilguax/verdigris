use std::collections::BTreeSet;

use verdigris_protocol::play::packet_ids::clientbound;
use verdigris_protocol::recipe_display::{
    BOOK_TYPES, BookSettings, ChangeBookSettings, HIGHLIGHT_FLAG, recipe_book_add_payload,
    recipe_book_settings_payload,
};
use verdigris_protocol::recipes::recipe_book;

pub(crate) type BookFrame = (i32, Vec<u8>);

#[derive(Debug, Default)]
pub struct PlayerBook {
    known: BTreeSet<usize>,
    highlight: BTreeSet<usize>,
    settings: [BookSettings; BOOK_TYPES],
}

impl PlayerBook {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(id: &str) -> usize {
        recipe_book().index_of(&format!("minecraft:{id}")).unwrap()
    }

    fn book(known: &[&str], highlight: &[&str]) -> PlayerBook {
        PlayerBook {
            known: known.iter().copied().map(index).collect(),
            highlight: highlight.iter().copied().map(index).collect(),
            settings: Default::default(),
        }
    }

    fn entries(recipes: &[(&str, u8)]) -> BookFrame {
        let recipes = recipes
            .iter()
            .map(|(id, flags)| (&recipe_book().recipes()[index(id)], *flags));
        (
            clientbound::RECIPE_BOOK_ADD,
            recipe_book_add_payload(recipes, true),
        )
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
