use std::sync::OnceLock;

use crate::feature::error::{FeatureError, strip_ns};
use crate::feature::palette::{default_state_id, fluid_ids, physics_of_state, state_count};
use crate::feature::placement::Pos;
use crate::feature::region::Region;
use crate::feature::states::{StateSet, block_name, property};

mod tall;

const HERE: Pos = (0, 0, 0);
const BELOW: Pos = (0, -1, 0);
const ABOVE: Pos = (0, 1, 0);
const SIDES: [Pos; 4] = [(0, 0, -1), (1, 0, 0), (0, 0, 1), (-1, 0, 0)];

const SOURCE_AMOUNT: u8 = 8;
const SHADE_LIMIT: u8 = 13;
const FULL_SNOW_LAYERS: &str = "8";

const VEGETATION: &[&str] = &[
    "acacia_sapling",
    "allium",
    "azure_bluet",
    "birch_sapling",
    "blue_orchid",
    "bush",
    "cherry_sapling",
    "closed_eyeblossom",
    "cornflower",
    "dandelion",
    "dark_oak_sapling",
    "fern",
    "firefly_bush",
    "jungle_sapling",
    "lily_of_the_valley",
    "oak_sapling",
    "orange_tulip",
    "oxeye_daisy",
    "pale_oak_sapling",
    "pink_petals",
    "pink_tulip",
    "poplar_sapling",
    "poppy",
    "red_shrub",
    "red_tulip",
    "short_grass",
    "spruce_sapling",
    "sweet_berry_bush",
    "white_tulip",
    "wildflowers",
];

const DRY_VEGETATION: &[&str] = &["dead_bush", "short_dry_grass", "tall_dry_grass"];

const TALL_PLANTS: &[&str] = &[
    "large_fern",
    "lilac",
    "peony",
    "rose_bush",
    "sunflower",
    "tall_grass",
];

const ON_STURDY_TOP: &[&str] = &[
    "brain_coral",
    "brain_coral_fan",
    "bubble_coral",
    "bubble_coral_fan",
    "fire_coral",
    "fire_coral_fan",
    "horn_coral",
    "horn_coral_fan",
    "leaf_litter",
    "tube_coral",
    "tube_coral_fan",
];

const WALL_CORALS: &[&str] = &[
    "brain_coral_wall_fan",
    "bubble_coral_wall_fan",
    "fire_coral_wall_fan",
    "horn_coral_wall_fan",
    "tube_coral_wall_fan",
];

const ANYWHERE: &[&str] = &[
    "basalt",
    "brain_coral_block",
    "bubble_coral_block",
    "fire_coral_block",
    "horn_coral_block",
    "melon",
    "potent_sulfur",
    "pumpkin",
    "sculk_catalyst",
    "sculk_shrieker",
    "sulfur",
    "tube_coral_block",
    "tuff",
];

type Condition = (Pos, StateSet);

struct Way {
    conditions: Vec<Condition>,
    in_shade: bool,
}

struct Rule {
    ways: Vec<Way>,
}

impl Way {
    fn of(conditions: Vec<Condition>) -> Self {
        Self {
            conditions,
            in_shade: false,
        }
    }
}

impl Rule {
    fn all(conditions: Vec<Condition>) -> Self {
        Self {
            ways: vec![Way::of(conditions)],
        }
    }

    fn at(offset: Pos, states: StateSet) -> Self {
        Self::all(vec![(offset, states)])
    }
}

struct Rules {
    rules: Vec<Rule>,
    by_state: Vec<Option<u16>>,
}

fn sturdy(face: &str, direction: &str) -> StateSet {
    StateSet::of(|s| physics_of_state(s).face(face, direction))
}

fn fluid_in(tag: &str) -> StateSet {
    let fluids = fluid_ids(tag);
    StateSet::of(|s| fluids.contains(&physics_of_state(s).fluid))
}

fn half_of(name: &str, half: &str) -> StateSet {
    StateSet::of(|s| strip_ns(block_name(s)) == name && property(s, "half") == Some(half))
}

fn opposite(direction: &str) -> Option<(Pos, &'static str)> {
    match direction {
        "north" => Some(((0, 0, 1), "north")),
        "south" => Some(((0, 0, -1), "south")),
        "west" => Some(((1, 0, 0), "west")),
        "east" => Some(((-1, 0, 0), "east")),
        _ => None,
    }
}

impl Rules {
    fn build() -> Result<Self, FeatureError> {
        let mut out = Self {
            rules: Vec::new(),
            by_state: vec![None; state_count()],
        };
        let vegetation = StateSet::blocks(&["#supports_vegetation"])?;
        let top = sturdy("sturdy_full", "up");

        out.add(ANYWHERE, |_| true, Rule::all(Vec::new()));
        out.add(VEGETATION, |_| true, Rule::at(BELOW, vegetation.clone()));
        out.add(
            DRY_VEGETATION,
            |_| true,
            Rule::at(BELOW, StateSet::blocks(&["#supports_dry_vegetation"])?),
        );
        out.add(ON_STURDY_TOP, |_| true, Rule::at(BELOW, top.clone()));
        out.add(
            TALL_PLANTS,
            |s| property(s, "half") == Some("lower"),
            Rule::at(BELOW, vegetation.clone()),
        );
        for name in TALL_PLANTS
            .iter()
            .chain(&["small_dripleaf", "tall_seagrass"])
        {
            out.add(
                &[name],
                |s| property(s, "half") == Some("upper"),
                Rule::at(BELOW, half_of(name, "lower")),
            );
        }
        for direction in ["north", "south", "west", "east"] {
            if let Some((back, face)) = opposite(direction) {
                out.add(
                    WALL_CORALS,
                    |s| property(s, "facing") == Some(direction),
                    Rule::at(back, sturdy("sturdy_full", face)),
                );
            }
        }
        out.add(
            &["azalea", "flowering_azalea"],
            |_| true,
            Rule::at(BELOW, StateSet::blocks(&["#supports_azalea"])?),
        );
        out.add(
            &["mangrove_propagule"],
            |s| property(s, "hanging") == Some("false"),
            Rule::at(BELOW, StateSet::blocks(&["#supports_mangrove_propagule"])?),
        );
        out.add(
            &["mangrove_propagule"],
            |s| property(s, "hanging") == Some("true"),
            Rule::at(
                ABOVE,
                StateSet::blocks(&["#supports_hanging_mangrove_propagule"])?,
            ),
        );
        out.add(
            &["brown_mushroom", "red_mushroom"],
            |_| true,
            Rule {
                ways: vec![
                    Way::of(vec![(
                        BELOW,
                        StateSet::blocks(&["#overrides_mushroom_light_requirement"])?,
                    )]),
                    Way {
                        conditions: vec![(
                            BELOW,
                            StateSet::of(|s| physics_of_state(s).is_solid_render()),
                        )],
                        in_shade: true,
                    },
                ],
            },
        );
        out.add(&["sugar_cane"], |_| true, sugar_cane()?);
        out.add(&["cactus"], |_| true, cactus()?);
        out.add(
            &["cactus_flower"],
            |_| true,
            Rule::at(
                BELOW,
                StateSet::blocks(&["#support_override_cactus_flower"])?
                    .or(&sturdy("sturdy_center", "up")),
            ),
        );
        out.add(
            &["lily_pad"],
            |_| true,
            Rule::all(vec![
                (
                    BELOW,
                    StateSet::blocks(&["#supports_lily_pad"])?
                        .or(&fluid_in("minecraft:supports_lily_pad")),
                ),
                (HERE, StateSet::of(|s| physics_of_state(s).fluid == 0)),
            ]),
        );
        out.add(
            &["sea_pickle"],
            |_| true,
            Rule::at(
                BELOW,
                top.clone().or(&sturdy("collision_face_nonempty", "up")),
            ),
        );
        out.add(
            &["moss_carpet"],
            |_| true,
            Rule::at(BELOW, StateSet::of(|s| !physics_of_state(s).is_air())),
        );
        out.add(
            &["spore_blossom"],
            |_| true,
            Rule::all(vec![
                (ABOVE, sturdy("sturdy_center", "down")),
                (
                    HERE,
                    StateSet::of(|_| true).without(&fluid_in("minecraft:water")),
                ),
            ]),
        );
        out.add(
            &["kelp", "kelp_plant"],
            |_| true,
            Rule::at(
                BELOW,
                top.clone()
                    .or(&StateSet::blocks(&["kelp", "kelp_plant"])?)
                    .without(&StateSet::blocks(&["#cannot_support_kelp"])?),
            ),
        );
        let seabed = top
            .clone()
            .without(&StateSet::blocks(&["#cannot_support_seagrass"])?);
        out.add(&["seagrass"], |_| true, Rule::at(BELOW, seabed.clone()));
        let water = fluid_in("minecraft:water");
        out.add(
            &["tall_seagrass"],
            |s| property(s, "half") == Some("lower"),
            Rule::all(vec![
                (BELOW, seabed),
                (
                    HERE,
                    StateSet::of(|s| {
                        water.contains(s) && physics_of_state(s).fluid_amount == SOURCE_AMOUNT
                    }),
                ),
            ]),
        );
        let source = default_state_id("water").map(|w| physics_of_state(w).fluid);
        out.add(
            &["small_dripleaf"],
            |s| property(s, "half") == Some("lower"),
            Rule {
                ways: vec![
                    Way::of(vec![(
                        BELOW,
                        StateSet::blocks(&["#supports_small_dripleaf"])?,
                    )]),
                    Way::of(vec![
                        (BELOW, vegetation),
                        (
                            HERE,
                            StateSet::of(|s| Some(physics_of_state(s).fluid) == source),
                        ),
                    ]),
                ],
            },
        );
        out.add(
            &["snow"],
            |_| true,
            Rule::at(
                BELOW,
                StateSet::blocks(&["#support_override_snow_layer"])?
                    .or(&sturdy("collision_face_full", "up"))
                    .or(&StateSet::of(|s| {
                        strip_ns(block_name(s)) == "snow"
                            && property(s, "layers") == Some(FULL_SNOW_LAYERS)
                    }))
                    .without(&StateSet::blocks(&["#cannot_support_snow_layer"])?),
            ),
        );
        for name in [
            "crimson_fungus",
            "crimson_roots",
            "nether_sprouts",
            "warped_fungus",
            "warped_roots",
        ] {
            let tag = format!("#supports_{name}");
            out.add(
                &[name],
                |_| true,
                Rule::at(BELOW, StateSet::blocks(&[&tag])?),
            );
        }
        out.add(
            &["soul_fire"],
            |_| true,
            Rule::at(BELOW, StateSet::blocks(&["#soul_fire_base_blocks"])?),
        );
        tall::add(&mut out)?;
        Ok(out)
    }

    fn add(&mut self, names: &[&str], which: impl Fn(u32) -> bool, rule: Rule) {
        let index = self.rules.len() as u16;
        for (state, slot) in self.by_state.iter_mut().enumerate() {
            let state = state as u32;
            if names.contains(&strip_ns(block_name(state))) && which(state) {
                *slot = Some(index);
            }
        }
        self.rules.push(rule);
    }
}

fn sugar_cane() -> Result<Rule, FeatureError> {
    let ground = StateSet::blocks(&["#supports_sugar_cane"])?;
    let damp = StateSet::blocks(&["#supports_sugar_cane_adjacently"])?
        .or(&fluid_in("minecraft:supports_sugar_cane_adjacently"));
    let mut ways = vec![Way::of(vec![(BELOW, StateSet::blocks(&["sugar_cane"])?)])];
    for (x, _, z) in SIDES {
        ways.push(Way::of(vec![
            (BELOW, ground.clone()),
            ((x, -1, z), damp.clone()),
        ]));
    }
    Ok(Rule { ways })
}

fn cactus() -> Result<Rule, FeatureError> {
    let clear = StateSet::of(|s| !physics_of_state(s).is_legacy_solid())
        .without(&fluid_in("minecraft:lava"));
    let mut conditions = vec![
        (BELOW, StateSet::blocks(&["cactus", "#supports_cactus"])?),
        (ABOVE, StateSet::of(|s| !physics_of_state(s).is_liquid())),
    ];
    conditions.extend(SIDES.map(|side| (side, clear.clone())));
    Ok(Rule::all(conditions))
}

fn rules() -> Result<&'static Rules, FeatureError> {
    static R: OnceLock<Result<Rules, FeatureError>> = OnceLock::new();
    R.get_or_init(Rules::build).as_ref().map_err(Clone::clone)
}

fn rule_of(state: u32) -> Result<&'static Rule, FeatureError> {
    let table = rules()?;
    table
        .by_state
        .get(state as usize)
        .copied()
        .flatten()
        .map(|i| &table.rules[i as usize])
        .ok_or_else(|| {
            FeatureError::NotYetImplemented(format!("survival of {}", block_name(state)))
        })
}

pub fn has_survival_rule(state: u32) -> Result<(), FeatureError> {
    rule_of(state).map(|_| ())
}

pub fn survives<R: Region>(region: &R, state: u32, pos: Pos) -> Result<bool, FeatureError> {
    for way in &rule_of(state)?.ways {
        let mut met = !way.in_shade || region.brightness(pos.0, pos.1, pos.2) < SHADE_LIMIT;
        for ((x, y, z), states) in &way.conditions {
            let read = region.read_block(pos.0 + x, pos.1 + y, pos.2 + z)?;
            if !states.contains(u32::from(read)) {
                met = false;
                break;
            }
        }
        if met {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::region::TestRegion;

    fn state(name: &str) -> u32 {
        default_state_id(name).unwrap()
    }

    fn stands(plant: &str, around: &[(Pos, &str)]) -> bool {
        let mut region = TestRegion::new((0, 0));
        for ((x, y, z), block) in around {
            region.set_block_preset(*x, *y, *z, state(block) as u16);
        }
        survives(&region, state(plant), HERE).unwrap()
    }

    #[test]
    fn grass_needs_soil() {
        assert!(stands("short_grass", &[((0, -1, 0), "grass_block")]));
        assert!(!stands("short_grass", &[((0, -1, 0), "stone")]));
    }

    #[test]
    fn sugar_cane_needs_damp_ground() {
        let sand = ((0, -1, 0), "sand");
        assert!(!stands("sugar_cane", &[sand]));
        assert!(stands("sugar_cane", &[sand, ((1, -1, 0), "water")]));
        assert!(stands("sugar_cane", &[sand, ((0, -1, 1), "frosted_ice")]));
        assert!(!stands("sugar_cane", &[sand, ((1, 0, 0), "water")]));
    }

    #[test]
    fn cactus_needs_clear_sides() {
        let sand = ((0, -1, 0), "sand");
        assert!(stands("cactus", &[sand]));
        assert!(!stands("cactus", &[sand, ((0, 0, -1), "stone")]));
        assert!(!stands("cactus", &[sand, ((-1, 0, 0), "lava")]));
        assert!(!stands("cactus", &[sand, ((0, 1, 0), "water")]));
    }

    #[test]
    fn lily_pad_floats_on_water_in_air() {
        let water = ((0, -1, 0), "water");
        assert!(stands("lily_pad", &[water]));
        assert!(!stands("lily_pad", &[water, ((0, 0, 0), "water")]));
        assert!(!stands("lily_pad", &[((0, -1, 0), "stone")]));
    }

    #[test]
    fn unknown_plants_are_named() {
        let error = has_survival_rule(state("vine")).unwrap_err();
        assert!(error.to_string().contains("vine"));
    }
}
