use std::collections::HashSet;

pub const MIN_VIEW_DISTANCE: i32 = 2;
pub const MAX_VIEW_DISTANCE: i32 = 32;
const FULL_MARGIN: i32 = 2;

pub fn chunk_coord(pos: f64) -> i32 {
    (pos.floor() as i32).div_euclid(16)
}

pub fn chebyshev(center: (i32, i32), chunk: (i32, i32)) -> i32 {
    (chunk.0 - center.0).abs().max((chunk.1 - center.1).abs())
}

pub fn in_view(center: (i32, i32), distance: i32, chunk: (i32, i32)) -> bool {
    let beyond = |a: i32, b: i32| i64::from(((a - b).abs() - FULL_MARGIN).max(0));
    let (dx, dz) = (beyond(chunk.0, center.0), beyond(chunk.1, center.1));
    dx * dx + dz * dz < i64::from(distance) * i64::from(distance)
}

fn distance_key(center: (i32, i32), chunk: (i32, i32)) -> (i64, i32, i32) {
    let dx = (chunk.0 - center.0) as i64;
    let dz = (chunk.1 - center.1) as i64;
    (dx * dx + dz * dz, chunk.0, chunk.1)
}

pub fn chunks_to_load(
    center: (i32, i32),
    distance: i32,
    sent: &HashSet<(i32, i32)>,
) -> Vec<(i32, i32)> {
    let mut missing = Vec::new();
    for dx in -distance - 1..=distance + 1 {
        for dz in -distance - 1..=distance + 1 {
            let chunk = (center.0 + dx, center.1 + dz);
            if in_view(center, distance, chunk) && !sent.contains(&chunk) {
                missing.push(chunk);
            }
        }
    }
    missing.sort_by_key(|&chunk| distance_key(center, chunk));
    missing
}

pub fn chunks_to_forget(
    center: (i32, i32),
    distance: i32,
    sent: &HashSet<(i32, i32)>,
) -> Vec<(i32, i32)> {
    let mut forgotten: Vec<(i32, i32)> = sent
        .iter()
        .copied()
        .filter(|&chunk| !in_view(center, distance, chunk))
        .collect();
    forgotten.sort_unstable();
    forgotten
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const ORACLE: &str = include_str!("../../../tests-data/chunk-views.json");

    fn oracle() -> Value {
        serde_json::from_str(ORACLE).unwrap()
    }

    fn number(value: &Value) -> i32 {
        value.as_i64().unwrap() as i32
    }

    fn pair(value: &Value) -> (i32, i32) {
        (number(&value[0]), number(&value[1]))
    }

    fn pairs(value: &Value) -> Vec<(i32, i32)> {
        value.as_array().unwrap().iter().map(pair).collect()
    }

    fn view(center: (i32, i32), distance: i32) -> HashSet<(i32, i32)> {
        let load = chunks_to_load(center, distance, &HashSet::new());
        load.into_iter().collect()
    }

    #[test]
    fn chunk_coord_floors_towards_negative_infinity() {
        assert_eq!(chunk_coord(0.5), 0);
        assert_eq!(chunk_coord(15.9), 0);
        assert_eq!(chunk_coord(16.0), 1);
        assert_eq!(chunk_coord(48.5), 3);
        assert_eq!(chunk_coord(-0.5), -1);
        assert_eq!(chunk_coord(-16.0), -1);
        assert_eq!(chunk_coord(-16.5), -2);
        assert_eq!(chunk_coord(-60.0), -4);
    }

    #[test]
    fn every_view_is_the_official_one() {
        let oracle = oracle();
        let views = oracle["views"].as_object().unwrap();
        assert_eq!(
            views.len() as i32,
            MAX_VIEW_DISTANCE - MIN_VIEW_DISTANCE + 1
        );
        for (distance, rows) in views {
            let distance = distance.parse().unwrap();
            let official: HashSet<(i32, i32)> = rows
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|row| (number(&row[1])..=number(&row[2])).map(|x| (x, number(&row[0]))))
                .collect();
            assert_eq!(view((0, 0), distance), official, "distance {distance}");
        }
    }

    #[test]
    fn every_move_loads_and_forgets_like_the_official_server() {
        for case in oracle()["moves"].as_array().unwrap() {
            let distance = number(&case["distance"]);
            let sent = view(pair(&case["from"]), distance);
            let [center] = pairs(&case["centers"])[..] else {
                panic!("un seul centre par déplacement");
            };
            assert_eq!(
                chunks_to_forget(center, distance, &sent),
                pairs(&case["forgotten"])
            );
            let mut load = chunks_to_load(center, distance, &sent);
            load.sort_unstable();
            assert_eq!(load, pairs(&case["loaded"]));
        }
    }

    #[test]
    fn load_order_is_non_decreasing_distance() {
        let load = chunks_to_load((3, -2), 8, &HashSet::new());
        assert_eq!(load[0], (3, -2));
        let mut previous = -1i64;
        for &(x, z) in &load {
            let dx = (x - 3) as i64;
            let dz = (z + 2) as i64;
            let d2 = dx * dx + dz * dz;
            assert!(d2 >= previous, "distance must not decrease");
            previous = d2;
        }
    }

    #[test]
    fn nothing_already_sent_is_loaded_again() {
        assert!(chunks_to_load((0, 0), 8, &view((0, 0), 8)).is_empty());
        assert!(chunks_to_forget((0, 0), 8, &view((0, 0), 8)).is_empty());
    }

    #[test]
    fn the_edge_of_the_world_does_not_overflow() {
        let edge = chunk_coord(f64::MAX);
        assert_eq!(view((edge, -edge), 32).len(), view((0, 0), 32).len());
        assert!(!in_view((edge, edge), 32, (-edge, -edge)));
    }
}
