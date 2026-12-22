use verdigris_protocol::{
    BLOCK_REGISTRY, block_id_of_name, block_of_state, blocks_data, default_state_of_name,
    property_of, tag_ids, with_property,
};

pub(crate) struct Kinds(Vec<bool>);

impl Kinds {
    pub(crate) fn of(names: &[&str]) -> Kinds {
        let data = blocks_data();
        let mut wanted = Vec::new();
        for name in names {
            match name.strip_prefix('#') {
                Some(tag) => wanted.extend(
                    tag_ids(BLOCK_REGISTRY, &format!("minecraft:{tag}"))
                        .unwrap_or_else(|| panic!("tag de bloc absent : {tag}")),
                ),
                None => wanted.push(
                    block_id_of_name(&format!("minecraft:{name}"))
                        .unwrap_or_else(|| panic!("bloc absent : {name}")),
                ),
            }
        }
        let mut states = vec![false; data.state_count as usize];
        for block in data
            .blocks
            .iter()
            .filter(|block| wanted.contains(&block.id))
        {
            let first = block.first_state as usize;
            states[first..first + block.state_count as usize].fill(true);
        }
        Kinds(states)
    }

    pub(crate) fn has(&self, state: u16) -> bool {
        self.0.get(usize::from(state)).copied().unwrap_or(false)
    }
}

pub(crate) fn named(name: &str) -> u16 {
    default_state_of_name(&format!("minecraft:{name}"))
        .unwrap_or_else(|| panic!("bloc absent : {name}")) as u16
}

pub(super) fn same_block(state: u16, other: u16) -> bool {
    block_of_state(i32::from(state)) == block_of_state(i32::from(other))
}

pub(super) fn is_a(state: u16, name: &str) -> bool {
    same_block(state, named(name))
}

pub(crate) fn text(state: u16, name: &str) -> &'static str {
    property_of(i32::from(state), name).unwrap_or_default()
}

pub(crate) fn number(state: u16, name: &str) -> i32 {
    text(state, name).parse().unwrap_or(0)
}

pub(crate) fn with(state: u16, name: &str, value: &str) -> u16 {
    with_property(i32::from(state), name, value).map_or(state, |state| state as u16)
}

pub(crate) fn aged(state: u16, age: i32) -> u16 {
    with(state, "age", &age.to_string())
}
