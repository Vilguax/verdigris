use std::sync::OnceLock;

use crate::feature::error::{FeatureError, full_key};
use crate::feature::palette::{BlockDef, block_defs, block_state_range, state_count};
use crate::feature::tags::resolve_block_tag;

struct Block {
    name: &'static str,
    def: &'static BlockDef,
}

fn blocks_by_state() -> &'static [Option<Block>] {
    static T: OnceLock<Vec<Option<Block>>> = OnceLock::new();
    T.get_or_init(|| {
        let mut table: Vec<Option<Block>> = Vec::new();
        table.resize_with(state_count(), || None);
        for (name, def) in block_defs() {
            for state in def.first_state..def.first_state + def.state_count {
                if let Some(slot) = table.get_mut(state as usize) {
                    *slot = Some(Block { name, def });
                }
            }
        }
        table
    })
}

fn block_of(state: u32) -> Option<&'static Block> {
    blocks_by_state().get(state as usize)?.as_ref()
}

pub(crate) fn block_name(state: u32) -> &'static str {
    block_of(state).map_or("minecraft:air", |b| b.name)
}

fn stride(def: &BlockDef, index: usize) -> u32 {
    def.properties[index + 1..]
        .iter()
        .map(|(_, values)| values.len() as u32)
        .product()
}

pub(crate) fn property(state: u32, name: &str) -> Option<&'static str> {
    let def = block_of(state)?.def;
    let index = def.properties.iter().position(|(n, _)| n == name)?;
    let values = &def.properties[index].1;
    let local = (state - def.first_state) / stride(def, index);
    values
        .get(local as usize % values.len())
        .map(String::as_str)
}

pub(crate) fn has_property(state: u32, name: &str) -> bool {
    property(state, name).is_some()
}

pub(crate) fn with_property(state: u32, name: &str, value: &str) -> Option<u32> {
    let def = block_of(state)?.def;
    let index = def.properties.iter().position(|(n, _)| n == name)?;
    let values = &def.properties[index].1;
    let wanted = values.iter().position(|v| v == value)? as u32;
    let stride = stride(def, index);
    let current = (state - def.first_state) / stride % values.len() as u32;
    Some(state - current * stride + wanted * stride)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StateSet(Vec<u64>);

impl StateSet {
    pub(crate) fn of(keep: impl Fn(u32) -> bool) -> Self {
        let mut set = Self::empty();
        for state in (0..state_count() as u32).filter(|s| keep(*s)) {
            set.insert(state);
        }
        set
    }

    pub(crate) fn blocks(names: &[&str]) -> Result<Self, FeatureError> {
        let mut set = Self::empty();
        for name in names {
            match name.strip_prefix('#') {
                Some(tag) => {
                    let members = resolve_block_tag(&full_key(tag));
                    if members.is_empty() {
                        return Err(FeatureError::UnknownReference(name.to_string()));
                    }
                    for member in &members {
                        set.insert_block(member)?;
                    }
                }
                None => set.insert_block(name)?,
            }
        }
        Ok(set)
    }

    fn empty() -> Self {
        Self(vec![0; state_count().div_ceil(64)])
    }

    fn insert(&mut self, state: u32) {
        self.0[state as usize / 64] |= 1 << (state % 64);
    }

    fn insert_block(&mut self, name: &str) -> Result<(), FeatureError> {
        let (first, end) =
            block_state_range(name).ok_or_else(|| FeatureError::UnknownState(name.to_string()))?;
        for state in first..end {
            self.insert(state);
        }
        Ok(())
    }

    pub(crate) fn or(mut self, other: &Self) -> Self {
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
        self
    }

    pub(crate) fn without(mut self, other: &Self) -> Self {
        for (word, less) in self.0.iter_mut().zip(&other.0) {
            *word &= !less;
        }
        self
    }

    pub(crate) fn contains(&self, state: u32) -> bool {
        self.0
            .get(state as usize / 64)
            .is_some_and(|w| w >> (state % 64) & 1 != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::palette::default_state_id;

    #[test]
    fn properties_read_and_write_by_name() {
        let lower = default_state_id("minecraft:tall_grass").unwrap();
        assert_eq!(property(lower, "half"), Some("lower"));
        let upper = with_property(lower, "half", "upper").unwrap();
        assert_eq!(property(upper, "half"), Some("upper"));
        assert_eq!(with_property(upper, "half", "lower"), Some(lower));
        assert_eq!(with_property(lower, "age", "1"), None);

        let lichen = default_state_id("minecraft:glow_lichen").unwrap();
        let lit = with_property(lichen, "waterlogged", "true").unwrap();
        let faced = with_property(lit, "west", "true").unwrap();
        assert_eq!(property(faced, "waterlogged"), Some("true"));
        assert_eq!(property(faced, "west"), Some("true"));
        assert_eq!(property(faced, "down"), Some("false"));
    }

    #[test]
    fn sets_expand_tags_and_reject_unknown_names() {
        let dirt = default_state_id("minecraft:dirt").unwrap();
        let set = StateSet::blocks(&["#minecraft:dirt"]).unwrap();
        assert!(set.contains(dirt));
        assert!(!set.contains(0));
        assert!(StateSet::blocks(&["minecraft:nope"]).is_err());
        assert!(StateSet::blocks(&["#minecraft:nope"]).is_err());
    }
}
