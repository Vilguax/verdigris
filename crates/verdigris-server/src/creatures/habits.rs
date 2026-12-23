use super::drives::{
    Avenge, Batter, Brawl, Court, Crave, Flee, Game, Gape, Graze, Joust, Lure, Lurk, PATIENCE,
    Panic, Pounce, Shelter, Stalk, Stomp, Stroll, Swell, Swim, Trail, Volley, Watch,
};
use super::footing::{Footing, Reluctance};
use super::urges::Urge;

const LONGEST_DROP: i32 = 3;
const WATCH_RANGE: f64 = 6.0;
const FAR_WATCH_RANGE: f64 = 8.0;
const COW_FOOD: Lure = Lure::Tag("minecraft:cow_food");
const PIG_FOOD: Lure = Lure::Tag("minecraft:pig_food");
const SHEEP_FOOD: Lure = Lure::Tag("minecraft:sheep_food");
const ZOMBIES: &[&str] = &["minecraft:zombie", "minecraft:husk"];
const VILLAGERS: Game = Game::Beasts(
    &["minecraft:villager", "minecraft:wandering_trader"],
    |_| true,
);
const GOLEMS: Game = Game::Beasts(&["minecraft:iron_golem"], |_| true);
const HATCHLINGS: Game = Game::Beasts(&["minecraft:turtle"], |turtle| {
    turtle.is_young() && turtle.water <= 0.0
});
const ARMADILLOS: &[&str] = &["minecraft:armadillo"];
const OCELOTS: &[&str] = &["minecraft:ocelot"];
const CATS: &[&str] = &["minecraft:cat"];
const WOLVES: &[&str] = &["minecraft:wolf"];
const CHICKEN_FOOD: Lure = Lure::Tag("minecraft:chicken_food");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Boon {
    Nothing,
    Milk,
    Fleece,
    Ride,
    Spark,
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
    pub(crate) rallies: bool,
    pub(crate) spares_eggs: bool,
    pub(crate) spreads_fire: bool,
    pub(crate) arachnid: bool,
    pub(crate) swells: bool,
    pub(crate) freezes: bool,
    pub(crate) archer: bool,
    pub(crate) shuns: Option<Lure>,
    pub(crate) prefers: Option<Lure>,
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
    rallies: false,
    spares_eggs: false,
    spreads_fire: false,
    arachnid: false,
    swells: false,
    freezes: false,
    archer: false,
    shuns: None,
    prefers: None,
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
    rallies: true,
    spares_eggs: true,
    spreads_fire: true,
    shuns: Some(Lure::Item("minecraft:glow_ink_sac")),
    hunts: || {
        vec![
            (1, Avenge::new(ZOMBIES).into()),
            (2, Stalk::new(Game::Players, Some(PATIENCE)).into()),
            (3, Stalk::new(VILLAGERS, None).into()),
            (3, Stalk::new(GOLEMS, Some(PATIENCE)).into()),
            (5, Stalk::new(HATCHLINGS, Some(PATIENCE)).into()),
        ]
    },
    urges: || {
        vec![
            (4, Stomp::new(1.0).into()),
            (8, Watch::new(FAR_WATCH_RANGE).into()),
            (8, Gape::default().into()),
            (2, Joust::new(1.0).into()),
            (3, Brawl::new(1.0).into()),
            (7, Stroll::new(1.0).into()),
            (1, Batter::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static SPIDER: Habits = Habits {
    reluctance: Reluctance::COMMON,
    food: None,
    arachnid: true,
    hunts: || {
        vec![
            (1, Avenge::new(&[]).into()),
            (2, Stalk::in_the_dark(Game::Players).into()),
            (3, Stalk::in_the_dark(GOLEMS).into()),
        ]
    },
    urges: || {
        vec![
            (1, Swim.into()),
            (2, Flee::new(ARMADILLOS).into()),
            (3, Pounce.into()),
            (4, Brawl::dogged(1.0).into()),
            (5, Stroll::new(0.8).into()),
            (6, Watch::new(FAR_WATCH_RANGE).into()),
            (6, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static CREEPER: Habits = Habits {
    reluctance: Reluctance::COMMON,
    food: None,
    boon: Boon::Spark,
    swells: true,
    hunts: || {
        vec![
            (1, Stalk::new(Game::Players, Some(PATIENCE)).into()),
            (2, Avenge::new(&[]).into()),
        ]
    },
    urges: || {
        vec![
            (1, Swim.into()),
            (2, Swell::default().into()),
            (3, Flee::new(OCELOTS).into()),
            (3, Flee::new(CATS).into()),
            (4, Brawl::feigned(1.0).into()),
            (5, Stroll::new(0.8).into()),
            (6, Watch::new(FAR_WATCH_RANGE).into()),
            (6, Gape::default().into()),
        ]
    },
    ..ANIMAL
};

pub(crate) static SKELETON: Habits = Habits {
    floats: false,
    reluctance: Reluctance::COMMON,
    food: None,
    freezes: true,
    archer: true,
    shuns: Some(Lure::Tag("minecraft:spears")),
    prefers: Some(Lure::Tag("minecraft:skeleton_preferred_weapons")),
    hunts: || {
        vec![
            (1, Avenge::new(&[]).into()),
            (2, Stalk::new(Game::Players, Some(PATIENCE)).into()),
            (3, Stalk::new(GOLEMS, Some(PATIENCE)).into()),
            (3, Stalk::new(HATCHLINGS, Some(PATIENCE)).into()),
        ]
    },
    urges: || {
        vec![
            (2, Lurk.into()),
            (3, Shelter::new(1.0).into()),
            (3, Flee::new(WOLVES).into()),
            (5, Stroll::new(1.0).into()),
            (6, Watch::new(FAR_WATCH_RANGE).into()),
            (6, Gape::default().into()),
            (4, Volley::new(1.0).into()),
            (4, Brawl::steady(1.2).into()),
        ]
    },
    ..ANIMAL
};
