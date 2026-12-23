use verdigris_protocol::collision::{Aabb, collision_boxes};

use crate::item_physics::cell;

const EDGE: f64 = 1.0e-7;
const INSIDE: f64 = 0.001;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Wall {
    pub(crate) at: [i32; 3],
    pub(crate) point: [f64; 3],
}

fn between(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| to[axis] - from[axis])
}

fn along(from: [f64; 3], path: [f64; 3], share: f64) -> [f64; 3] {
    std::array::from_fn(|axis| from[axis] + share * path[axis])
}

fn entered(part: &Aabb, from: [f64; 3], path: [f64; 3], best: f64) -> Option<f64> {
    let mut best = best;
    let mut found = None;
    for axis in 0..3 {
        if path[axis].abs() <= EDGE {
            continue;
        }
        let face = if path[axis] > 0.0 {
            part.min[axis]
        } else {
            part.max[axis]
        };
        let share = (face - from[axis]) / path[axis];
        let beside = (0..3).filter(|&other| other != axis).all(|other| {
            let at = from[other] + share * path[other];
            part.min[other] - EDGE < at && at < part.max[other] + EDGE
        });
        if 0.0 < share && share < best && beside {
            best = share;
            found = Some(share);
        }
    }
    found
}

pub(crate) fn touched(part: &Aabb, from: [f64; 3], to: [f64; 3]) -> Option<[f64; 3]> {
    let path = between(from, to);
    let share = entered(part, from, path, 1.0)?;
    Some(along(from, path, share))
}

fn stopped(parts: &[Aabb], corner: [f64; 3], from: [f64; 3], to: [f64; 3]) -> Option<[f64; 3]> {
    let path = between(from, to);
    let [x, y, z] = path;
    if parts.is_empty() || x * x + y * y + z * z < EDGE {
        return None;
    }
    let start = along(from, path, INSIDE);
    let holds = |part: &Aabb| {
        (0..3).all(|axis| (part.min[axis]..part.max[axis]).contains(&(start[axis] - corner[axis])))
    };
    if parts.iter().any(holds) {
        return Some(start);
    }
    let mut nearest = None;
    for part in parts {
        let best = nearest.unwrap_or(1.0);
        nearest = entered(&part.offset(corner), from, path, best).or(nearest);
    }
    nearest.map(|share| along(from, path, share))
}

fn cross<R>(
    from: [f64; 3],
    to: [f64; 3],
    mut visit: impl FnMut([i32; 3]) -> Option<R>,
) -> Option<R> {
    if from == to {
        return None;
    }
    let path = between(from, to);
    let start = along(from, path, -EDGE);
    let end = along(to, path, EDGE);
    let path = between(start, end);
    let mut at = start.map(cell);
    if let Some(found) = visit(at) {
        return Some(found);
    }
    let step = path.map(|side| (side > 0.0) as i32 - (side < 0.0) as i32);
    let pace = path.map(|side| {
        if side == 0.0 {
            f64::MAX
        } else {
            1.0 / side.abs()
        }
    });
    let mut next: [f64; 3] = std::array::from_fn(|axis| {
        let past = start[axis] - start[axis].floor();
        let left = if path[axis] > 0.0 { 1.0 - past } else { past };
        pace[axis] * left
    });
    while next.iter().any(|share| *share <= 1.0) {
        let [x, y, z] = next;
        let axis = if x < y {
            if x < z { 0 } else { 2 }
        } else if y < z {
            1
        } else {
            2
        };
        at[axis] += step[axis];
        next[axis] += pace[axis];
        if let Some(found) = visit(at) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn wall(
    from: [f64; 3],
    to: [f64; 3],
    mut state: impl FnMut([i32; 3]) -> i32,
) -> Option<Wall> {
    cross(from, to, |at| {
        let parts = collision_boxes(state(at));
        stopped(parts, at.map(f64::from), from, to).map(|point| Wall { at, point })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use serde_json::Value;

    use super::*;
    use crate::creatures::stage::point;

    pub(crate) const RAYS: &str = include_str!("../../../tests-data/sight-rays.json");

    const STOPS: usize = 1642;
    const GROUND: i32 = 63;
    const STONE_STATE: i32 = 1;
    const CUBE: Aabb = Aabb {
        min: [0.0; 3],
        max: [1.0; 3],
    };

    fn visited(from: [f64; 3], to: [f64; 3]) -> Vec<[i32; 3]> {
        let mut found = Vec::new();
        cross(from, to, |at| {
            found.push(at);
            None::<()>
        });
        found
    }

    pub(crate) fn terrain(data: &Value) -> impl Fn([i32; 3]) -> i32 + use<> {
        let cells: HashMap<[i32; 3], i32> = data["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cell| [0, 1, 2, 3].map(|rank| cell[rank].as_i64().unwrap() as i32))
            .map(|[x, y, z, state]| ([x, y, z], state))
            .collect();
        move |at| {
            let ground = if at[1] == GROUND { STONE_STATE } else { 0 };
            cells.get(&at).copied().unwrap_or(ground)
        }
    }

    #[test]
    fn chaque_rayon_du_jar_s_arrete_au_meme_point() {
        let data: Value = serde_json::from_str(RAYS).unwrap();
        let state = terrain(&data);
        let looks = data["looks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|look| (look, 3));
        let rays = data["rays"].as_array().unwrap().iter().map(|ray| (ray, 2));
        let mut stops = 0;
        for (ray, rank) in looks.chain(rays) {
            let told = Some(&ray[rank]).filter(|told| *told != "").map(point);
            let found = wall(point(&ray[0]), point(&ray[1]), &state);
            assert_eq!(found.map(|wall| wall.point), told, "{ray}");
            stops += usize::from(told.is_some());
        }
        assert_eq!(stops, STOPS);
    }

    #[test]
    fn un_rayon_pose_sur_une_frontiere_touche_aussi_la_case_d_avant() {
        let both = [[1, 0, 0], [0, 0, 0]];
        assert_eq!(visited([1.0, 0.5, 0.5], [0.5, 0.5, 0.5]), both);
        assert_eq!(
            visited([0.5, 0.5, 0.5], [1.0, 0.5, 0.5]),
            [[0, 0, 0], [1, 0, 0]]
        );
        let through = [[0, 0, 0], [1, 0, 0], [2, 0, 0]];
        assert_eq!(visited([0.5, 0.5, 0.5], [2.5, 0.5, 0.5]), through);
        assert_eq!(visited([0.5; 3], [0.5; 3]), [[0; 3]; 0]);
    }

    #[test]
    fn un_rayon_qui_rase_une_face_est_arrete() {
        for y in [0.0, 1.0] {
            let hit = stopped(&[CUBE], [0.0; 3], [-1.0, y, 0.5], [2.0, y, 0.5]);
            assert_eq!(hit.map(|[x, ..]| x.abs() < 1.0e-12), Some(true), "{y}");
        }
        let above = 1.0 + 2.0e-7;
        let missed = stopped(&[CUBE], [0.0; 3], [-1.0, above, 0.5], [2.0, above, 0.5]);
        assert_eq!(missed, None);
    }
}
