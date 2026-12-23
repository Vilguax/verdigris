use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Deserialize)]
struct RawWalkable {
    runs: Vec<usize>,
}

pub fn is_walked_through(state: i32) -> bool {
    static TABLE: OnceLock<Vec<bool>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let raw: RawWalkable = serde_json::from_str(include_str!("../data/26.3/walkable.json"))
            .expect("embedded 26.3/walkable.json is valid");
        raw.runs
            .iter()
            .enumerate()
            .flat_map(|(rank, &length)| std::iter::repeat_n(rank % 2 == 0, length))
            .collect()
    });
    usize::try_from(state)
        .ok()
        .and_then(|index| table.get(index).copied())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{EXPECTED_STATE_COUNT, default_state_of_name, with_property};

    #[test]
    fn le_pied_passe_a_travers_les_blocs_sans_volume() {
        let state = |name: &str| default_state_of_name(&format!("minecraft:{name}")).unwrap();
        for name in ["air", "water", "short_grass", "torch", "oak_sign"] {
            assert!(is_walked_through(state(name)), "{name}");
        }
        for name in ["stone", "lava", "oak_fence", "cauldron", "oak_slab"] {
            assert!(!is_walked_through(state(name)), "{name}");
        }
        let gate = state("oak_fence_gate");
        assert!(!is_walked_through(gate));
        assert!(is_walked_through(
            with_property(gate, "open", "true").unwrap()
        ));
        assert!(!is_walked_through(-1));
        assert!(!is_walked_through(EXPECTED_STATE_COUNT));
        let last = EXPECTED_STATE_COUNT - 1;
        assert_eq!((0..=last).filter(|&at| is_walked_through(at)).count(), 7519);
    }
}
