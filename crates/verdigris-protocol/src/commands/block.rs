use super::error::Fault;
use super::names::{identifier, registry_names, tag_names};
use super::reader::{Reader, Reading};
use super::snbt::compound;
use super::suggest::{self, Completion};
use crate::blockentity::block_entity_type;
use crate::blocks::{
    Block, blocks_data, default_state_of_name, property_of, state_to_block, with_property,
};
use crate::item_tables::{BLOCK_REGISTRY, tag_ids};
use crate::nbtfile::Compound;

const UNTAGGED: &str = "minecraft:";
const UNCLOSED: &str = "argument.block.property.unclosed";

#[derive(Debug, Clone, PartialEq)]
pub struct BlockInput {
    pub state: i32,
    pub chosen: Vec<(String, String)>,
    pub nbt: Option<Compound>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockTest {
    One(BlockInput),
    Tagged {
        tag: String,
        blocks: &'static [i32],
        properties: Vec<(String, String)>,
        nbt: Option<Compound>,
    },
}

impl BlockTest {
    pub fn accepts(&self, state: i32) -> bool {
        let (known, wanted) = match self {
            BlockTest::One(input) => (
                state_to_block(state).id == state_to_block(input.state).id,
                &input.chosen,
            ),
            BlockTest::Tagged {
                blocks, properties, ..
            } => (blocks.contains(&state_to_block(state).id), properties),
        };
        let has = |(name, value): &(String, String)| property_of(state, name) == Some(value);
        known && wanted.iter().all(has)
    }

    pub fn nbt(&self) -> Option<&Compound> {
        match self {
            BlockTest::One(input) => input.nbt.as_ref(),
            BlockTest::Tagged { nbt, .. } => nbt.as_ref(),
        }
    }
}

fn block_named(name: &str) -> Option<&'static Block> {
    default_state_of_name(name).map(state_to_block)
}

pub fn block_state(reader: &mut Reader) -> Reading<BlockInput> {
    if reader.follows('#') {
        return Err(reader.fault("argument.block.tag.disallowed", &[]));
    }
    hint_blocks(reader, false);
    known_block(reader)
}

fn hint_blocks(reader: &mut Reader, tags: bool) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        let names = registry_names(BLOCK_REGISTRY).unwrap_or_default();
        let mut options = suggest::resources(rest, "", names);
        if tags {
            options.extend(suggest::resources(rest, "#", tag_names(BLOCK_REGISTRY)));
        }
        options
    });
}

fn known_block(reader: &mut Reader) -> Reading<BlockInput> {
    let start = reader.at();
    let name = identifier(reader)?;
    let Some(block) = block_named(&name) else {
        reader.seek(start);
        return Err(reader.fault("argument.block.id.invalid", &[&name]));
    };
    let mut openings = Vec::new();
    if !block.properties.is_empty() {
        openings.push("[");
    }
    if block_entity_type(block.default_state).is_some() {
        openings.push("{");
    }
    hint_openings(reader, &openings);
    let mut input = BlockInput {
        state: block.default_state,
        chosen: Vec::new(),
        nbt: None,
    };
    if reader.follows('[') {
        properties(reader, &mut input, block)?;
        let brace = openings.iter().copied().filter(|&opening| opening == "{");
        hint_openings(reader, &brace.collect::<Vec<_>>());
    }
    if reader.follows('{') {
        input.nbt = Some(compound(reader)?);
        reader.forget_hint();
    }
    Ok(input)
}

fn hint_openings(reader: &mut Reader, openings: &[&str]) {
    let at = reader.at();
    reader.hint(at, || {
        openings
            .iter()
            .map(|text| Completion::plain(text))
            .collect()
    });
}

fn hint_names(reader: &mut Reader, chosen: &[(String, String)], names: &[&str], closes: bool) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        let left = names
            .iter()
            .filter(|&&name| !chosen.iter().any(|(known, _)| known == name));
        let mut options: Vec<Completion> = left
            .filter(|name| name.starts_with(rest))
            .map(|name| Completion::plain(&format!("{name}=")))
            .collect();
        if closes && rest.is_empty() {
            options.push(Completion::plain("]"));
        }
        options
    });
}

fn hint_separators(reader: &mut Reader, more: bool) {
    let at = reader.at();
    reader.hint(at, || {
        let marks = [",", "]"].into_iter().filter(|&mark| more || mark == "]");
        marks.map(Completion::plain).collect()
    });
}

fn properties(reader: &mut Reader, input: &mut BlockInput, block: &Block) -> Reading<()> {
    let names: Vec<&str> = block.properties.iter().map(|p| p.name.as_str()).collect();
    reader.take();
    hint_names(reader, &input.chosen, &names, true);
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows(']') {
        reader.skip_blanks();
        let start = reader.at();
        let name = reader.text()?;
        let key = |kind: &str| format!("argument.block.property.{kind}");
        let Some(property) = block.properties.iter().find(|p| p.name == name) else {
            return Err(Fault::with(&key("unknown"), &[&block.name, &name]).at(start));
        };
        if input.chosen.iter().any(|(known, _)| *known == name) {
            return Err(Fault::with(&key("duplicate"), &[&name, &block.name]).at(start));
        }
        reader.skip_blanks();
        reader.forget_hint();
        if !reader.accept('=') {
            return Err(reader.fault(&key("novalue"), &[&name, &block.name]));
        }
        reader.skip_blanks();
        let start = reader.at();
        reader.hint(start, || {
            property
                .values
                .iter()
                .map(|value| Completion::plain(value))
                .collect()
        });
        let value = reader.text()?;
        input.state = with_property(input.state, &name, &value)
            .ok_or_else(|| Fault::with(&key("invalid"), &[&block.name, &value, &name]).at(start))?;
        input.chosen.push((name, value));
        reader.skip_blanks();
        hint_separators(reader, input.chosen.len() < names.len());
        if reader.at_end() {
            break;
        }
        if reader.accept(',') {
            hint_names(reader, &input.chosen, &names, false);
        } else if !reader.follows(']') {
            return Err(reader.fault(UNCLOSED, &[]));
        }
    }
    if reader.accept(']') {
        return Ok(());
    }
    Err(reader.fault(UNCLOSED, &[]))
}

pub fn block_test(reader: &mut Reader) -> Reading<BlockTest> {
    hint_blocks(reader, true);
    if !reader.follows('#') {
        return known_block(reader).map(BlockTest::One);
    }
    let start = reader.at();
    reader.take();
    let tag = identifier(reader)?;
    let Some(blocks) = tag_ids(BLOCK_REGISTRY, &tag) else {
        reader.seek(start);
        return Err(reader.fault("arguments.block.tag.unknown", &[&tag]));
    };
    hint_openings(reader, &["[", "{"]);
    let mut properties = Vec::new();
    if reader.follows('[') {
        vague_properties(reader, blocks, &mut properties)?;
        hint_openings(reader, &["{"]);
    }
    let mut nbt = None;
    if reader.follows('{') {
        nbt = Some(compound(reader)?);
        reader.forget_hint();
    }
    Ok(BlockTest::Tagged {
        tag,
        blocks,
        properties,
        nbt,
    })
}

fn hint_tagged(reader: &mut Reader, blocks: &[i32], value_of: Option<&str>) {
    let at = reader.at();
    let rest = reader.rest();
    reader.hint(at, || {
        let blocks = blocks_data()
            .blocks
            .iter()
            .filter(|b| blocks.contains(&b.id));
        let mut found: Vec<Completion> = Vec::new();
        for property in blocks.flat_map(|block| &block.properties) {
            let texts = match value_of {
                None => vec![format!("{}=", property.name)],
                Some(name) if name == property.name => property.values.clone(),
                Some(_) => Vec::new(),
            };
            for text in texts.iter().filter(|text| text.starts_with(rest)) {
                let option = Completion::plain(text);
                if !found.contains(&option) {
                    found.push(option);
                }
            }
        }
        if rest.is_empty() {
            found.push(Completion::plain("]"));
        }
        found
    });
}

fn vague_properties(
    reader: &mut Reader,
    blocks: &[i32],
    chosen: &mut Vec<(String, String)>,
) -> Reading<()> {
    reader.take();
    hint_tagged(reader, blocks, None);
    reader.skip_blanks();
    while !reader.at_end() && !reader.follows(']') {
        reader.skip_blanks();
        let start = reader.at();
        let name = reader.text()?;
        let refused = |kind: &str| {
            let key = format!("argument.block.property.{kind}");
            Fault::with(&key, &[&name, UNTAGGED]).at(start)
        };
        if chosen.iter().any(|(known, _)| *known == name) {
            return Err(refused("duplicate"));
        }
        reader.skip_blanks();
        if !reader.accept('=') {
            return Err(refused("novalue"));
        }
        reader.skip_blanks();
        hint_tagged(reader, blocks, Some(&name));
        let value = reader.text()?;
        chosen.push((name, value));
        reader.skip_blanks();
        if reader.at_end() {
            break;
        }
        hint_separators(reader, true);
        if reader.accept(',') {
            hint_tagged(reader, blocks, None);
        } else if !reader.follows(']') {
            return Err(reader.fault(UNCLOSED, &[]));
        }
    }
    if reader.accept(']') {
        return Ok(());
    }
    Err(reader.fault(UNCLOSED, &[]))
}
