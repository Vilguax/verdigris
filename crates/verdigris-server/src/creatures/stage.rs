use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::str::FromStr;

use serde_json::Value;
use verdigris_protocol::{block_of_state, default_state_of_name, state_with};

use super::arrival::{Moment, Setting};
use super::coat::Climate;
use super::peril::Peril;
use super::random::Random;
use super::terrain::Terrain;

const FLOOR: i32 = 63;
const FULL_LIGHT: u8 = 15;
const PERILS: [f32; 4] = [0.0, 0.76, 1.52, 2.27];

#[derive(Clone)]
pub(crate) struct Stage {
    floor: i32,
    stone: i32,
    blocks: HashMap<[i32; 3], i32>,
    changed: RefCell<HashMap<[i32; 3], i32>>,
    light: HashMap<[i32; 3], u8>,
    glow: HashMap<[i32; 3], u8>,
    darkness: u8,
    deep: bool,
}

impl Terrain for Stage {
    fn state(&self, at: [i32; 3]) -> i32 {
        if let Some(&state) = self.changed.borrow().get(&at) {
            return state;
        }
        if let Some(&state) = self.blocks.get(&at) {
            return state;
        }
        let [x, y, z] = at;
        let within = |side: i32, low: i32, high: i32| (low..=high).contains(&side);
        let ground = y == FLOOR || self.deep && y < FLOOR;
        if !ground || !within(x, -40, 55) || !within(z, -40, 55) {
            0
        } else if within(x, -14, 14) && within(z, -14, 14) {
            self.floor
        } else {
            self.stone
        }
    }

    fn place(&self, at: [i32; 3], state: i32) {
        self.changed.borrow_mut().insert(at, state);
    }

    fn light(&self, at: [i32; 3]) -> u8 {
        let glow = self.glow.get(&at).copied().unwrap_or(0);
        self.skylight(at).saturating_sub(self.darkness).max(glow)
    }

    fn is_open(&self, at: [i32; 3]) -> bool {
        self.skylight(at) == FULL_LIGHT
    }

    fn is_exposed(&self, _moment: &Moment, at: [i32; 3]) -> bool {
        self.is_open(at)
    }

    fn setting(&self, moment: &Moment, _at: [i32; 3]) -> Setting {
        let difficulty = moment.difficulty;
        Setting {
            climate: Climate::Temperate,
            peril: Peril {
                difficulty,
                local: PERILS[difficulty.id() as usize],
            },
            festive: false,
        }
    }

    fn haunts(&self, _moment: &Moment, _feet: [i32; 3], _dice: &mut Random) -> bool {
        false
    }
}

pub(crate) fn state_of(text: &str) -> i32 {
    let (name, properties) = text.split_once('[').unwrap_or((text, "]"));
    let state = default_state_of_name(&format!("minecraft:{name}")).expect(text);
    let properties: Vec<(&str, &str)> = properties
        .trim_end_matches(']')
        .split(',')
        .filter_map(|property| property.split_once('='))
        .collect();
    if properties.is_empty() {
        state
    } else {
        state_with(block_of_state(state), &properties).expect(text)
    }
}

pub(crate) fn read<T: FromStr<Err: Debug>>(word: &str) -> T {
    word.parse().expect(word)
}

pub(crate) fn numbers<T: FromStr<Err: Debug>, const N: usize>(text: &str) -> [T; N] {
    let words: Vec<T> = text.split(' ').map(read).collect();
    words.try_into().ok().expect(text)
}

pub(crate) fn point(value: &Value) -> [f64; 3] {
    numbers(value.as_str().unwrap())
}

pub(crate) fn cells(groups: &Value) -> impl Iterator<Item = (&str, [i32; 3])> {
    groups.as_object().unwrap().iter().flat_map(|(key, cells)| {
        let sides: Vec<i32> = cells.as_str().unwrap().split(' ').map(read).collect();
        let cells: Vec<[i32; 3]> = sides.as_chunks::<3>().0.to_vec();
        cells.into_iter().map(move |cell| (key.as_str(), cell))
    })
}

impl Stage {
    pub(crate) fn new(floor: &str, blocks: &Value) -> Self {
        let mut states = HashMap::new();
        Stage {
            floor: state_of(floor),
            stone: state_of("stone"),
            blocks: cells(blocks)
                .map(|(name, at)| (at, *states.entry(name).or_insert_with(|| state_of(name))))
                .collect(),
            changed: RefCell::default(),
            light: HashMap::new(),
            glow: HashMap::new(),
            darkness: 0,
            deep: false,
        }
    }

    pub(crate) fn lit(self, light: &Value, darkness: u8) -> Self {
        Stage {
            light: cells(light).map(|(level, at)| (at, read(level))).collect(),
            darkness,
            ..self
        }
    }

    pub(crate) fn on_bedrock(self) -> Self {
        Stage { deep: true, ..self }
    }

    fn skylight(&self, at: [i32; 3]) -> u8 {
        let open = if at[1] > FLOOR { FULL_LIGHT } else { 0 };
        self.light.get(&at).copied().unwrap_or(open)
    }

    pub(crate) fn glowing(self, glow: &Value) -> Self {
        Stage {
            glow: cells(glow).map(|(level, at)| (at, read(level))).collect(),
            ..self
        }
    }
}
