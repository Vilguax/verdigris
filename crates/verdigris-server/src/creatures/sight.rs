use verdigris_protocol::BlockPos;
use verdigris_protocol::collision::{Aabb, collision_boxes};

use super::scene::Passerby;
use super::terrain::Terrain;
use crate::presence::distance_squared;
use crate::raycast::cast_ray;

const FARTHEST: f64 = 128.0;
const NEAREST_RANGE: f64 = 2.0;
const EDGE: f64 = 1.0e-7;
const INSIDE: f64 = 0.001;

fn strikes(part: &Aabb, from: [f64; 3], path: [f64; 3]) -> bool {
    let start: [f64; 3] = std::array::from_fn(|axis| from[axis] + INSIDE * path[axis]);
    if (0..3).all(|axis| (part.min[axis]..part.max[axis]).contains(&start[axis])) {
        return true;
    }
    (0..3).any(|axis| {
        if path[axis].abs() <= EDGE {
            return false;
        }
        let face = if path[axis] > 0.0 {
            part.min[axis]
        } else {
            part.max[axis]
        };
        let reached = (face - from[axis]) / path[axis];
        reached > 0.0
            && reached < 1.0
            && (0..3).filter(|&other| other != axis).all(|other| {
                let at = from[other] + reached * path[other];
                at > part.min[other] - EDGE && at < part.max[other] + EDGE
            })
    })
}

pub(crate) fn sees(terrain: &impl Terrain, from: [f64; 3], to: [f64; 3]) -> bool {
    let length = distance_squared(from, to).sqrt();
    if length > FARTHEST {
        return false;
    }
    let path = std::array::from_fn(|axis| to[axis] - from[axis]);
    let blocked = |at: BlockPos| {
        let corner = [at.x, at.y, at.z].map(f64::from);
        let hit = collision_boxes(terrain.state([at.x, at.y, at.z]))
            .iter()
            .any(|part| strikes(&part.offset(corner), from, path));
        i32::from(hit)
    };
    cast_ray(from, path, length, blocked, |hit| hit != 0).is_none()
}

pub(crate) fn nearest_player(
    players: &[Passerby],
    here: [f64; 3],
    from: [f64; 3],
    range: f64,
    suits: impl Fn(&Passerby) -> bool,
) -> Option<Passerby> {
    let range = range.max(NEAREST_RANGE);
    let mut best: Option<(f64, Passerby)> = None;
    for player in players {
        if !player.alive || distance_squared(here, player.pos) > range * range || !suits(player) {
            continue;
        }
        let distance = distance_squared(player.pos, from);
        if best.is_none_or(|(closest, _)| distance < closest) {
            best = Some((distance, *player));
        }
    }
    best.map(|(_, player)| player)
}
