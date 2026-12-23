use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::LazyLock;

use crate::blocks::{block_states_of_name, item_id_of_name};
use crate::play::ItemStack;
use crate::recipes::{CookingRecipe, Recipe, RecipeKind, RecipeResult, recipe_book};
use crate::static_registries::{BLOCK_ENTITY_TYPE_REGISTRY, static_registry_id};

pub const FURNACE_SLOTS: usize = 3;
pub const FURNACE_INPUT: usize = 0;
pub const FURNACE_FUEL: usize = 1;
pub const FURNACE_OUTPUT: usize = 2;
pub const FURNACE_BLOCKS: [&str; 3] = [
    "minecraft:furnace",
    "minecraft:blast_furnace",
    "minecraft:smoker",
];

const DEFAULT_COOK_TOTAL: i32 = 200;
const OUTPUT_LIMIT: i32 = 64;
const COOLING: i32 = 2;
const SLOWEST: i32 = 1;
const FASTEST: i32 = 2;

pub type RecipesUsed = BTreeMap<&'static str, i32>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FurnaceKind {
    Furnace,
    BlastFurnace,
    Smoker,
}

struct FurnaceTable {
    kind: FurnaceKind,
    states: Range<i32>,
    block_entity_type: i32,
    inputs: &'static [i32],
    recipes: HashMap<i32, (&'static str, &'static CookingRecipe)>,
}

fn table(kind: FurnaceKind) -> FurnaceTable {
    let (name, inputs) = match kind {
        FurnaceKind::Furnace => (FURNACE_BLOCKS[0], "minecraft:furnace_input"),
        FurnaceKind::BlastFurnace => (FURNACE_BLOCKS[1], "minecraft:blast_furnace_input"),
        FurnaceKind::Smoker => (FURNACE_BLOCKS[2], "minecraft:smoker_input"),
    };
    let mut recipes = HashMap::new();
    for recipe in recipe_book().recipes() {
        let Some(cooking) = kind.cooking(recipe) else {
            continue;
        };
        for &item in cooking.ingredient.items() {
            recipes.entry(item).or_insert((recipe.id.as_str(), cooking));
        }
    }
    FurnaceTable {
        kind,
        states: block_states_of_name(name)
            .unwrap_or_else(|| panic!("fourneau {name} absent de blocks.json")),
        block_entity_type: static_registry_id(BLOCK_ENTITY_TYPE_REGISTRY, name).unwrap_or_else(
            || {
                panic!(
                    "type de block entity {name} absent du registre {BLOCK_ENTITY_TYPE_REGISTRY}"
                )
            },
        ),
        inputs: recipe_book()
            .property_sets()
            .get(inputs)
            .unwrap_or_else(|| panic!("ensemble {inputs} absent de crafting.json")),
        recipes,
    }
}

static TABLES: LazyLock<[FurnaceTable; 3]> = LazyLock::new(|| FurnaceKind::ALL.map(table));

struct Buckets {
    wet_sponge: i32,
    empty: i32,
    water: i32,
}

static BUCKETS: LazyLock<Buckets> = LazyLock::new(|| {
    let id = |name: &str| {
        item_id_of_name(name).unwrap_or_else(|| panic!("objet {name} absent de blocks.json"))
    };
    Buckets {
        wet_sponge: id("minecraft:wet_sponge"),
        empty: id("minecraft:bucket"),
        water: id("minecraft:water_bucket"),
    }
});

impl FurnaceKind {
    pub(crate) const ALL: [FurnaceKind; 3] = [
        FurnaceKind::Furnace,
        FurnaceKind::BlastFurnace,
        FurnaceKind::Smoker,
    ];

    pub(crate) fn states(self) -> Range<i32> {
        self.table().states.clone()
    }

    pub fn of_state(state: i32) -> Option<Self> {
        TABLES
            .iter()
            .find(|table| table.states.contains(&state))
            .map(|table| table.kind)
    }

    pub fn of_block_entity_type(ty: i32) -> Option<Self> {
        TABLES
            .iter()
            .find(|table| table.block_entity_type == ty)
            .map(|table| table.kind)
    }

    fn table(self) -> &'static FurnaceTable {
        &TABLES[self as usize]
    }

    pub fn block_entity_type(self) -> i32 {
        self.table().block_entity_type
    }

    pub fn takes_input(self, item: i32) -> bool {
        self.table().inputs.contains(&item)
    }

    pub fn takes_fuel(self, item: i32) -> bool {
        self.burn_time(item) > 0
    }

    fn cooking(self, recipe: &'static Recipe) -> Option<&'static CookingRecipe> {
        match (&recipe.kind, self) {
            (RecipeKind::Smelting(cooking), FurnaceKind::Furnace)
            | (RecipeKind::Blasting(cooking), FurnaceKind::BlastFurnace)
            | (RecipeKind::Smoking(cooking), FurnaceKind::Smoker) => Some(cooking),
            _ => None,
        }
    }

    pub fn cooks(self, recipe: &'static Recipe) -> bool {
        self.cooking(recipe).is_some()
    }

    pub(crate) fn recipe_id(self, id: &str) -> Option<&'static str> {
        let recipe = recipe_book().recipe(id)?;
        self.cooking(recipe).map(|_| recipe.id.as_str())
    }

    pub fn fuel_limit(self, item: i32) -> i32 {
        if self.takes_fuel(item) {
            i32::MAX
        } else {
            i32::from(item == BUCKETS.empty)
        }
    }

    fn recipe(self, item: i32) -> Option<(&'static str, &'static CookingRecipe)> {
        self.table().recipes.get(&item).copied()
    }

    pub fn result_of(self, item: i32) -> Option<&'static RecipeResult> {
        self.recipe(item).map(|(_, cooking)| &cooking.result)
    }

    fn burn_time(self, item: i32) -> i32 {
        recipe_book()
            .fuels()
            .get(&item)
            .map_or(0, |fuel| match self {
                FurnaceKind::Furnace => fuel.burn_normal,
                FurnaceKind::BlastFurnace | FurnaceKind::Smoker => fuel.burn_fast,
            })
    }

    fn speed(self) -> i32 {
        match self {
            FurnaceKind::Furnace => SLOWEST,
            FurnaceKind::BlastFurnace | FurnaceKind::Smoker => FASTEST,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cooking {
    pub lit_remaining: i32,
    pub lit_total: i32,
    pub cook_time: i32,
    pub cook_total: i32,
    pub speed: i32,
}

impl Cooking {
    const COLD: Cooking = Cooking {
        lit_remaining: 0,
        lit_total: 0,
        cook_time: 0,
        cook_total: 0,
        speed: SLOWEST,
    };

    pub fn is_valid(&self) -> bool {
        let shown = [
            self.lit_remaining,
            self.lit_total,
            self.cook_time,
            self.cook_total,
        ];
        shown.iter().all(|value| i16::try_from(*value).is_ok())
            && shown.iter().all(|value| *value >= 0)
            && (SLOWEST..=FASTEST).contains(&self.speed)
    }

    pub fn shown(&self) -> [i16; 4] {
        [
            self.lit_remaining,
            self.lit_total,
            self.cook_time,
            self.cook_total,
        ]
        .map(|value| value as i16)
    }

    fn duration(&self, recipe: &CookingRecipe) -> i32 {
        (recipe.cooking_time + self.speed - 1) / self.speed
    }

    fn rescale(&mut self, cook_total: i32) {
        if self.cook_total > 0 {
            let ratio = self.cook_time as f32 / self.cook_total as f32;
            self.cook_time = (ratio * cook_total as f32).ceil() as i32;
            self.cook_total = cook_total;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Furnace {
    pub kind: FurnaceKind,
    pub cooking: Cooking,
    pub recipes_used: RecipesUsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FurnaceTick {
    pub changed: bool,
    pub lit: Option<bool>,
}

fn item_of(stack: &ItemStack) -> Option<i32> {
    match stack {
        ItemStack::Item { count, item, .. } if *count > 0 => Some(*item),
        _ => None,
    }
}

fn take_one(stack: &mut ItemStack) {
    if let ItemStack::Item { count, .. } = stack {
        *count -= 1;
        if *count <= 0 {
            *stack = ItemStack::Empty;
        }
    }
}

fn output_with(recipe: &CookingRecipe, output: &ItemStack) -> Option<ItemStack> {
    let result = &recipe.result;
    let count = match output {
        ItemStack::Item {
            count,
            item,
            components,
        } if *count > 0 => {
            let limit = components.max_stack_size(*item).min(OUTPUT_LIMIT);
            let fits = *item == result.item
                && *components == result.components
                && count + result.count <= limit;
            fits.then_some(count + result.count)?
        }
        _ => result.count,
    };
    Some(ItemStack::with_components(
        result.item,
        count,
        result.components.clone(),
    ))
}

impl Furnace {
    pub fn new(kind: FurnaceKind) -> Self {
        Furnace {
            kind,
            cooking: Cooking::COLD,
            recipes_used: RecipesUsed::new(),
        }
    }

    pub(crate) fn input_replaced(&mut self, stack: &ItemStack) {
        let recipe = item_of(stack).and_then(|item| self.kind.recipe(item));
        self.cooking.cook_time = 0;
        self.cooking.cook_total = recipe.map_or(DEFAULT_COOK_TOTAL, |(_, recipe)| {
            self.cooking.duration(recipe)
        });
    }

    pub(crate) fn tick(&mut self, slots: &mut [ItemStack]) -> FurnaceTick {
        let before = self.cooking;
        let was_lit = before.lit_remaining > 0;
        if was_lit {
            self.cooking.lit_remaining -= 1;
        }
        let ready =
            item_of(&slots[FURNACE_FUEL]).is_some() && item_of(&slots[FURNACE_INPUT]).is_some();
        let mut moved = false;
        if self.cooking.lit_remaining > 0 || ready {
            moved = self.cook(slots);
        } else if self.cooking.cook_time > 0 {
            self.cooking.cook_time =
                (self.cooking.cook_time - COOLING).clamp(0, self.cooking.cook_total);
        }
        let lit = self.cooking.lit_remaining > 0;
        FurnaceTick {
            changed: moved || self.cooking != before,
            lit: (was_lit != lit).then_some(lit),
        }
    }

    fn cook(&mut self, slots: &mut [ItemStack]) -> bool {
        let Some(input) = item_of(&slots[FURNACE_INPUT]) else {
            self.cooking.cook_time = 0;
            return false;
        };
        let Some((id, recipe)) = self.kind.recipe(input) else {
            return false;
        };
        let Some(output) = output_with(recipe, &slots[FURNACE_OUTPUT]) else {
            self.cooking.cook_time = 0;
            return false;
        };
        let kindled = self.cooking.lit_remaining == 0;
        if kindled && !self.kindle(&mut slots[FURNACE_FUEL], recipe) {
            self.cooking.cook_time = 0;
            return false;
        }
        self.cooking.cook_time += 1;
        if self.cooking.cook_time < self.cooking.cook_total {
            return kindled;
        }
        self.cooking.cook_time = 0;
        self.cooking.cook_total = self.cooking.duration(recipe);
        slots[FURNACE_OUTPUT] = output;
        if input == BUCKETS.wet_sponge && item_of(&slots[FURNACE_FUEL]) == Some(BUCKETS.empty) {
            slots[FURNACE_FUEL] = ItemStack::new(BUCKETS.water, 1);
        }
        take_one(&mut slots[FURNACE_INPUT]);
        let used = self.recipes_used.entry(id).or_insert(0);
        *used = used.saturating_add(1);
        true
    }

    fn kindle(&mut self, fuel: &mut ItemStack, recipe: &CookingRecipe) -> bool {
        let item = item_of(fuel);
        let burn_time = item.map_or(0, |item| self.kind.burn_time(item));
        self.cooking.lit_remaining = burn_time;
        self.cooking.lit_total = burn_time;
        self.cooking.speed = if burn_time > 0 {
            self.kind.speed()
        } else {
            SLOWEST
        };
        self.cooking.rescale(self.cooking.duration(recipe));
        if burn_time == 0 {
            return false;
        }
        take_one(fuel);
        if *fuel == ItemStack::Empty
            && let Some(left) = item.and_then(|item| recipe_book().craft_remainder(item))
        {
            *fuel = ItemStack::new(left, 1);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::component_shape::component_type_id;
    use crate::components::ItemComponents;

    const CASES: &str = include_str!("../../../tests-data/furnace.json");

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn kind_of(block: &str) -> FurnaceKind {
        let name = format!("minecraft:{block}");
        FurnaceKind::of_state(block_states_of_name(&name).unwrap().start).unwrap()
    }

    fn named() -> ItemComponents {
        ItemComponents::EMPTY
            .with(
                component_type_id("minecraft:custom_name").unwrap(),
                vec![8, 0, 1, b'x'],
            )
            .unwrap()
    }

    fn slots(items: &Value) -> [ItemStack; FURNACE_SLOTS] {
        let mut slots = [const { ItemStack::Empty }; FURNACE_SLOTS];
        for entry in items.as_array().unwrap() {
            let components = if entry.get(3).is_some() {
                named()
            } else {
                ItemComponents::EMPTY
            };
            slots[entry[0].as_u64().unwrap() as usize] = ItemStack::with_components(
                id(entry[1].as_str().unwrap()),
                entry[2].as_i64().unwrap() as i32,
                components,
            );
        }
        slots
    }

    fn cooking(values: &[Value]) -> Cooking {
        let at = |index: usize| values[index].as_i64().unwrap() as i32;
        Cooking {
            lit_remaining: at(0),
            lit_total: at(1),
            cook_time: at(2),
            cook_total: at(3),
            speed: values[4].as_f64().unwrap() as i32,
        }
    }

    fn used(counts: &Value) -> RecipesUsed {
        counts
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, count)| {
                let recipe = recipe_book().recipe(&format!("minecraft:{name}")).unwrap();
                (recipe.id.as_str(), count.as_i64().unwrap() as i32)
            })
            .collect()
    }

    #[test]
    fn every_measured_furnace_is_reproduced() {
        let data: Value = serde_json::from_str(CASES).unwrap();
        let cases = data["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 1267);
        for case in cases {
            let mut furnace = Furnace::new(kind_of(case["block"].as_str().unwrap()));
            furnace.cooking = cooking(case["start"].as_array().unwrap());
            let mut slots = slots(&case["items"]);
            let mut lit = case["lit"].as_bool().unwrap();
            let mut now = 0;
            for seen in case["ticks"].as_array().unwrap() {
                let seen = seen.as_array().unwrap();
                while now < seen[0].as_i64().unwrap() {
                    lit = furnace.tick(&mut slots).lit.unwrap_or(lit);
                    now += 1;
                }
                let place = format!("{}, tick {now}", case["name"]);
                assert_eq!(furnace.cooking, cooking(&seen[1..]), "{place}");
                assert_eq!(lit, seen[6].as_bool().unwrap(), "{place}");
                assert_eq!(slots, self::slots(&seen[7]), "{place}");
                assert_eq!(furnace.recipes_used, used(&seen[8]), "{place}");
            }
        }
    }

    #[test]
    fn an_idle_furnace_reports_no_change() {
        let still = |items: &[(usize, &str)]| {
            let mut furnace = Furnace::new(FurnaceKind::Furnace);
            let mut slots = [const { ItemStack::Empty }; FURNACE_SLOTS];
            for &(slot, name) in items {
                slots[slot] = ItemStack::new(id(name), 1);
            }
            furnace.tick(&mut slots)
        };
        let nothing = FurnaceTick {
            changed: false,
            lit: None,
        };
        assert_eq!(still(&[]), nothing);
        assert_eq!(still(&[(FURNACE_FUEL, "coal")]), nothing);
        assert_eq!(still(&[(FURNACE_INPUT, "raw_iron")]), nothing);
        assert_eq!(
            still(&[(FURNACE_INPUT, "diamond"), (FURNACE_FUEL, "coal")]),
            nothing
        );
        assert_eq!(
            still(&[(FURNACE_INPUT, "raw_iron"), (FURNACE_FUEL, "coal")]),
            FurnaceTick {
                changed: true,
                lit: Some(true),
            }
        );
    }

    #[test]
    fn a_new_input_restarts_the_cooking() {
        let mut furnace = Furnace::new(FurnaceKind::BlastFurnace);
        furnace.input_replaced(&ItemStack::new(id("raw_iron"), 4));
        assert_eq!(
            (furnace.cooking.cook_time, furnace.cooking.cook_total),
            (0, 200)
        );
        furnace.cooking.speed = 2;
        furnace.cooking.cook_time = 42;
        furnace.input_replaced(&ItemStack::new(id("raw_gold"), 1));
        assert_eq!(
            (furnace.cooking.cook_time, furnace.cooking.cook_total),
            (0, 100)
        );
        furnace.input_replaced(&ItemStack::new(id("stone"), 1));
        assert_eq!(furnace.cooking.cook_total, 200);
        furnace.input_replaced(&ItemStack::new(id("raw_gold"), 1));
        furnace.input_replaced(&ItemStack::Empty);
        assert_eq!(furnace.cooking.cook_total, 200);
    }

    #[test]
    fn every_input_and_fuel_belongs_to_its_furnace() {
        for (kind, inputs) in [
            (FurnaceKind::Furnace, 163),
            (FurnaceKind::BlastFurnace, 62),
            (FurnaceKind::Smoker, 9),
        ] {
            assert_eq!(kind.table().inputs.len(), inputs);
            for item in &kind.table().recipes {
                assert!(kind.takes_input(*item.0));
            }
        }
        assert!(FurnaceKind::Smoker.takes_fuel(id("lava_bucket")));
        assert!(!FurnaceKind::Furnace.takes_fuel(id("bucket")));
        let limits =
            ["coal", "bucket", "stone"].map(|name| FurnaceKind::Smoker.fuel_limit(id(name)));
        assert_eq!(limits, [i32::MAX, 1, 0]);
    }

    #[test]
    fn blocks_and_block_entities_name_the_same_furnace() {
        for (state, ty, kind) in [
            (6883, 0, FurnaceKind::Furnace),
            (6890, 0, FurnaceKind::Furnace),
            (24119, 28, FurnaceKind::BlastFurnace),
            (24118, 27, FurnaceKind::Smoker),
        ] {
            assert_eq!(FurnaceKind::of_state(state), Some(kind));
            assert_eq!(FurnaceKind::of_block_entity_type(ty), Some(kind));
            assert_eq!(kind.block_entity_type(), ty);
        }
        assert_eq!(FurnaceKind::of_state(6891), None);
        assert_eq!(FurnaceKind::of_block_entity_type(1), None);
    }
}
