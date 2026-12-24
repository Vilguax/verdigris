use super::reader::{Reader, Reading};
use super::suggest;
use super::value::{Named, Value};
use crate::blocks::blocks_data;
use crate::item_tables::{BLOCK_REGISTRY, ITEM_REGISTRY};
use crate::network::network_data;
use crate::static_registries::{static_registry_len, static_registry_name};

const DEFAULT_NAMESPACE: &str = "minecraft";
const TAG: char = '#';

pub fn is_identifier_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | ':' | '/' | '.' | '-')
}

pub fn identifier(reader: &mut Reader) -> Reading<String> {
    let start = reader.at();
    let raw = reader.take_while(is_identifier_char);
    let (namespace, path) = raw.split_once(':').unwrap_or(("", raw));
    if path.contains(':') || namespace.contains('/') {
        reader.seek(start);
        return Err(reader.fault("argument.id.invalid", &[]));
    }
    let namespace = match namespace {
        "" => DEFAULT_NAMESPACE,
        namespace => namespace,
    };
    Ok(format!("{namespace}:{path}"))
}

pub fn registry_names(registry: &str) -> Option<Vec<&'static str>> {
    if registry == ITEM_REGISTRY {
        let mut items: Vec<(&String, &i32)> = blocks_data().item_ids.iter().collect();
        items.sort_by_key(|(_, id)| **id);
        return Some(items.into_iter().map(|(name, _)| name.as_str()).collect());
    }
    if registry == BLOCK_REGISTRY {
        let blocks = blocks_data().blocks.iter();
        return Some(blocks.map(|block| block.name.as_str()).collect());
    }
    if let Some(len) = static_registry_len(registry) {
        let names = (0..len as i32).filter_map(|id| static_registry_name(registry, id));
        return Some(names.collect());
    }
    let synced = network_data().registry(registry)?;
    Some(synced.entries.iter().map(String::as_str).collect())
}

fn is_known(registry: &str, name: &str) -> bool {
    match registry {
        ITEM_REGISTRY => crate::blocks::item_id_of_name(name).is_some(),
        BLOCK_REGISTRY => crate::blocks::block_id_of_name(name).is_some(),
        _ => registry_names(registry).is_none_or(|names| names.contains(&name)),
    }
}

pub fn tag_names(registry: &str) -> Vec<&'static str> {
    let groups = &network_data().tags;
    let tags = groups.iter().find(|group| group.registry == registry);
    tags.map_or_else(Vec::new, |group| {
        group.tags.iter().map(|tag| tag.name.as_str()).collect()
    })
}

fn has_tags(registry: &str) -> bool {
    let mut groups = network_data().tags.iter();
    groups.any(|group| group.registry == registry)
}

pub fn resource(reader: &mut Reader, registry: &str) -> Reading<String> {
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || {
        suggest::resources(rest, "", registry_names(registry).unwrap_or_default())
    });
    let name = identifier(reader)?;
    if is_known(registry, &name) {
        return Ok(name);
    }
    Err(reader.fault("argument.resource.not_found", &[&name, registry]))
}

pub fn resource_or_tag(reader: &mut Reader, registry: &str, checked: bool) -> Reading<Named> {
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || {
        let mut options = suggest::resources(rest, "#", tag_names(registry));
        let names = registry_names(registry).unwrap_or_default();
        options.extend(suggest::resources(rest, "", names));
        options
    });
    if !reader.accept(TAG) {
        let name = if checked {
            resource(reader, registry)?
        } else {
            identifier(reader)?
        };
        return Ok(Named { tag: false, name });
    }
    let name = identifier(reader)?;
    if checked && has_tags(registry) && !tag_names(registry).contains(&name.as_str()) {
        return Err(reader.fault("argument.resource_tag.not_found", &[&name, registry]));
    }
    Ok(Named { tag: true, name })
}

pub fn chosen(reader: &mut Reader, names: &[&str]) -> Reading<Value> {
    let start = reader.at();
    let rest = reader.rest();
    reader.hint(start, || suggest::matching(rest, names.iter().copied()));
    let word = reader.word();
    match names.iter().find(|&&name| name == word) {
        Some(name) => Ok(Value::Text((*name).to_owned())),
        None => Err(reader.fault("argument.enum.invalid", &[word])),
    }
}
