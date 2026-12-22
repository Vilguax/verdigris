use verdigris_protocol::collision::{Aabb, FluidKind, collision_boxes};
use verdigris_protocol::{World, is_air};

use crate::fall::{FallPlace, breaks_fall, slows_body};
use crate::item_physics::{cell, fluid_depth};
use crate::raycast::cast_ray;

const FAR: f64 = 3.0e7;
const GROUND_DEPTH: f64 = 0.2;
const SUPPORT_DEPTH: f64 = 1.0e-6;
const SWEEP_LIMIT: f64 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Surroundings {
    pub in_water: bool,
    pub climbing: Option<FallPlace>,
    pub slowed: bool,
}

pub fn loaded_states(world: &World) -> impl Fn([i32; 3]) -> i32 + '_ {
    |[x, y, z]| {
        if world.is_chunk_loaded(x >> 4, z >> 4) {
            i32::from(world.state_at(x, y, z))
        } else {
            0
        }
    }
}

pub fn is_reachable(pos: [f64; 3]) -> bool {
    pos.iter().all(|value| value.abs() < FAR)
}

pub fn in_water(bounds: &Aabb, state: &impl Fn([i32; 3]) -> i32) -> bool {
    fluid_depth(bounds, FluidKind::Water, state) > 0.0
}

pub fn survey(bounds: &Aabb, feet: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> Surroundings {
    if !is_reachable(feet) {
        return Surroundings::default();
    }
    Surroundings {
        in_water: in_water(bounds, state),
        climbing: FallPlace::climbable(state(feet.map(cell))),
        slowed: touched(bounds).any(|at| slows_body(state(at))),
    }
}

fn touched(bounds: &Aabb) -> impl Iterator<Item = [i32; 3]> + use<> {
    let low = bounds.min.map(|value| cell(value + SUPPORT_DEPTH));
    let high = bounds.max.map(|value| cell(value - SUPPORT_DEPTH));
    (low[0]..=high[0]).flat_map(move |x| {
        (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
    })
}

pub fn crossed(from: [f64; 3], to: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> Option<i32> {
    let path: [f64; 3] = std::array::from_fn(|axis| to[axis] - from[axis]);
    let length = path.iter().map(|value| value * value).sum::<f64>().sqrt();
    let hit = cast_ray(
        from,
        path,
        length.min(SWEEP_LIMIT),
        |at| state([at.x, at.y, at.z]),
        breaks_fall,
    )?;
    Some(state([hit.pos.x, hit.pos.y, hit.pos.z]))
}

pub fn ground(bounds: &Aabb, feet: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> i32 {
    let below = state([feet[0], feet[1] - GROUND_DEPTH, feet[2]].map(cell));
    if is_air(below) {
        supporting(bounds, feet, state)
    } else {
        below
    }
}

fn supporting(bounds: &Aabb, feet: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> i32 {
    let mut sole = *bounds;
    sole.min[1] = feet[1] - SUPPORT_DEPTH;
    sole.max[1] = feet[1];
    let mut reach = sole;
    reach.min[1] -= 1.0;
    let mut nearest = f64::MAX;
    let mut support = 0;
    for at in touched(&reach) {
        let found = state(at);
        let corner = at.map(f64::from);
        let holds = collision_boxes(found)
            .iter()
            .any(|part| part.offset(corner).intersects(&sole));
        let distance = (corner[0] + 0.5 - feet[0]).powi(2) + (corner[2] + 0.5 - feet[2]).powi(2);
        if holds && distance < nearest {
            nearest = distance;
            support = found;
        }
    }
    support
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::PlayerState;
    use verdigris_protocol::{GameMode, default_state_of_name};

    fn block(name: &str) -> i32 {
        default_state_of_name(name).expect(name)
    }

    fn bounds(feet: [f64; 3]) -> Aabb {
        let mut player = PlayerState::with_mode("Alice", GameMode::Survival);
        player.pos = (feet[0], feet[1], feet[2]);
        player.bounds()
    }

    fn only(target: [i32; 3], placed: i32) -> impl Fn([i32; 3]) -> i32 {
        move |at| if at == target { placed } else { 0 }
    }

    #[test]
    fn chunk_absent_ou_position_folle_sans_effet() {
        let world = World::flat().unwrap();
        let states = loaded_states(&world);
        assert_eq!(states([0, -61, 0]), 0);
        assert_eq!(world.loaded_len(), 0);
        world.chunk(0, 0);
        assert_ne!(states([0, -61, 0]), 0);
        let water = block("minecraft:water");
        for feet in [
            [f64::NAN, 0.0, 0.0],
            [0.0, f64::INFINITY, 0.0],
            [0.0, -1.0e300, 0.0],
        ] {
            assert_eq!(
                survey(&bounds(feet), feet, &|_| water),
                Surroundings::default()
            );
        }
    }

    #[test]
    fn eau_au_niveau_des_pieds() {
        let flat = |at: [i32; 3]| {
            if at[1] == 0 {
                block("minecraft:water")
            } else {
                0
            }
        };
        let wet = |y: f64| in_water(&bounds([0.5, y, 0.5]), &flat);
        assert!(wet(0.0) && wet(0.85));
        assert!(!wet(0.9) && !wet(1.0) && !wet(-1.85));
    }

    #[test]
    fn echelle_et_toile_autour_du_joueur() {
        let feet = [0.5, 0.0, 0.5];
        let around = |target, name| survey(&bounds(feet), feet, &only(target, block(name)));
        let ladder = around([0, 0, 0], "minecraft:ladder");
        assert_eq!(ladder.climbing, Some(FallPlace::Ladder));
        assert_eq!(
            around([0, 1, 0], "minecraft:ladder"),
            Surroundings::default()
        );
        assert!(around([0, 1, 0], "minecraft:cobweb").slowed);
        assert!(!around([1, 1, 0], "minecraft:cobweb").slowed);
        assert!(!around([0, 2, 0], "minecraft:cobweb").slowed);
    }

    #[test]
    fn trajet_qui_traverse_une_toile() {
        let web = block("minecraft:cobweb");
        let states = only([0, 5, 0], web);
        let down = |from: f64, to: f64| crossed([0.5, from, 0.5], [0.5, to, 0.5], &states);
        assert_eq!(down(8.0, 2.0), Some(web));
        assert_eq!(down(8.0, 6.5), None);
        assert_eq!(down(4.9, 2.0), None);
        assert_eq!(down(1.0e6, 0.0), None);
        assert_eq!(down(5.5, 5.5), None);
    }

    #[test]
    fn bloc_sous_les_pieds_puis_bloc_porteur() {
        let stone = block("minecraft:stone");
        let hay = block("minecraft:hay_block");
        let states = |at: [i32; 3]| match at {
            [0, 0, 0] => stone,
            [1, 0, 0] => hay,
            _ => 0,
        };
        let under = |x: f64, y: f64, z: f64| ground(&bounds([x, y, z]), [x, y, z], &states);
        assert_eq!(under(0.9, 1.0, 0.5), stone);
        assert_eq!(under(1.1, 1.0, 0.5), hay);
        assert_eq!(under(2.2, 1.0, 0.5), hay);
        assert_eq!(under(0.9, 1.0, 1.2), stone);
        assert_eq!(under(2.5, 1.0, 0.5), 0);
        assert_eq!(under(0.5, 3.0, 0.5), 0);
        let fence = block("minecraft:oak_fence");
        let feet = [0.5, 1.5, 0.5];
        assert_eq!(ground(&bounds(feet), feet, &only([0, 0, 0], fence)), fence);
    }
}
