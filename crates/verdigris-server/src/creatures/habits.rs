use super::drives::{Court, Crave, Gape, Graze, Lure, Panic, Stroll, Swim, Trail, Watch};
use super::footing::{Footing, Reluctance};
use super::urges::Urge;

const LONGEST_DROP: i32 = 3;
const WATCH_RANGE: f64 = 6.0;
const FAR_WATCH_RANGE: f64 = 8.0;
const COW_FOOD: Lure = Lure::Tag("minecraft:cow_food");
const PIG_FOOD: Lure = Lure::Tag("minecraft:pig_food");
const SHEEP_FOOD: Lure = Lure::Tag("minecraft:sheep_food");
const CHICKEN_FOOD: Lure = Lure::Tag("minecraft:chicken_food");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Boon {
    Nothing,
    Milk,
    Fleece,
    Ride,
}

#[derive(Debug)]
pub(crate) struct Habits {
    pub(crate) longest_drop: i32,
    pub(crate) floats: bool,
    pub(crate) reluctance: Reluctance,
    pub(crate) lays: bool,
    pub(crate) food: Option<Lure>,
    pub(crate) boon: Boon,
    pub(crate) turns: bool,
    pub(crate) hunts: fn() -> Vec<(i32, Urge)>,
    pub(crate) urges: fn() -> Vec<(i32, Urge)>,
}

const ANIMAL: Habits = Habits {
    longest_drop: LONGEST_DROP,
    floats: true,
    reluctance: Reluctance::ANIMAL,
    lays: false,
    food: Some(COW_FOOD),
    boon: Boon::Nothing,
    turns: false,
    hunts: Vec::new,
    urges: Vec::new,
};

pub(crate) static COW: Habits = Habits {
    boon: Boon::Milk,
    urges: || {
        vec![
            (0, Swim.into()),
            (1, Panic::new(2.0).into()),
            (2, Court::new(1.0).into()),
            (3, Crave::new(1.25, COW_FOOD).into()),
            (4, Trail::new(1.25).into()),
            (5, Stroll::new(1.0).into()),
            (6, Watch::new(WATCH_RANGE).into()),
            (7, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static PIG: Habits = Habits {
    food: Some(PIG_FOOD),
    boon: Boon::Ride,
    urges: || {
        let stick = Lure::Item("minecraft:carrot_on_a_stick");
        vec![
            (0, Swim.into()),
            (1, Panic::new(1.25).into()),
            (3, Court::new(1.0).into()),
            (4, Crave::new(1.2, stick).into()),
            (4, Crave::new(1.2, PIG_FOOD).into()),
            (5, Trail::new(1.1).into()),
            (6, Stroll::new(1.0).into()),
            (7, Watch::new(WATCH_RANGE).into()),
            (8, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static SHEEP: Habits = Habits {
    food: Some(SHEEP_FOOD),
    boon: Boon::Fleece,
    urges: || {
        vec![
            (0, Swim.into()),
            (1, Panic::new(1.25).into()),
            (2, Court::new(1.0).into()),
            (3, Crave::new(1.1, SHEEP_FOOD).into()),
            (4, Trail::new(1.1).into()),
            (5, Graze::default().into()),
            (6, Stroll::new(1.0).into()),
            (7, Watch::new(WATCH_RANGE).into()),
            (8, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static CHICKEN: Habits = Habits {
    reluctance: Reluctance::ANIMAL.but(Footing::Water, 0.0),
    lays: true,
    food: Some(CHICKEN_FOOD),
    urges: || {
        vec![
            (0, Swim.into()),
            (1, Panic::new(1.4).into()),
            (2, Court::new(1.0).into()),
            (3, Crave::new(1.0, CHICKEN_FOOD).into()),
            (4, Trail::new(1.1).into()),
            (5, Stroll::new(1.0).into()),
            (6, Watch::new(WATCH_RANGE).into()),
            (7, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static ZOMBIE: Habits = Habits {
    floats: false,
    reluctance: Reluctance::COMMON,
    food: None,
    turns: true,
    urges: || {
        vec![
            (8, Watch::new(FAR_WATCH_RANGE).into()),
            (8, Gape::default().into()),
            (7, Stroll::new(1.0).into()),
        ]
    },
    ..ANIMAL
};
