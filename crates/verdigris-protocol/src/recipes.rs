use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use crate::GAME_VERSION;
use crate::blocks::{item_count, max_stack_size};
use crate::component_shape::component_type_id;
use crate::components::ItemComponents;
use crate::network::network_data;
use crate::static_registries::{MOB_EFFECT_REGISTRY, static_registry_id};
use crate::varint::write_var_int;

const ITEM_REGISTRY: &str = "minecraft:item";
const TRIM_PATTERN_REGISTRY: &str = "minecraft:trim_pattern";
const STEW_EFFECTS: &str = "minecraft:suspicious_stew_effects";
const MAX_GRID_SIDE: usize = 3;
const MAX_MATERIALS: i32 = 8;
const MAX_BOOK_GENERATION: i32 = 2;

#[derive(Deserialize)]
enum RawIngredient {
    #[serde(rename = "tag")]
    Tag(String),
    #[serde(rename = "items")]
    Items(Vec<i32>),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawIngredient")]
pub struct Ingredient {
    tag: Option<String>,
    items: Arc<[i32]>,
}

impl Ingredient {
    pub fn tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }

    pub fn items(&self) -> &[i32] {
        &self.items
    }

    pub fn accepts(&self, item: i32) -> bool {
        self.items.contains(&item)
    }
}

fn item_tags() -> &'static HashMap<&'static str, Arc<[i32]>> {
    static TAGS: OnceLock<HashMap<&'static str, Arc<[i32]>>> = OnceLock::new();
    TAGS.get_or_init(|| {
        network_data()
            .tags
            .iter()
            .filter(|tags| tags.registry == ITEM_REGISTRY)
            .flat_map(|tags| &tags.tags)
            .map(|tag| (tag.name.as_str(), Arc::from(tag.ids.as_slice())))
            .collect()
    })
}

fn known_item(item: i32) -> Result<i32, String> {
    if (1..item_count()).contains(&item) {
        Ok(item)
    } else {
        Err(format!("objet inconnu {item}"))
    }
}

impl TryFrom<RawIngredient> for Ingredient {
    type Error = String;

    fn try_from(raw: RawIngredient) -> Result<Self, String> {
        let (tag, items) = match raw {
            RawIngredient::Tag(name) => {
                let items = item_tags()
                    .get(name.as_str())
                    .cloned()
                    .ok_or_else(|| format!("tag d'objets inconnu {name}"))?;
                (Some(name), items)
            }
            RawIngredient::Items(items) => (None, items.into()),
        };
        if items.is_empty() {
            return Err("ingrédient vide".to_owned());
        }
        for &item in items.iter() {
            known_item(item)?;
        }
        Ok(Self { tag, items })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEffect {
    id: String,
    duration: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawComponents {
    #[serde(default, rename = "minecraft:suspicious_stew_effects")]
    stew_effects: Vec<RawEffect>,
}

#[derive(Deserialize)]
struct RawResult {
    item: i32,
    count: i32,
    components: RawComponents,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawResult")]
pub struct RecipeResult {
    pub item: i32,
    pub count: i32,
    pub components: ItemComponents,
}

fn stew_components(effects: &[RawEffect]) -> Result<ItemComponents, String> {
    if effects.is_empty() {
        return Ok(ItemComponents::EMPTY);
    }
    let mut value = Vec::new();
    write_var_int(effects.len() as i32, &mut value);
    for effect in effects {
        let id = static_registry_id(MOB_EFFECT_REGISTRY, &effect.id)
            .ok_or_else(|| format!("effet inconnu {}", effect.id))?;
        write_var_int(id, &mut value);
        write_var_int(effect.duration, &mut value);
    }
    let ty = component_type_id(STEW_EFFECTS).ok_or("type de composant absent")?;
    ItemComponents::EMPTY
        .with(ty, value)
        .map_err(|error| error.to_string())
}

impl TryFrom<RawResult> for RecipeResult {
    type Error = String;

    fn try_from(raw: RawResult) -> Result<Self, String> {
        let item = known_item(raw.item)?;
        if !(1..=i32::from(max_stack_size(item))).contains(&raw.count) {
            return Err(format!("quantité {} impossible pour {item}", raw.count));
        }
        Ok(Self {
            item,
            count: raw.count,
            components: stew_components(&raw.components.stew_effects)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShapedRecipe {
    pub width: usize,
    pub height: usize,
    pub symmetric: bool,
    pub result: RecipeResult,
    ingredients: Vec<Ingredient>,
    cells: Vec<i32>,
}

impl ShapedRecipe {
    pub fn ingredient(&self, x: usize, y: usize) -> Option<&Ingredient> {
        let cell = *self.cells.get(y * self.width + x)?;
        self.ingredients.get(usize::try_from(cell).ok()?)
    }

    pub fn ingredient_count(&self) -> usize {
        self.cells.iter().filter(|&&cell| cell >= 0).count()
    }

    fn check(&self) -> Result<(), String> {
        let sides = 1..=MAX_GRID_SIDE;
        if !sides.contains(&self.width)
            || !sides.contains(&self.height)
            || self.cells.len() != self.width * self.height
        {
            return Err("motif aux dimensions invalides".to_owned());
        }
        let known = -1..self.ingredients.len() as i32;
        if self.ingredient_count() == 0 || self.cells.iter().any(|cell| !known.contains(cell)) {
            return Err("motif vide ou case sans ingrédient".to_owned());
        }
        let mirrored = self
            .cells
            .chunks(self.width)
            .all(|row| row.iter().eq(row.iter().rev()));
        if mirrored != self.symmetric {
            return Err("symétrie du motif fausse".to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TransmuteRecipe {
    pub input: Ingredient,
    pub material: Ingredient,
    pub min: i32,
    pub max: i32,
    pub add_material_count: bool,
    #[serde(default)]
    pub result_item: Option<i32>,
    pub count: i32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CookingRecipe {
    pub ingredient: Ingredient,
    pub result: RecipeResult,
    pub experience: f32,
    #[serde(rename = "cookingtime")]
    pub cooking_time: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireworkShape {
    SmallBall,
    LargeBall,
    Star,
    Creeper,
    Burst,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SmithingSlots {
    pub template: Ingredient,
    pub base: Ingredient,
    pub addition: Ingredient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct TrimPattern(i32);

impl TrimPattern {
    pub fn id(self) -> i32 {
        self.0
    }
}

impl TryFrom<String> for TrimPattern {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        let mut registries = network_data().registries.iter();
        registries
            .find(|registry| registry.id == TRIM_PATTERN_REGISTRY)
            .and_then(|registry| registry.entry_id(&name))
            .map(Self)
            .ok_or_else(|| format!("motif d'armure inconnu {name}"))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type")]
pub enum RecipeKind {
    #[serde(rename = "minecraft:crafting_shaped")]
    Shaped(ShapedRecipe),
    #[serde(rename = "minecraft:crafting_shapeless")]
    Shapeless {
        ingredients: Vec<Ingredient>,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_transmute")]
    Transmute(TransmuteRecipe),
    #[serde(rename = "minecraft:crafting_dye")]
    Dye {
        target: Ingredient,
        dye: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_imbue")]
    Imbue {
        source: Ingredient,
        material: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_decorated_pot")]
    DecoratedPot {
        back: Ingredient,
        left: Ingredient,
        right: Ingredient,
        front: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_bannerduplicate")]
    BannerDuplicate {
        banner: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_bookcloning")]
    BookCloning {
        source: Ingredient,
        material: Ingredient,
        min_generation: i32,
        max_generation: i32,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_firework_rocket")]
    FireworkRocket {
        shell: Ingredient,
        fuel: Ingredient,
        star: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_firework_star")]
    FireworkStar {
        shapes: BTreeMap<FireworkShape, Ingredient>,
        trail: Ingredient,
        twinkle: Ingredient,
        fuel: Ingredient,
        dye: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_firework_star_fade")]
    FireworkStarFade {
        target: Ingredient,
        dye: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:crafting_special_mapextending")]
    MapExtending {
        map: Ingredient,
        material: Ingredient,
    },
    #[serde(rename = "minecraft:crafting_special_repairitem")]
    RepairItem,
    #[serde(rename = "minecraft:crafting_special_shielddecoration")]
    ShieldDecoration {
        banner: Ingredient,
        target: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:smelting")]
    Smelting(CookingRecipe),
    #[serde(rename = "minecraft:blasting")]
    Blasting(CookingRecipe),
    #[serde(rename = "minecraft:smoking")]
    Smoking(CookingRecipe),
    #[serde(rename = "minecraft:campfire_cooking")]
    CampfireCooking(CookingRecipe),
    #[serde(rename = "minecraft:stonecutting")]
    Stonecutting {
        ingredient: Ingredient,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:smithing_transform")]
    SmithingTransform {
        #[serde(flatten)]
        slots: SmithingSlots,
        result: RecipeResult,
    },
    #[serde(rename = "minecraft:smithing_trim")]
    SmithingTrim {
        #[serde(flatten)]
        slots: SmithingSlots,
        pattern: TrimPattern,
    },
    #[serde(rename = "minecraft:brewing")]
    Brewing { input: i32, reagent: i32 },
}

impl RecipeKind {
    pub fn is_special_crafting(&self) -> bool {
        matches!(
            self,
            Self::Dye { .. }
                | Self::Imbue { .. }
                | Self::DecoratedPot { .. }
                | Self::BannerDuplicate { .. }
                | Self::BookCloning { .. }
                | Self::FireworkRocket { .. }
                | Self::FireworkStar { .. }
                | Self::FireworkStarFade { .. }
                | Self::MapExtending { .. }
                | Self::RepairItem
                | Self::ShieldDecoration { .. }
        )
    }

    pub fn requirements(&self) -> Vec<&Ingredient> {
        match self {
            Self::Shaped(shaped) => (0..shaped.height)
                .flat_map(|y| (0..shaped.width).map(move |x| (x, y)))
                .filter_map(|(x, y)| shaped.ingredient(x, y))
                .collect(),
            Self::Shapeless { ingredients, .. } => ingredients.iter().collect(),
            Self::Transmute(recipe) => {
                let materials = std::iter::repeat_n(&recipe.material, recipe.max as usize);
                std::iter::once(&recipe.input).chain(materials).collect()
            }
            Self::Dye { target, dye, .. } => vec![target, dye],
            Self::Imbue {
                source, material, ..
            } => {
                let mut cells = vec![material; MAX_GRID_SIDE * MAX_GRID_SIDE];
                cells[MAX_GRID_SIDE * MAX_GRID_SIDE / 2] = source;
                cells
            }
            Self::Smelting(cooking)
            | Self::Blasting(cooking)
            | Self::Smoking(cooking)
            | Self::CampfireCooking(cooking) => vec![&cooking.ingredient],
            Self::Stonecutting { ingredient, .. } => vec![ingredient],
            Self::SmithingTransform { slots, .. } | Self::SmithingTrim { slots, .. } => {
                vec![&slots.template, &slots.base, &slots.addition]
            }
            _ => Vec::new(),
        }
    }

    fn check(&self) -> Result<(), String> {
        match self {
            Self::Shaped(shaped) => shaped.check(),
            Self::Shapeless { ingredients, .. } => {
                if (1..=MAX_GRID_SIDE * MAX_GRID_SIDE).contains(&ingredients.len()) {
                    Ok(())
                } else {
                    Err(format!("{} ingrédients", ingredients.len()))
                }
            }
            Self::Transmute(transmute) => {
                if let Some(item) = transmute.result_item {
                    known_item(item)?;
                }
                let TransmuteRecipe {
                    min, max, count, ..
                } = *transmute;
                if 1 <= min && min <= max && max <= MAX_MATERIALS && count >= 0 {
                    Ok(())
                } else {
                    Err(format!("matériaux {min}..={max}, quantité {count}"))
                }
            }
            Self::BookCloning {
                min_generation: min,
                max_generation: max,
                ..
            } => {
                if 0 <= *min && min <= max && *max <= MAX_BOOK_GENERATION {
                    Ok(())
                } else {
                    Err(format!("générations de livre {min}..={max}"))
                }
            }
            Self::FireworkStar { shapes, .. } if shapes.is_empty() => {
                Err("aucune forme de feu d'artifice".to_owned())
            }
            Self::Smelting(cooking)
            | Self::Blasting(cooking)
            | Self::Smoking(cooking)
            | Self::CampfireCooking(cooking) => {
                if cooking.cooking_time > 0 && cooking.experience >= 0.0 {
                    Ok(())
                } else {
                    Err("durée ou expérience de cuisson invalide".to_owned())
                }
            }
            Self::Brewing { input, reagent } => {
                known_item(*input)?;
                known_item(*reagent).map(|_| ())
            }
            _ => Ok(()),
        }
    }

    fn display_count(&self) -> usize {
        match self {
            Self::Transmute(transmute) => (transmute.max - transmute.min + 1) as usize,
            Self::Dye { .. } | Self::Imbue { .. } => 1,
            Self::Brewing { .. } => 0,
            special if special.is_special_crafting() => 0,
            _ => 1,
        }
    }
}

fn shown() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recipe {
    pub id: String,
    #[serde(default)]
    pub category: Option<i32>,
    #[serde(default)]
    pub group: Option<i32>,
    #[serde(default = "shown")]
    pub show_notification: bool,
    #[serde(default)]
    pub displays: Vec<i32>,
    #[serde(flatten)]
    pub kind: RecipeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Fuel {
    pub item: i32,
    pub burn_normal: i32,
    pub burn_fast: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Unlock {
    pub recipe: String,
    pub items: Vec<Ingredient>,
    #[serde(default)]
    pub slots_min: Option<i32>,
    #[serde(default)]
    pub enter_water: bool,
    #[serde(default)]
    pub tick: bool,
}

#[derive(Deserialize)]
struct Remainder {
    item: i32,
    remainder: i32,
}

#[derive(Deserialize)]
struct RawBook {
    game_version: String,
    server_jar_sha1: String,
    recipes: Vec<Recipe>,
    fuels: Vec<Fuel>,
    craft_remainders: Vec<Remainder>,
    property_sets: BTreeMap<String, Vec<i32>>,
    unlocks: Vec<Unlock>,
}

#[derive(Debug)]
pub struct RecipeBook {
    server_jar_sha1: String,
    recipes: Vec<Recipe>,
    display_owners: Vec<usize>,
    fuels: HashMap<i32, Fuel>,
    remainders: HashMap<i32, i32>,
    property_sets: BTreeMap<String, Vec<i32>>,
    unlocks: Vec<Unlock>,
}

fn check_recipes(recipes: &[Recipe]) -> Result<(), String> {
    if let Some(pair) = recipes.windows(2).find(|pair| pair[0].id >= pair[1].id) {
        return Err(format!("{} après {}", pair[1].id, pair[0].id));
    }
    let (mut displays, mut groups) = (0, 0);
    for recipe in recipes {
        let fail = |reason: String| format!("{}: {reason}", recipe.id);
        recipe.kind.check().map_err(fail)?;
        let expected = displays..displays + recipe.kind.display_count() as i32;
        if !recipe.displays.iter().copied().eq(expected.clone()) {
            return Err(fail(format!(
                "affichages {:?}, attendu {expected:?}",
                recipe.displays
            )));
        }
        if recipe.category.is_some() == expected.is_empty() {
            return Err(fail("catégorie et affichages en désaccord".to_owned()));
        }
        displays = expected.end;
        match recipe.group {
            Some(group) if !(0..=groups).contains(&group) => {
                return Err(fail(format!("groupe {group} non contigu")));
            }
            Some(group) => groups = groups.max(group + 1),
            None => {}
        }
    }
    Ok(())
}

impl RecipeBook {
    pub fn parse(json: &str) -> Result<Self, String> {
        let raw: RawBook = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if raw.game_version != GAME_VERSION {
            return Err(format!("version {} inattendue", raw.game_version));
        }
        check_recipes(&raw.recipes)?;
        let mut fuels = HashMap::new();
        for fuel in raw.fuels {
            known_item(fuel.item)?;
            if fuel.burn_normal <= 0 || fuel.burn_fast <= 0 {
                return Err(format!("combustible {} sans durée", fuel.item));
            }
            if fuels.insert(fuel.item, fuel).is_some() {
                return Err(format!("combustible {} en double", fuel.item));
            }
        }
        let mut remainders = HashMap::new();
        for Remainder { item, remainder } in raw.craft_remainders {
            if remainders
                .insert(known_item(item)?, known_item(remainder)?)
                .is_some()
            {
                return Err(format!("reste de {item} en double"));
            }
        }
        for (name, items) in &raw.property_sets {
            if items.is_empty() {
                return Err(format!("ensemble {name} vide"));
            }
            for &item in items {
                known_item(item).map_err(|error| format!("ensemble {name}: {error}"))?;
            }
        }
        let known: HashSet<&str> = raw.recipes.iter().map(|r| r.id.as_str()).collect();
        for unlock in &raw.unlocks {
            if !known.contains(unlock.recipe.as_str()) {
                return Err(format!("déblocage de {} inconnue", unlock.recipe));
            }
            let conditions = !unlock.items.is_empty()
                || unlock.slots_min.is_some()
                || unlock.enter_water
                || unlock.tick;
            if !conditions {
                return Err(format!("déblocage de {} sans condition", unlock.recipe));
            }
        }
        let owners = raw.recipes.iter().enumerate();
        Ok(Self {
            server_jar_sha1: raw.server_jar_sha1,
            display_owners: owners
                .flat_map(|(index, recipe)| recipe.displays.iter().map(move |_| index))
                .collect(),
            recipes: raw.recipes,
            fuels,
            remainders,
            property_sets: raw.property_sets,
            unlocks: raw.unlocks,
        })
    }

    pub fn server_jar_sha1(&self) -> &str {
        &self.server_jar_sha1
    }

    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.recipes
            .binary_search_by(|recipe| recipe.id.as_str().cmp(id))
            .ok()
    }

    pub fn recipe(&self, id: &str) -> Option<&Recipe> {
        self.recipes.get(self.index_of(id)?)
    }

    pub fn index_of_display(&self, display: i32) -> Option<usize> {
        let display = usize::try_from(display).ok()?;
        self.display_owners.get(display).copied()
    }

    pub fn fuels(&self) -> &HashMap<i32, Fuel> {
        &self.fuels
    }

    pub fn craft_remainder(&self, item: i32) -> Option<i32> {
        self.remainders.get(&item).copied()
    }

    pub fn property_sets(&self) -> &BTreeMap<String, Vec<i32>> {
        &self.property_sets
    }

    pub fn unlocks(&self) -> &[Unlock] {
        &self.unlocks
    }
}

static BOOK: OnceLock<RecipeBook> = OnceLock::new();

pub fn recipe_book() -> &'static RecipeBook {
    BOOK.get_or_init(|| {
        RecipeBook::parse(include_str!("../data/26.3/crafting.json"))
            .unwrap_or_else(|error| panic!("recettes 26.3 incohérentes: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{blocks_data, item_id_of_name};
    use serde_json::{Value, json};

    fn item(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn recipe(name: &str) -> &'static Recipe {
        recipe_book().recipe(&format!("minecraft:{name}")).unwrap()
    }

    fn items(ingredient: &Ingredient) -> &[i32] {
        assert_eq!(ingredient.tag(), None);
        ingredient.items()
    }

    fn tag(ingredient: &Ingredient) -> &str {
        ingredient.tag().unwrap()
    }

    fn plain(item: i32, count: i32) -> RecipeResult {
        RecipeResult {
            item,
            count,
            components: ItemComponents::EMPTY,
        }
    }

    #[test]
    fn book_has_every_recipe_of_the_version() {
        let book = recipe_book();
        assert_eq!(book.server_jar_sha1(), blocks_data().server_jar_sha1);
        assert_eq!(book.recipes().len(), 2042);
        let count =
            |test: fn(&RecipeKind) -> bool| book.recipes().iter().filter(|r| test(&r.kind)).count();
        assert_eq!(count(|k| matches!(k, RecipeKind::Shaped(_))), 827);
        assert_eq!(count(|k| matches!(k, RecipeKind::Shapeless { .. })), 375);
        assert_eq!(count(|k| matches!(k, RecipeKind::Transmute(_))), 33);
        assert_eq!(count(RecipeKind::is_special_crafting), 31);
        assert_eq!(count(|k| matches!(k, RecipeKind::Stonecutting { .. })), 351);
        assert_eq!(count(|k| matches!(k, RecipeKind::Smelting(_))), 73);
        assert_eq!(count(|k| matches!(k, RecipeKind::Blasting(_))), 25);
        assert_eq!(count(|k| matches!(k, RecipeKind::Smoking(_))), 9);
        assert_eq!(count(|k| matches!(k, RecipeKind::CampfireCooking(_))), 9);
        assert_eq!(
            count(|k| matches!(k, RecipeKind::SmithingTransform { .. })),
            12
        );
        assert_eq!(count(|k| matches!(k, RecipeKind::SmithingTrim { .. })), 18);
        assert_eq!(count(|k| matches!(k, RecipeKind::Brewing { .. })), 279);
        let displays: usize = book.recipes().iter().map(|r| r.displays.len()).sum();
        assert_eq!(displays, 1746);
        assert_eq!(book.unlocks().len(), 1739);
    }

    #[test]
    fn display_ids_groups_and_categories_match_the_capture() {
        for (name, display) in [
            ("crafting_table", 339),
            ("oak_planks", 1012),
            ("charcoal", 171),
            ("oak_wood", 1019),
            ("furnace", 657),
            ("stick", 1421),
            ("torch", 1511),
            ("cake", 164),
            ("leather_boots_dyed", 808),
            ("leather_chestplate_dyed", 810),
            ("leather_helmet_dyed", 812),
            ("leather_horse_armor_dyed", 814),
            ("leather_leggings_dyed", 816),
            ("wolf_armor_dyed", 1714),
            ("tipped_arrow", 1508),
            ("suspicious_stew_from_poppy", 1498),
            ("firework_rocket_simple", 649),
        ] {
            assert_eq!(recipe(name).displays, [display], "{name}");
        }
        assert!(recipe("map_cloning").displays.iter().copied().eq(936..944));
        let hidden = recipe_book()
            .recipes()
            .iter()
            .filter(|r| r.kind.is_special_crafting() && r.displays.is_empty())
            .count();
        assert_eq!(hidden, 24);
        for (name, group) in [
            ("oak_planks", 7),
            ("leather_boots_dyed", 56),
            ("wolf_armor_dyed", 56),
            ("suspicious_stew_from_poppy", 75),
        ] {
            assert_eq!(recipe(name).group, Some(group), "{name}");
        }
        for name in ["crafting_table", "leather_boots_dyed", "tipped_arrow"] {
            assert_eq!(recipe(name).category, Some(3), "{name}");
        }
        assert!(!recipe("crafting_table").show_notification);
        assert!(recipe("stick").show_notification);
    }

    #[test]
    fn special_recipes_carry_their_fields() {
        let RecipeKind::Dye {
            target,
            dye,
            result,
        } = &recipe("leather_boots_dyed").kind
        else {
            panic!()
        };
        assert_eq!((items(target), tag(dye)), (&[1071][..], "minecraft:dyes"));
        assert_eq!(dye.items().len(), 16);
        assert_eq!(*result, plain(1071, 1));

        let RecipeKind::Imbue {
            source,
            material,
            result,
        } = &recipe("tipped_arrow").kind
        else {
            panic!()
        };
        assert_eq!((items(source), items(material)), (&[1445][..], &[1009][..]));
        assert_eq!(*result, plain(1444, 8));

        let RecipeKind::DecoratedPot {
            back,
            left,
            right,
            front,
            result,
        } = &recipe("decorated_pot").kind
        else {
            panic!()
        };
        for face in [back, left, right, front] {
            assert_eq!(tag(face), "minecraft:decorated_pot_ingredients");
        }
        assert_eq!(*result, plain(392, 1));

        let RecipeKind::BannerDuplicate { banner, result } = &recipe("white_banner_duplicate").kind
        else {
            panic!()
        };
        assert_eq!((items(banner), result), (&[1417][..], &plain(1417, 1)));

        let RecipeKind::BookCloning {
            source,
            material,
            min_generation,
            max_generation,
            result,
        } = &recipe("book_cloning").kind
        else {
            panic!()
        };
        assert_eq!(items(source), [1372]);
        assert_eq!(tag(material), "minecraft:book_cloning_target");
        assert_eq!((*min_generation, *max_generation), (0, 1));
        assert_eq!(*result, plain(1372, 1));

        let RecipeKind::MapExtending { map, material } = &recipe("map_extending").kind else {
            panic!()
        };
        assert_eq!(tag(map), "minecraft:extendable_maps");
        assert_eq!(items(material), [1145]);

        let RecipeKind::ShieldDecoration {
            banner,
            target,
            result,
        } = &recipe("shield_decoration").kind
        else {
            panic!()
        };
        assert_eq!(
            (tag(banner), items(target)),
            ("minecraft:banners", &[1446][..])
        );
        assert_eq!(*result, plain(1446, 1));
        assert_eq!(recipe("repair_item").kind, RecipeKind::RepairItem);
    }

    #[test]
    fn firework_recipes_carry_their_fields() {
        let RecipeKind::FireworkRocket {
            shell,
            fuel,
            star,
            result,
        } = &recipe("firework_rocket").kind
        else {
            panic!()
        };
        assert_eq!((items(shell), items(fuel)), (&[1145][..], &[1064][..]));
        assert_eq!((items(star), result), (&[1394][..], &plain(1393, 3)));

        let RecipeKind::FireworkStar {
            shapes,
            trail,
            twinkle,
            fuel,
            dye,
            result,
        } = &recipe("firework_star").kind
        else {
            panic!()
        };
        assert_eq!(items(&shapes[&FireworkShape::Burst]), [1063]);
        assert_eq!(tag(&shapes[&FireworkShape::Creeper]), "minecraft:skulls");
        assert_eq!(items(&shapes[&FireworkShape::LargeBall]), [1369]);
        assert_eq!(items(&shapes[&FireworkShape::Star]), [1268]);
        assert_eq!(shapes.len(), 4);
        assert_eq!((items(trail), items(twinkle)), (&[1012][..], &[1189][..]));
        assert_eq!((items(fuel), tag(dye)), (&[1064][..], "minecraft:dyes"));
        assert_eq!(*result, plain(1394, 1));

        let RecipeKind::FireworkStarFade {
            target,
            dye,
            result,
        } = &recipe("firework_star_fade").kind
        else {
            panic!()
        };
        assert_eq!((items(target), tag(dye)), (&[1394][..], "minecraft:dyes"));
        assert_eq!(*result, plain(1394, 1));
    }

    #[test]
    fn only_stews_have_result_components() {
        let RecipeKind::Shapeless { result, .. } = &recipe("suspicious_stew_from_poppy").kind
        else {
            panic!()
        };
        assert_eq!((result.item, result.count), (1492, 1));
        let night_vision =
            static_registry_id(MOB_EFFECT_REGISTRY, "minecraft:night_vision").unwrap();
        assert_eq!(
            result.components.added().collect::<Vec<_>>(),
            [(55, &[1, night_vision as u8, 100][..])]
        );
        let with_components = recipe_book()
            .recipes()
            .iter()
            .filter(|recipe| match &recipe.kind {
                RecipeKind::Shapeless { result, .. } => !result.components.is_empty(),
                RecipeKind::Shaped(shaped) => !shaped.result.components.is_empty(),
                _ => false,
            })
            .count();
        assert_eq!(with_components, 17);
    }

    #[test]
    fn fuels_remainders_and_property_sets_are_loaded() {
        let book = recipe_book();
        assert_eq!(book.fuels().len(), 347);
        for (name, normal, fast) in [
            ("coal", 1600, 800),
            ("lava_bucket", 20000, 10000),
            ("dried_kelp_block", 4001, 2000),
            ("white_carpet", 67, 33),
            ("stick", 100, 50),
        ] {
            let fuel = book.fuels()[&item(name)];
            assert_eq!((fuel.burn_normal, fuel.burn_fast), (normal, fast), "{name}");
        }
        assert!(!book.fuels().contains_key(&item("stone")));
        for (full, empty) in [
            ("water_bucket", "bucket"),
            ("lava_bucket", "bucket"),
            ("milk_bucket", "bucket"),
            ("honey_bottle", "glass_bottle"),
            ("dragon_breath", "glass_bottle"),
        ] {
            assert_eq!(book.craft_remainder(item(full)), Some(item(empty)));
        }
        assert_eq!(book.craft_remainder(item("stone")), None);
        let sizes: Vec<(&str, usize)> = book
            .property_sets()
            .iter()
            .map(|(name, items)| (name.as_str(), items.len()))
            .collect();
        assert_eq!(
            sizes,
            [
                ("minecraft:blast_furnace_input", 62),
                ("minecraft:brewing_input", 3),
                ("minecraft:brewing_reagent", 21),
                ("minecraft:campfire_input", 9),
                ("minecraft:furnace_input", 163),
                ("minecraft:smithing_addition", 11),
                ("minecraft:smithing_base", 37),
                ("minecraft:smithing_template", 19),
                ("minecraft:smoker_input", 9),
            ]
        );
    }

    #[test]
    fn unlocks_match_the_advancements() {
        let book = recipe_book();
        let unlock = |name: &str| {
            let id = format!("minecraft:{name}");
            book.unlocks().iter().find(|u| u.recipe == id)
        };
        for (name, expected) in [
            ("oak_planks", "minecraft:oak_logs"),
            ("stick", "minecraft:planks"),
            ("cake", "minecraft:eggs"),
        ] {
            assert_eq!(tag(&unlock(name).unwrap().items[0]), expected, "{name}");
        }
        assert_eq!(items(&unlock("oak_wood").unwrap().items[0]), [163]);
        assert_eq!(items(&unlock("torch").unwrap().items[0]), [1037]);
        assert!(unlock("crafting_table").unwrap().tick);
        assert_eq!(unlock("chest").unwrap().slots_min, Some(10));
        assert!(unlock("oak_boat").unwrap().enter_water);
        let boats = book.unlocks().iter().filter(|u| u.enter_water).count();
        assert_eq!(boats, 11);
        let hidden: HashSet<&str> = book
            .recipes()
            .iter()
            .filter(|recipe| recipe.displays.is_empty())
            .map(|recipe| recipe.id.as_str())
            .collect();
        assert_eq!(hidden.len(), 24 + 279);
        assert!(
            book.unlocks()
                .iter()
                .all(|u| !hidden.contains(u.recipe.as_str()))
        );
    }

    fn sample(edit: impl FnOnce(&mut Value)) -> Result<RecipeBook, String> {
        let mut doc = json!({
            "game_version": "26.3", "server_jar_sha1": "0",
            "recipes": [
                {"id": "a", "type": "minecraft:crafting_shaped", "category": 3, "displays": [0],
                 "width": 2, "height": 1, "ingredients": [{"tag": "minecraft:planks"}],
                 "cells": [0, 0], "symmetric": true,
                 "result": {"item": 1, "count": 1, "components": {}}},
                {"id": "b", "type": "minecraft:crafting_special_bookcloning",
                 "source": {"items": [1372]}, "material": {"items": [1371]},
                 "min_generation": 0, "max_generation": 1,
                 "result": {"item": 1372, "count": 1, "components": {}}},
                {"id": "c", "type": "minecraft:crafting_special_firework_star",
                 "shapes": {"burst": {"items": [1]}}, "trail": {"items": [1]},
                 "twinkle": {"items": [1]}, "fuel": {"items": [1]}, "dye": {"items": [1]},
                 "result": {"item": 1394, "count": 1, "components": {}}}
            ],
            "fuels": [{"item": 1, "burn_normal": 2, "burn_fast": 1}],
            "craft_remainders": [], "property_sets": {},
            "unlocks": [{"recipe": "a", "items": [], "tick": true}]
        });
        edit(&mut doc);
        RecipeBook::parse(&doc.to_string())
    }

    #[test]
    fn incoherent_data_is_refused() {
        assert_eq!(sample(|_| {}).unwrap().recipes().len(), 3);
        let cases: [(&str, Value, &str); 18] = [
            ("/game_version", json!("26.4"), "version"),
            (
                "/recipes/0/ingredients/0",
                json!({"tag": "a:b"}),
                "tag d'objets",
            ),
            ("/recipes/0/ingredients/0", json!({"items": []}), "vide"),
            (
                "/recipes/0/ingredients/0",
                json!({"items": [99999]}),
                "objet inconnu",
            ),
            ("/recipes/0/result/item", json!(0), "objet inconnu"),
            ("/recipes/0/result/count", json!(65), "quantité"),
            (
                "/recipes/0/result/components",
                json!({"minecraft:damage": 1}),
                "minecraft:damage",
            ),
            (
                "/recipes/0/result/components",
                json!({"minecraft:suspicious_stew_effects": [{"id": "x", "duration": 1}]}),
                "effet inconnu",
            ),
            ("/recipes/0/cells", json!([0, 1]), "case"),
            ("/recipes/0/cells", json!([0, -1]), "symétrie"),
            ("/recipes/0/width", json!(4), "dimensions"),
            ("/recipes/0/displays", json!([1]), "affichages"),
            ("/recipes/0/id", json!("bb"), "après"),
            ("/recipes/1/max_generation", json!(3), "générations"),
            ("/recipes/2/shapes", json!({"cube": {"items": [1]}}), "cube"),
            (
                "/recipes/2/type",
                json!("minecraft:autre"),
                "minecraft:autre",
            ),
            ("/fuels/0/burn_fast", json!(0), "combustible"),
            ("/unlocks/0/recipe", json!("z"), "déblocage"),
        ];
        for (path, value, expected) in cases {
            let error = sample(|doc| *doc.pointer_mut(path).unwrap() = value).unwrap_err();
            assert!(error.contains(expected), "{path}: {error}");
        }
    }
}
