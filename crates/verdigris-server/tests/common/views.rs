use std::collections::HashSet;

use serde_json::Value;

const ORACLE: &str = include_str!("../../../../tests-data/chunk-views.json");

pub fn oracle() -> Value {
    serde_json::from_str(ORACLE).unwrap()
}

pub fn official_view(center: (i32, i32), distance: i32) -> HashSet<(i32, i32)> {
    let oracle = oracle();
    let rows = oracle["views"][distance.to_string()].as_array().unwrap();
    rows.iter()
        .flat_map(|row| {
            let [z, low, high] = [0, 1, 2].map(|index| row[index].as_i64().unwrap() as i32);
            (low..=high).map(move |x| (center.0 + x, center.1 + z))
        })
        .collect()
}
