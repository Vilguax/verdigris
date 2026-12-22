use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::feature::error::{FeatureError, full_key};
use crate::feature::tags::resolve_fluid_tag;

pub const PHYSICS_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../verdigris-protocol/data/26.3/physics.json"
));

pub const BLOCKS_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../verdigris-protocol/data/26.3/blocks.json"
));

fn physics_value() -> &'static Value {
    static V: OnceLock<Value> = OnceLock::new();
    V.get_or_init(|| serde_json::from_str(PHYSICS_JSON).expect("physics.json parses"))
}

fn blocks_value() -> &'static Value {
    static V: OnceLock<Value> = OnceLock::new();
    V.get_or_init(|| serde_json::from_str(BLOCKS_JSON).expect("blocks.json parses"))
}

#[derive(Clone, Debug)]
pub(crate) struct BlockDef {
    pub(crate) first_state: u32,
    pub(crate) default_state: u32,
    pub(crate) state_count: u32,
    pub(crate) properties: Vec<(String, Vec<String>)>,
}

pub(crate) fn block_defs() -> &'static HashMap<String, BlockDef> {
    static M: OnceLock<HashMap<String, BlockDef>> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = HashMap::new();
        if let Some(arr) = blocks_value().get("blocks").and_then(Value::as_array) {
            for b in arr {
                let Some(name) = b.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let first_state = b.get("first_state").and_then(Value::as_u64).unwrap_or(0) as u32;
                let default_state =
                    b.get("default_state").and_then(Value::as_u64).unwrap_or(0) as u32;
                let state_count = b.get("state_count").and_then(Value::as_u64).unwrap_or(1) as u32;
                let mut properties = Vec::new();
                if let Some(props) = b.get("properties").and_then(Value::as_array) {
                    for p in props {
                        let Some(pn) = p.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let mut values = Vec::new();
                        if let Some(vs) = p.get("values").and_then(Value::as_array) {
                            for v in vs {
                                if let Some(s) = v.as_str() {
                                    values.push(s.to_string());
                                }
                            }
                        }
                        properties.push((pn.to_string(), values));
                    }
                }
                m.insert(
                    name.to_string(),
                    BlockDef {
                        first_state,
                        default_state,
                        state_count,
                        properties,
                    },
                );
            }
        }
        m
    })
}

#[derive(Clone, Copy)]
struct FlagMasks {
    air: u64,
    liquid: u64,
    legacy_solid: u64,
    replaceable: u64,
    solid_render: u64,
    has_collision: u64,
    full_block: u64,
}

fn flag_masks() -> &'static FlagMasks {
    static M: OnceLock<FlagMasks> = OnceLock::new();
    M.get_or_init(|| {
        let bits = index_map("flags");
        let mask = |name: &str| bits.get(name).map_or(0, |b| 1u64 << b);
        FlagMasks {
            air: mask("air"),
            liquid: mask("liquid"),
            legacy_solid: mask("legacy_solid"),
            replaceable: mask("replaceable"),
            solid_render: mask("solid_render"),
            has_collision: mask("has_collision"),
            full_block: mask("full_collision_block"),
        }
    })
}

fn face_bits() -> &'static HashMap<String, u32> {
    static M: OnceLock<HashMap<String, u32>> = OnceLock::new();
    M.get_or_init(|| index_map("faces"))
}

fn direction_bits() -> &'static HashMap<String, u32> {
    static M: OnceLock<HashMap<String, u32>> = OnceLock::new();
    M.get_or_init(|| index_map("directions"))
}

fn index_map(key: &str) -> HashMap<String, u32> {
    let mut m = HashMap::new();
    if let Some(arr) = physics_value().get(key).and_then(Value::as_array) {
        for (i, v) in arr.iter().enumerate() {
            if let Some(s) = v.as_str() {
                m.insert(s.to_string(), i as u32);
            }
        }
    }
    m
}

pub const DIRECTIONS: [&str; 6] = ["down", "up", "north", "south", "west", "east"];

#[derive(Clone, Copy, Debug, Default)]
pub struct Physics {
    pub flags: u64,
    pub faces: u64,
    pub fluid: u16,
    pub fluid_amount: u8,
}

impl Physics {
    pub fn is_air(&self) -> bool {
        self.flags & flag_masks().air != 0
    }
    pub fn is_liquid(&self) -> bool {
        self.flags & flag_masks().liquid != 0
    }
    pub fn is_legacy_solid(&self) -> bool {
        self.flags & flag_masks().legacy_solid != 0
    }
    pub fn is_replaceable(&self) -> bool {
        self.flags & flag_masks().replaceable != 0
    }
    pub fn is_solid_render(&self) -> bool {
        self.flags & flag_masks().solid_render != 0
    }
    pub fn has_collision(&self) -> bool {
        self.flags & flag_masks().has_collision != 0
    }
    pub fn is_full_block(&self) -> bool {
        self.flags & flag_masks().full_block != 0
    }
    pub fn blocks_motion(&self) -> bool {
        self.flags & flag_masks().has_collision != 0
    }

    pub fn face(&self, face: &str, dir: &str) -> bool {
        self.faces & face_mask(face, dir) != 0
    }

    pub fn sturdy_full(&self, dir: &str) -> bool {
        self.face("sturdy_full", dir)
    }
    pub fn collision_face_full(&self, dir: &str) -> bool {
        self.face("collision_face_full", dir)
    }
    pub fn collision_face_nonempty(&self, dir: &str) -> bool {
        self.face("collision_face_nonempty", dir)
    }
    pub fn occlusion_face_full(&self, dir: &str) -> bool {
        self.face("occlusion_face_full", dir)
    }
}

pub(crate) fn face_mask(face: &str, dir: &str) -> u64 {
    match (face_bits().get(face), direction_bits().get(dir)) {
        (Some(f), Some(d)) => 1u64 << (f * direction_bits().len() as u32 + d),
        _ => 0,
    }
}

pub(crate) fn block_state_range(name: &str) -> Option<(u32, u32)> {
    let full = full_key(name);
    block_defs()
        .get(&full)
        .map(|d| (d.first_state, d.first_state + d.state_count))
}

pub(crate) fn default_state_id(name: &str) -> Option<u32> {
    let full = full_key(name);
    block_defs().get(&full).map(|d| d.default_state)
}

fn state_to_block_id_table() -> &'static Vec<u16> {
    static T: OnceLock<Vec<u16>> = OnceLock::new();
    T.get_or_init(|| {
        let arr = match blocks_value().get("blocks").and_then(Value::as_array) {
            Some(a) => a,
            None => return Vec::new(),
        };
        let mut max_state = 0u32;
        for b in arr {
            let first = b.get("first_state").and_then(Value::as_u64).unwrap_or(0) as u32;
            let count = b.get("state_count").and_then(Value::as_u64).unwrap_or(1) as u32;
            max_state = max_state.max(first + count);
        }
        let mut table = vec![0u16; max_state as usize];
        for b in arr {
            let Some(id) = b.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let first = b.get("first_state").and_then(Value::as_u64).unwrap_or(0) as u32;
            let count = b.get("state_count").and_then(Value::as_u64).unwrap_or(1) as u32;
            for s in first..first + count {
                table[s as usize] = id as u16;
            }
        }
        table
    })
}

pub(crate) fn block_id_of_state(state_id: u32) -> u16 {
    state_to_block_id_table()
        .get(state_id as usize)
        .copied()
        .unwrap_or(0)
}

pub(crate) fn physics_of_state(state_id: u32) -> Physics {
    physics_for_state(state_id)
}

pub(crate) fn fluid_names() -> impl Iterator<Item = (u16, &'static str)> {
    let names = physics_value().get("fluids").and_then(Value::as_array);
    names
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(id, name)| Some((id as u16, name.as_str()?)))
}

pub(crate) fn fluid_id(name: &str) -> Option<u16> {
    let full = full_key(name);
    fluid_names().find(|(_, n)| *n == full).map(|(id, _)| id)
}

pub(crate) fn fluid_ids(tag: &str) -> Vec<u16> {
    let members = resolve_fluid_tag(tag);
    fluid_names()
        .filter(|(_, name)| members.iter().any(|m| m == name))
        .map(|(id, _)| id)
        .collect()
}

pub(crate) fn state_count() -> usize {
    physics_table().len()
}

fn physics_table() -> &'static [Physics] {
    static T: OnceLock<Vec<Physics>> = OnceLock::new();
    T.get_or_init(|| {
        let rows = physics_value().get("states").and_then(Value::as_array);
        rows.into_iter()
            .flatten()
            .map(|row| {
                let get_u64 = |i: usize| row.get(i).and_then(Value::as_u64).unwrap_or(0);
                Physics {
                    flags: get_u64(0),
                    faces: get_u64(1),
                    fluid: get_u64(2) as u16,
                    fluid_amount: get_u64(3) as u8,
                }
            })
            .collect()
    })
}

fn physics_for_state(state_id: u32) -> Physics {
    physics_table()
        .get(state_id as usize)
        .copied()
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
pub struct StateEntry {
    pub key: String,
    pub block_name: String,
    pub state_id: u32,
    pub props: Vec<(String, String)>,
    pub physics: Physics,
}

#[derive(Debug, Default)]
pub struct StatePalette {
    entries: Vec<StateEntry>,
    index: HashMap<String, u16>,
}

impl StatePalette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry(&self, idx: u16) -> Option<&StateEntry> {
        self.entries.get(idx as usize)
    }

    pub fn index_of(&self, key: &str) -> Option<u16> {
        self.index.get(key).copied()
    }

    pub fn intern_name(&mut self, name: &str) -> Result<u16, FeatureError> {
        self.intern(name, &[])
    }

    pub fn intern_state(&mut self, v: &Value) -> Result<u16, FeatureError> {
        match v {
            Value::String(s) => self.intern(s, &[]),
            Value::Object(o) => {
                let name = o
                    .get("Name")
                    .or_else(|| o.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| FeatureError::BadField("state.Name".to_string()))?;
                let mut props = Vec::new();
                if let Some(p) = o
                    .get("Properties")
                    .or_else(|| o.get("properties"))
                    .and_then(Value::as_object)
                {
                    for (k, val) in p {
                        let sv = val
                            .as_str()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| val.to_string());
                        props.push((k.clone(), sv));
                    }
                }
                let refs: Vec<(&str, &str)> = props
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                self.intern(name, &refs)
            }
            _ => Err(FeatureError::BadField("state".to_string())),
        }
    }

    fn intern(&mut self, name: &str, props: &[(&str, &str)]) -> Result<u16, FeatureError> {
        let full = full_key(name);
        let def = block_defs()
            .get(&full)
            .ok_or_else(|| FeatureError::UnknownState(full.clone()))?;
        let mut assigned: Vec<(String, String)> = Vec::with_capacity(def.properties.len());
        let mut local = 0u32;
        for (pname, pvalues) in &def.properties {
            let chosen = props
                .iter()
                .find(|(k, _)| *k == pname.as_str())
                .map(|(_, v)| (*v).to_string());
            let value = match chosen {
                Some(v) => v,
                None => default_value(def, pname, pvalues),
            };
            let vindex = pvalues
                .iter()
                .position(|v| v == &value)
                .ok_or_else(|| FeatureError::UnknownState(format!("{full}[{pname}={value}]")))?;
            local = local * (pvalues.len() as u32) + vindex as u32;
            assigned.push((pname.clone(), value));
        }
        let state_id = def.first_state + local;
        let key = canonical_key(&full, &assigned);
        if let Some(&i) = self.index.get(&key) {
            return Ok(i);
        }
        let i = self.entries.len() as u16;
        self.entries.push(StateEntry {
            key: key.clone(),
            block_name: full,
            state_id,
            props: assigned,
            physics: physics_for_state(state_id),
        });
        self.index.insert(key, i);
        Ok(i)
    }
}

fn default_value(def: &BlockDef, pname: &str, pvalues: &[String]) -> String {
    let mut rem = def.default_state.saturating_sub(def.first_state);
    let mut strides = vec![1u32; def.properties.len()];
    for i in (0..def.properties.len()).rev() {
        if i + 1 < def.properties.len() {
            strides[i] = strides[i + 1] * def.properties[i + 1].1.len() as u32;
        }
    }
    for (i, (name, vs)) in def.properties.iter().enumerate() {
        let vindex = (rem / strides[i]) as usize % vs.len().max(1);
        rem %= strides[i];
        if name == pname {
            return vs
                .get(vindex)
                .cloned()
                .unwrap_or_else(|| pvalues.first().cloned().unwrap_or_default());
        }
    }
    pvalues.first().cloned().unwrap_or_default()
}

fn canonical_key(name: &str, props: &[(String, String)]) -> String {
    if props.is_empty() {
        return name.to_string();
    }
    let mut s = String::from(name);
    s.push('[');
    for (i, (k, v)) in props.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(k);
        s.push('=');
        s.push_str(v);
    }
    s.push(']');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grass_block_snowy_states() {
        let mut p = StatePalette::new();
        let def = &block_defs()["minecraft:grass_block"];
        assert_eq!(def.first_state, 8);
        let i_true = p
            .intern("minecraft:grass_block", &[("snowy", "true")])
            .unwrap();
        let i_false = p
            .intern("minecraft:grass_block", &[("snowy", "false")])
            .unwrap();
        assert_eq!(p.entry(i_true).unwrap().state_id, 8);
        assert_eq!(p.entry(i_false).unwrap().state_id, 9);
    }

    #[test]
    fn unknown_state_is_error() {
        let mut p = StatePalette::new();
        assert!(p.intern_name("minecraft:not_a_block").is_err());
    }

    #[test]
    fn air_physics_flag() {
        let mut p = StatePalette::new();
        let i = p.intern_name("minecraft:air").unwrap();
        assert!(p.entry(i).unwrap().physics.is_air());
    }

    #[test]
    fn stone_default_state() {
        let mut p = StatePalette::new();
        let i = p.intern_name("minecraft:stone").unwrap();
        assert_eq!(p.entry(i).unwrap().state_id, 1);
        assert!(!p.entry(i).unwrap().physics.is_air());
    }
}
