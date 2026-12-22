use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::feature::error::{FeatureError, full_key};
use crate::feature::features::state_id_of;
use crate::feature::lakes::field;
use crate::feature::palette::physics_of_state;
use crate::feature::placement::Pos;

pub const TEMPLATES_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../verdigris-protocol/data/26.3/templates.json"
));

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateBlock {
    pub offset: Pos,
    pub state: u32,
    pub block_entity: bool,
}

#[derive(Clone, Debug)]
pub struct Template {
    pub size: Pos,
    pub blocks: Vec<TemplateBlock>,
}

impl Template {
    fn parse(value: &Value, absent: u8, first: u8) -> Result<Self, FeatureError> {
        let bad = |what: &str| FeatureError::BadField(what.to_string());
        let size: Vec<i32> = serde_json::from_value(field(value, "size")?.clone())
            .map_err(|e| FeatureError::Json(e.to_string()))?;
        let &[sx, sy, sz] = size.as_slice() else {
            return Err(bad("size"));
        };
        let palette = field(value, "palette")?
            .as_array()
            .ok_or_else(|| bad("palette"))?
            .iter()
            .map(|entry| {
                let state = state_id_of(field(entry, "state")?)?;
                Ok((state, entry.get("block_entity").is_some()))
            })
            .collect::<Result<Vec<_>, FeatureError>>()?;
        let cells = field(value, "cells")?
            .as_str()
            .ok_or_else(|| bad("cells"))?
            .as_bytes();
        if cells.len() as i64 != i64::from(sx) * i64::from(sy) * i64::from(sz) {
            return Err(bad("cells"));
        }
        let offsets =
            (0..sy).flat_map(|y| (0..sx).flat_map(move |x| (0..sz).map(move |z| (x, y, z))));
        let mut blocks = Vec::new();
        for (offset, &cell) in offsets.zip(cells).filter(|(_, cell)| **cell != absent) {
            let &(state, block_entity) = cell
                .checked_sub(first)
                .and_then(|index| palette.get(usize::from(index)))
                .ok_or_else(|| bad("cells"))?;
            blocks.push(TemplateBlock {
                offset,
                state,
                block_entity,
            });
        }
        blocks.sort_by_key(|block| {
            let cube = physics_of_state(block.state).is_full_block();
            (block.block_entity, !cube)
        });
        Ok(Self {
            size: (sx, sy, sz),
            blocks,
        })
    }
}

#[derive(Debug)]
struct Library {
    templates: BTreeMap<String, Template>,
    processor_lists: BTreeMap<String, Value>,
}

impl Library {
    fn load() -> Result<Self, FeatureError> {
        let root: Value =
            serde_json::from_str(TEMPLATES_JSON).map_err(|e| FeatureError::Json(e.to_string()))?;
        let entries = |key: &str| {
            field(&root, key)?
                .as_object()
                .ok_or_else(|| FeatureError::BadField(key.to_string()))
        };
        let symbol = |key: &str| match field(&root, key)?.as_str().map(str::as_bytes) {
            Some(&[symbol]) => Ok(symbol),
            _ => Err(FeatureError::BadField(key.to_string())),
        };
        let (absent, first) = (symbol("absent")?, symbol("first")?);
        let mut templates = BTreeMap::new();
        for (name, value) in entries("templates")? {
            templates.insert(name.clone(), Template::parse(value, absent, first)?);
        }
        Ok(Self {
            templates,
            processor_lists: entries("processor_lists")?
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        })
    }

    fn embedded() -> Result<&'static Self, FeatureError> {
        static L: OnceLock<Result<Library, FeatureError>> = OnceLock::new();
        L.get_or_init(Self::load).as_ref().map_err(Clone::clone)
    }
}

pub fn template(name: &str) -> Result<&'static Template, FeatureError> {
    Library::embedded()?
        .templates
        .get(&full_key(name))
        .ok_or_else(|| FeatureError::UnknownReference(name.to_string()))
}

pub fn processor_list(name: &str) -> Result<&'static Value, FeatureError> {
    Library::embedded()?
        .processor_lists
        .get(&full_key(name))
        .ok_or_else(|| FeatureError::UnknownReference(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::states::block_name;

    const SIZES: [(&str, Pos, usize); 28] = [
        ("fossil/spine_1", (3, 3, 13), 37),
        ("fossil/spine_1_coal", (3, 3, 13), 37),
        ("fossil/spine_2", (5, 4, 13), 61),
        ("fossil/spine_2_coal", (5, 4, 13), 61),
        ("fossil/spine_3", (7, 4, 13), 97),
        ("fossil/spine_3_coal", (7, 4, 13), 104),
        ("fossil/spine_4", (9, 5, 13), 121),
        ("fossil/spine_4_coal", (9, 5, 13), 121),
        ("fossil/skull_1", (6, 5, 7), 86),
        ("fossil/skull_1_coal", (6, 5, 7), 86),
        ("fossil/skull_2", (7, 5, 5), 75),
        ("fossil/skull_2_coal", (7, 5, 5), 75),
        ("fossil/skull_3", (5, 4, 5), 58),
        ("fossil/skull_3_coal", (5, 4, 5), 58),
        ("fossil/skull_4", (4, 4, 4), 32),
        ("fossil/skull_4_coal", (4, 4, 4), 32),
        ("desert_well/well", (5, 7, 5), 127),
        ("desert_well/suspicious_sand", (1, 1, 1), 1),
        ("spring/sulfur_spring_small_1", (8, 11, 9), 583),
        ("spring/sulfur_spring_small_2", (9, 11, 8), 591),
        ("spring/sulfur_spring_small_3", (9, 11, 9), 661),
        ("spring/sulfur_spring_small_4", (9, 11, 9), 726),
        ("spring/sulfur_spring_medium_1", (11, 11, 11), 1038),
        ("spring/sulfur_spring_medium_2", (12, 11, 11), 1139),
        ("spring/sulfur_spring_medium_3", (12, 11, 12), 1162),
        ("spring/sulfur_spring_large_1", (13, 11, 12), 1376),
        ("spring/sulfur_spring_large_2", (12, 11, 13), 1370),
        ("spring/sulfur_spring_extra_large_1", (16, 11, 16), 2245),
    ];

    #[test]
    fn every_template_has_its_size_and_block_count() {
        assert_eq!(Library::embedded().unwrap().templates.len(), SIZES.len());
        for (name, size, count) in SIZES {
            let found = template(name).unwrap();
            assert_eq!((found.size, found.blocks.len()), (size, count), "{name}");
        }
        assert!(template("fossil/spine_5").is_err());
    }

    #[test]
    fn blocks_are_sorted_cubes_first_then_by_height() {
        for (name, ..) in SIZES {
            let keys: Vec<_> = template(name)
                .unwrap()
                .blocks
                .iter()
                .map(|b| {
                    let cube = physics_of_state(b.state).is_full_block();
                    (b.block_entity, !cube, b.offset.1, b.offset.0, b.offset.2)
                })
                .collect();
            assert!(keys.is_sorted(), "{name}");
        }
        let well = &template("desert_well/well").unwrap().blocks;
        assert_eq!(block_name(well[0].state), "minecraft:sandstone");
        assert_eq!(well[0].offset, (0, 0, 0));
    }

    #[test]
    fn processor_lists_are_the_three_of_the_fossils() {
        for (name, length) in [
            ("fossil_rot", 2),
            ("fossil_coal", 2),
            ("fossil_diamonds", 3),
        ] {
            let list = processor_list(name).unwrap().as_array().unwrap();
            assert_eq!(list.len(), length, "{name}");
        }
        assert_eq!(Library::embedded().unwrap().processor_lists.len(), 3);
        assert!(processor_list("fossil_gold").is_err());
    }
}
