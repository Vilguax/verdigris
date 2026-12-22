use serde_json::{Map, Value};

use crate::feature::error::FeatureError;
use crate::feature::placement::Pos;
use crate::feature::rng::FeatureRng;
use crate::octaves::OctaveStack;
use crate::registry::parse_noise_def;
use crate::sources::root;

const PICK_MAX: f32 = 0.9999;
const VARIANT_STEP_X: i32 = 54545;
const VARIANT_STEP_Z: i32 = 34234;

#[derive(Clone, Debug)]
struct ProviderNoise {
    octaves: OctaveStack,
    scale: f64,
}

impl ProviderNoise {
    fn compile(obj: &Map<String, Value>, noise: &str, scale: &str) -> Result<Self, FeatureError> {
        let seed = obj
            .get("seed")
            .and_then(Value::as_i64)
            .ok_or_else(|| FeatureError::MissingField("seed".to_string()))?;
        let params = obj
            .get(noise)
            .ok_or_else(|| FeatureError::MissingField(noise.to_string()))?;
        let def =
            parse_noise_def(noise, params).map_err(|e| FeatureError::BadField(e.to_string()))?;
        Ok(Self {
            octaves: def.instantiate_from(root(seed, true)),
            scale: f64::from(float(obj, scale)?),
        })
    }

    fn value(&self, (x, y, z): Pos) -> f32 {
        let s = self.scale;
        self.octaves
            .sample_point(f64::from(x) * s, f64::from(y) * s, f64::from(z) * s, None)
    }
}

#[derive(Clone, Debug)]
pub struct NoiseStates {
    noise: ProviderNoise,
    choice: Choice,
}

#[derive(Clone, Debug)]
enum Choice {
    Spread(Vec<u32>),
    Threshold {
        threshold: f32,
        high_chance: f32,
        default: u32,
        low: Vec<u32>,
        high: Vec<u32>,
    },
    Dual {
        slow: ProviderNoise,
        states: Vec<u32>,
        variety: (i32, i32),
    },
}

impl NoiseStates {
    pub fn compile(
        ty: &str,
        obj: &Map<String, Value>,
        state_of: impl Fn(&Value) -> Result<u32, FeatureError>,
    ) -> Result<Self, FeatureError> {
        let list = |key: &str| -> Result<Vec<u32>, FeatureError> {
            let states: Vec<u32> = obj
                .get(key)
                .and_then(Value::as_array)
                .ok_or_else(|| FeatureError::MissingField(key.to_string()))?
                .iter()
                .map(&state_of)
                .collect::<Result<_, _>>()?;
            if states.is_empty() {
                return Err(FeatureError::BadField(key.to_string()));
            }
            Ok(states)
        };
        let choice = match ty {
            "noise" => Choice::Spread(list("states")?),
            "noise_threshold" => Choice::Threshold {
                threshold: float(obj, "threshold")?,
                high_chance: float(obj, "high_chance")?,
                default: state_of(
                    obj.get("default_state")
                        .ok_or_else(|| FeatureError::MissingField("default_state".to_string()))?,
                )?,
                low: list("low_states")?,
                high: list("high_states")?,
            },
            "dual_noise" => {
                let bound = |i: usize| {
                    obj.get("variety")
                        .and_then(|v| v.get(i))
                        .and_then(Value::as_i64)
                        .map(|v| v as i32)
                        .ok_or_else(|| FeatureError::MissingField("variety".to_string()))
                };
                Choice::Dual {
                    slow: ProviderNoise::compile(obj, "slow_noise", "slow_scale")?,
                    states: list("states")?,
                    variety: (bound(0)?, bound(1)?),
                }
            }
            other => {
                return Err(FeatureError::UnknownType {
                    namespace: "noise_provider".to_string(),
                    name: other.to_string(),
                });
            }
        };
        Ok(Self {
            noise: ProviderNoise::compile(obj, "noise", "scale")?,
            choice,
        })
    }

    pub fn state(&self, pos: Pos, rng: &mut FeatureRng) -> Option<u32> {
        let value = self.noise.value(pos);
        match &self.choice {
            Choice::Spread(states) => pick(states, value),
            Choice::Threshold {
                threshold,
                high_chance,
                default,
                low,
                high,
            } => {
                let states = if value < *threshold {
                    low
                } else if rng.next_float() < *high_chance {
                    high
                } else {
                    return Some(*default);
                };
                let index = rng.next_int_bounded(states.len() as i32);
                states.get(index as usize).copied()
            }
            Choice::Dual {
                slow,
                states,
                variety: (min, max),
            } => {
                let share = ((f64::from(slow.value(pos)) + 1.0) / 2.0).clamp(0.0, 1.0);
                let count = (f64::from(*min) + share * f64::from(max + 1 - min)) as i32;
                let candidates: Vec<u32> = (0..count)
                    .filter_map(|i| {
                        let x = pos.0.wrapping_add(VARIANT_STEP_X.wrapping_mul(i));
                        let z = pos.2.wrapping_add(VARIANT_STEP_Z.wrapping_mul(i));
                        pick(states, slow.value((x, pos.1, z)))
                    })
                    .collect();
                pick(&candidates, value)
            }
        }
    }

    pub fn possible_states(&self) -> Vec<u32> {
        match &self.choice {
            Choice::Spread(states) | Choice::Dual { states, .. } => states.clone(),
            Choice::Threshold {
                default, low, high, ..
            } => [&[*default], low.as_slice(), high.as_slice()].concat(),
        }
    }
}

fn pick(states: &[u32], value: f32) -> Option<u32> {
    let share = ((1.0 + value) / 2.0).clamp(0.0, PICK_MAX);
    states.get((share * states.len() as f32) as usize).copied()
}

fn float(obj: &Map<String, Value>, key: &str) -> Result<f32, FeatureError> {
    obj.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .ok_or_else(|| FeatureError::MissingField(key.to_string()))
}
