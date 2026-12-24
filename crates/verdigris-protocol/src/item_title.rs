use crate::blocks::{item_id_of_name, item_name_of_id};
use crate::combat_tables::combat_traits;
use crate::component_nbt::{component_to_nbt, components_to_nbt};
use crate::component_shape::component_type_id;
use crate::components::ItemComponents;
use crate::nbtfile::{Compound, Tag};
use crate::text::{Arg, Component, HoverEvent, Style, item_name_translation_key};

const CUSTOM_NAME: &str = "minecraft:custom_name";
const ITEM_NAME: &str = "minecraft:item_name";
const ENCHANTMENTS: &str = "minecraft:enchantments";
const BREWED: [&str; 4] = [
    "minecraft:potion",
    "minecraft:splash_potion",
    "minecraft:lingering_potion",
    "minecraft:tipped_arrow",
];
const AIR: &str = "minecraft:air";

fn stored(components: &ItemComponents, name: &str) -> Option<Tag> {
    let ty = component_type_id(name)?;
    component_to_nbt(ty, components.get(ty)?)
}

fn field(components: &ItemComponents, name: &str, inner: &str) -> Option<String> {
    let whole = stored(components, name)?;
    let value = whole.as_compound()?.get(inner)?;
    let raw = value.as_compound().and_then(|value| value.get("raw"));
    raw.unwrap_or(value).as_text()
}

fn brew(components: &ItemComponents) -> String {
    let potion = field(components, "minecraft:potion_contents", "potion");
    let potion = potion.unwrap_or_else(|| "minecraft:empty".to_owned());
    let path = potion.rsplit(':').next().unwrap_or_default();
    let plain = path.strip_prefix("long_");
    let plain = plain.or_else(|| path.strip_prefix("strong_"));
    plain.unwrap_or(path).to_owned()
}

fn plain_name(name: &str, components: &ItemComponents) -> Component {
    if name == "minecraft:written_book"
        && let Some(title) = field(components, "minecraft:written_book_content", "title")
    {
        return Component::text(title);
    }
    if let Some(name) = stored(components, ITEM_NAME).and_then(|name| Component::from_nbt(&name)) {
        return name;
    }
    let key = item_name_translation_key(name);
    if name == "minecraft:player_head"
        && let Some(owner) = field(components, "minecraft:profile", "name")
    {
        return Component::translate(format!("{key}.named")).with(Arg::Str(owner));
    }
    if BREWED.contains(&name) {
        return Component::translate(format!("{key}.effect.{}", brew(components)));
    }
    Component::translate(key)
}

fn own_name(components: &ItemComponents) -> Option<Component> {
    Component::from_nbt(&stored(components, CUSTOM_NAME)?)
}

pub fn hover_name(item: i32, components: &ItemComponents) -> Component {
    let name = item_name_of_id(item).unwrap_or(AIR);
    own_name(components).unwrap_or_else(|| plain_name(name, components))
}

pub(crate) fn bracketed(
    name: Component,
    italic: bool,
    item: i32,
    count: i32,
    components: &ItemComponents,
    shown: Compound,
) -> Component {
    let label = Component {
        style: Style {
            italic: italic.then_some(true),
            ..Style::default()
        },
        extra: vec![name],
        ..Component::text("")
    };
    let brackets = Component::translate("chat.square_brackets").with(Arg::Comp(Box::new(label)));
    if Some(item) == item_id_of_name(AIR) {
        return brackets;
    }
    let rarity = combat_traits(item, components).rarity;
    let levels = component_type_id(ENCHANTMENTS).and_then(|ty| components.get(ty));
    let enchanted = levels.is_some_and(|levels| levels.first() != Some(&0));
    let rarity = if enchanted {
        rarity.enchanted()
    } else {
        rarity
    };
    let mut brackets = brackets.color(rarity.color());
    brackets.style.hover = Some(HoverEvent::ShowItem {
        id: item_name_of_id(item).unwrap_or(AIR).to_owned(),
        count: (count != 1).then_some(count),
        components: shown,
    });
    brackets
}

pub fn item_title(item: i32, components: &ItemComponents) -> Component {
    let italic = own_name(components).is_some();
    let (shown, _) = components_to_nbt(components);
    bracketed(
        hover_name(item, components),
        italic,
        item,
        1,
        components,
        shown,
    )
}
