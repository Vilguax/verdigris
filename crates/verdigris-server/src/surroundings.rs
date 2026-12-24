use verdigris_protocol::collision::{Aabb, FluidKind, collision_boxes, is_full_collision};
use verdigris_protocol::{World, is_air, property_of, state_to_block};

use crate::fall::{FallPlace, breaks_fall, slows_body};
use crate::item_physics::{cell, fluid_depth, fluid_height};
use crate::player::{
    CROUCHING_HEIGHT, EYE_HEIGHT, HALF_WIDTH, SNEAKING_EYE_HEIGHT, STANDING_HEIGHT,
};
use crate::raycast::cast_ray;
use crate::vitals::Immersion;

const SMALL_VOLUME: f32 = 0.512;
const FAR: f64 = 3.0e7;
const GROUND_DEPTH: f64 = 0.2;
const SUPPORT_DEPTH: f64 = 1.0e-6;
const SWEEP_LIMIT: f64 = 64.0;
const CRAWLING_HEIGHT: f64 = 0.6;
const CRAWLING_EYE_HEIGHT: f64 = 0.4;
const HEAD_HALF_WIDTH: f64 = HALF_WIDTH * 0.8;
const HEAD_HALF_HEIGHT: f64 = 5.0e-7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Posture {
    #[default]
    Standing,
    Crouching,
    Crawling,
}

impl Posture {
    pub(crate) fn height(self) -> f64 {
        match self {
            Posture::Standing => STANDING_HEIGHT,
            Posture::Crouching => CROUCHING_HEIGHT,
            Posture::Crawling => CRAWLING_HEIGHT,
        }
    }

    pub(crate) fn eye_height(self) -> f64 {
        match self {
            Posture::Standing => EYE_HEIGHT,
            Posture::Crouching => SNEAKING_EYE_HEIGHT,
            Posture::Crawling => CRAWLING_EYE_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Gait {
    pub sneaking: bool,
    pub flying: bool,
    pub swimming: bool,
}

impl Gait {
    fn posture(self) -> Posture {
        if self.swimming {
            Posture::Crawling
        } else if self.sneaking && !self.flying {
            Posture::Crouching
        } else {
            Posture::Standing
        }
    }

    pub fn swims(self, sprinting: bool, before: Immersion, now: Immersion) -> bool {
        let under = self.swimming || before == Immersion::Submerged;
        sprinting && !self.flying && under && now != Immersion::Dry
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stance {
    pub feet: [f64; 3],
    pub posture: Posture,
}

impl Stance {
    pub fn is_reachable(&self) -> bool {
        is_reachable(self.feet)
    }

    pub(crate) fn tramples(&self) -> bool {
        let width = 2.0 * HALF_WIDTH as f32;
        width * width * self.posture.height() as f32 > SMALL_VOLUME
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.feet;
        Aabb {
            min: [x - HALF_WIDTH, y, z - HALF_WIDTH],
            max: [x + HALF_WIDTH, y + self.posture.height(), z + HALF_WIDTH],
        }
    }

    pub fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.feet;
        [x, y + self.posture.eye_height(), z]
    }

    pub(crate) fn fits(&self, posture: Posture, state: &impl Fn([i32; 3]) -> i32) -> bool {
        let body = Stance { posture, ..*self }.bounds();
        !collides(&body, state)
    }

    pub fn settle(&self, gait: Gait, state: &impl Fn([i32; 3]) -> i32) -> Posture {
        let wanted = gait.posture();
        if !self.is_reachable() || self.fits(wanted, state) {
            wanted
        } else if !self.fits(Posture::Crawling, state) {
            self.posture
        } else if self.fits(Posture::Crouching, state) {
            Posture::Crouching
        } else {
            Posture::Crawling
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Surroundings {
    pub water: Immersion,
    pub climbing: Option<FallPlace>,
    pub slowed: bool,
    pub stifled: bool,
    pub lava: bool,
    pub flames: f32,
    pub embers: f32,
}

fn collides(body: &Aabb, state: &impl Fn([i32; 3]) -> i32) -> bool {
    let body = body.inflate([-SUPPORT_DEPTH; 3]);
    let mut reach = body;
    reach.min[1] -= 1.0;
    touched(&reach).any(|at| {
        let corner = at.map(f64::from);
        collision_boxes(state(at))
            .iter()
            .any(|part| part.offset(corner).intersects(&body))
    })
}

pub fn suffocates(state: i32) -> bool {
    if is_air(state) {
        return false;
    }
    let name = state_to_block(state).name.as_str();
    let sunken = matches!(
        name,
        "minecraft:mud" | "minecraft:soul_sand" | "minecraft:dirt_path" | "minecraft:farmland"
    );
    let airy = name.ends_with("_leaves")
        || name.ends_with("glass")
        || name.ends_with("copper_grate")
        || matches!(name, "minecraft:mangrove_roots" | "minecraft:chorus_flower");
    sunken || is_full_collision(state) && !airy
}

fn stifles(eye: [f64; 3], state: &impl Fn([i32; 3]) -> i32) -> bool {
    let head =
        Aabb { min: eye, max: eye }.inflate([HEAD_HALF_WIDTH, HEAD_HALF_HEIGHT, HEAD_HALF_WIDTH]);
    let low = head.min.map(cell);
    let high = head.max.map(cell);
    let mut cells = (low[0]..=high[0]).flat_map(|x| {
        (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
    });
    cells.any(|at| {
        let found = state(at);
        let corner = at.map(f64::from);
        suffocates(found)
            && collision_boxes(found)
                .iter()
                .any(|part| part.offset(corner).intersects(&head))
    })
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

pub fn immersion(stance: &Stance, state: &impl Fn([i32; 3]) -> i32) -> Immersion {
    if fluid_depth(&stance.bounds(), FluidKind::Water, state) <= 0.0 {
        return Immersion::Dry;
    }
    let eye = stance.eye();
    let at = eye.map(cell);
    let covered = fluid_height(at, FluidKind::Water, state)
        .is_some_and(|height| eye[1] < f64::from(at[1]) + height);
    if covered && state_to_block(state(at)).name != "minecraft:bubble_column" {
        Immersion::Submerged
    } else {
        Immersion::Wading
    }
}

pub fn survey(stance: &Stance, state: &impl Fn([i32; 3]) -> i32) -> Surroundings {
    if !stance.is_reachable() {
        return Surroundings::default();
    }
    let bounds = stance.bounds();
    let mut around = Surroundings {
        water: immersion(stance, state),
        climbing: FallPlace::climbable(state(stance.feet.map(cell))),
        stifled: stifles(stance.eye(), state),
        lava: fluid_depth(&bounds, FluidKind::Lava, state) > 0.0,
        ..Surroundings::default()
    };
    for at in touched(&bounds) {
        let found = state(at);
        if is_air(found) {
            continue;
        }
        around.slowed |= slows_body(found);
        around.flames = around.flames.max(flames(found));
        around.embers = around.embers.max(embers(found));
    }
    around
}

fn flames(state: i32) -> f32 {
    match state_to_block(state).name.as_str() {
        "minecraft:fire" => 1.0,
        "minecraft:soul_fire" => 2.0,
        _ => 0.0,
    }
}

fn embers(state: i32) -> f32 {
    let heat = match state_to_block(state).name.as_str() {
        "minecraft:campfire" => 1.0,
        "minecraft:soul_campfire" => 2.0,
        _ => return 0.0,
    };
    if property_of(state, "lit") == Some("true") {
        heat
    } else {
        0.0
    }
}

pub fn is_hot_floor(state: i32) -> bool {
    state_to_block(state).name == "minecraft:magma_block"
}

pub(crate) fn touched(bounds: &Aabb) -> impl Iterator<Item = [i32; 3]> + use<> {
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

pub fn ground(stance: &Stance, state: &impl Fn([i32; 3]) -> i32) -> i32 {
    ground_cell(stance, state).1
}

pub fn ground_cell(stance: &Stance, state: &impl Fn([i32; 3]) -> i32) -> ([i32; 3], i32) {
    let feet = stance.feet;
    let below = [feet[0], feet[1] - GROUND_DEPTH, feet[2]].map(cell);
    let found = state(below);
    if is_air(found) {
        supporting(stance, state)
    } else {
        (below, found)
    }
}

fn supporting(stance: &Stance, state: &impl Fn([i32; 3]) -> i32) -> ([i32; 3], i32) {
    let feet = stance.feet;
    let mut sole = stance.bounds();
    sole.min[1] = feet[1] - SUPPORT_DEPTH;
    sole.max[1] = feet[1];
    let mut reach = sole;
    reach.min[1] -= 1.0;
    let mut nearest = f64::MAX;
    let mut support = (feet.map(cell), 0);
    for at in touched(&reach) {
        let found = state(at);
        let corner = at.map(f64::from);
        let holds = collision_boxes(found)
            .iter()
            .any(|part| part.offset(corner).intersects(&sole));
        let distance = (corner[0] + 0.5 - feet[0]).powi(2) + (corner[2] + 0.5 - feet[2]).powi(2);
        if holds && distance < nearest {
            nearest = distance;
            support = (at, found);
        }
    }
    support
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;
    use verdigris_protocol::{default_state_of_name, state_with, with_property};

    use super::*;

    pub(crate) const POSTURES: &str = include_str!("../../../tests-data/player-postures.json");

    fn block(name: &str) -> i32 {
        default_state_of_name(name).expect(name)
    }

    fn at(x: f64, y: f64, z: f64) -> Stance {
        Stance {
            feet: [x, y, z],
            posture: Posture::Standing,
        }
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
        for stance in [
            at(f64::NAN, 0.0, 0.0),
            at(0.0, f64::INFINITY, 0.0),
            at(0.0, -1.0e300, 0.0),
        ] {
            assert_eq!(survey(&stance, &|_| water), Surroundings::default());
            assert_eq!(
                stance.settle(Gait::default(), &|_| water),
                Posture::Standing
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
        let water = |y: f64| immersion(&at(0.5, y, 0.5), &flat);
        for y in [0.0, 0.85, -0.7, -1.7] {
            assert_eq!(water(y), Immersion::Wading, "{y}");
        }
        for y in [0.9, 1.0, -1.85] {
            assert_eq!(water(y), Immersion::Dry, "{y}");
        }
        for y in [-1.6, -1.0, -0.74] {
            assert_eq!(water(y), Immersion::Submerged, "{y}");
        }
    }

    #[test]
    fn oeil_sous_l_eau_selon_la_posture_et_le_bloc() {
        let column = |name| {
            let filled = block(name);
            move |at: [i32; 3]| if at[1] < 2 { filled } else { 0 }
        };
        let look = |y: f64, posture, name| {
            let feet = [0.5, y, 0.5];
            immersion(&Stance { feet, posture }, &column(name))
        };
        let water = "minecraft:water";
        assert_eq!(look(0.4, Posture::Standing, water), Immersion::Wading);
        assert_eq!(look(0.4, Posture::Crouching, water), Immersion::Submerged);
        assert_eq!(look(1.4, Posture::Crawling, water), Immersion::Submerged);
        let bubbles = "minecraft:bubble_column";
        assert_eq!(look(0.0, Posture::Standing, bubbles), Immersion::Wading);
        let kelp = "minecraft:kelp_plant";
        assert_eq!(look(0.0, Posture::Standing, kelp), Immersion::Submerged);
    }

    #[test]
    fn blocs_qui_etouffent_comme_mesure() {
        for name in [
            "stone",
            "ice",
            "frosted_ice",
            "packed_ice",
            "slime_block",
            "barrier",
            "beacon",
            "shulker_box",
            "mud",
            "soul_sand",
            "dirt_path",
            "farmland",
            "magma_block",
            "redstone_block",
            "observer",
            "piston",
            "spawner",
            "trial_spawner",
            "vault",
            "sand",
            "hay_block",
        ] {
            assert!(suffocates(block(&format!("minecraft:{name}"))), "{name}");
        }
        for name in [
            "air",
            "glass",
            "white_stained_glass",
            "tinted_glass",
            "oak_leaves",
            "honey_block",
            "copper_grate",
            "waxed_copper_grate",
            "chorus_flower",
            "mangrove_roots",
            "sculk_shrieker",
            "composter",
            "enchanting_table",
            "oak_slab",
            "oak_stairs",
            "powder_snow",
            "azalea",
            "water",
        ] {
            assert!(!suffocates(block(&format!("minecraft:{name}"))), "{name}");
        }
        let slab = state_to_block(block("minecraft:oak_slab")).id;
        assert!(suffocates(state_with(slab, &[("type", "double")]).unwrap()));
        let piston = state_to_block(block("minecraft:piston")).id;
        let open = state_with(piston, &[("extended", "true")]).unwrap();
        assert!(!suffocates(open));
    }

    #[test]
    fn tete_dans_un_mur() {
        let stone = block("minecraft:stone");
        let stifled = |x: f64, name: &str| {
            let wall = block(name);
            let states = move |at: [i32; 3]| if at[0] == 1 { wall } else { 0 };
            survey(&at(x, 0.0, 0.5), &states).stifled
        };
        assert!(stifled(1.5, "minecraft:stone") && stifled(0.8, "minecraft:stone"));
        assert!(!stifled(0.75, "minecraft:stone"));
        assert!(!stifled(1.5, "minecraft:glass"));
        let below = survey(&at(0.5, 0.0, 0.5), &only([0, 0, 0], stone));
        assert!(!below.stifled);
    }

    #[test]
    fn la_posture_change_aux_memes_ticks_que_sur_le_jar() {
        let data: Value = serde_json::from_str(POSTURES).unwrap();
        let [stone, water] = ["stone", "water"].map(|name| block(&format!("minecraft:{name}")));
        let slab = with_property(block("minecraft:oak_slab"), "type", "top").unwrap();
        let mut ticks = 0;
        for case in data["stances"].as_array().unwrap() {
            let words: Vec<&str> = case[0].as_str().unwrap().split(' ').collect();
            let is = |word: &str| words.contains(&word);
            if is("elytres") {
                continue;
            }
            let mut stance = at(0.5, 0.0, 0.5);
            let mut gait = Gait {
                sneaking: is("accroupi"),
                flying: is("vol"),
                swimming: false,
            };
            let mut before = Immersion::Dry;
            for (tick, told) in case[1].as_str().unwrap().split(' ').enumerate() {
                let depth = match tick {
                    2.. if is("baisse") => 1,
                    2.. if is("vide") => 0,
                    _ if is("eau") => 4,
                    _ if is("bassin") => 2,
                    _ => i32::from(is("mare")),
                };
                let state = |[_, y, _]: [i32; 3]| match y {
                    1 if is("dalle") => slab,
                    1 if is("plafond") => stone,
                    -1 => stone,
                    y if (0..depth).contains(&y) => water,
                    _ => 0,
                };
                let sprinting = is("sprint") && !(is("ralentit") && tick >= 2);
                let now = survey(&stance, &state).water;
                gait.swimming = gait.swims(sprinting, before, now);
                stance.posture = stance.settle(gait, &state);
                before = now;
                let wanted = match told {
                    "swimming" => Posture::Crawling,
                    "crouching" => Posture::Crouching,
                    _ => Posture::Standing,
                };
                assert_eq!(stance.posture, wanted, "{case} tick {tick}");
                ticks += 1;
            }
        }
        assert_eq!(ticks, 68);
    }

    #[test]
    fn posture_reduite_quand_la_tete_ne_passe_pas() {
        let stone = block("minecraft:stone");
        let settled = |stance: Stance, sneaking, height: i32| {
            let gait = Gait {
                sneaking,
                ..Gait::default()
            };
            stance.settle(gait, &move |at: [i32; 3]| {
                if at[1] == height { stone } else { 0 }
            })
        };
        let standing = at(0.5, 0.0, 0.5);
        assert_eq!(settled(standing, false, 2), Posture::Standing);
        assert_eq!(settled(standing, true, 2), Posture::Crouching);
        assert_eq!(settled(standing, false, 1), Posture::Crawling);
        assert_eq!(settled(standing, true, 1), Posture::Crawling);
        assert_eq!(settled(standing, false, 0), Posture::Standing);
        assert_eq!(settled(at(0.5, 0.4, 0.5), false, 2), Posture::Crouching);
        let crawling = Stance {
            posture: Posture::Crawling,
            ..standing
        };
        assert_eq!(settled(crawling, false, 0), Posture::Crawling);
        assert_eq!(settled(crawling, false, 2), Posture::Standing);
        assert!(!survey(&crawling, &only([0, 1, 0], stone)).stifled);
    }

    #[test]
    fn echelle_et_toile_autour_du_joueur() {
        let around = |target, name| survey(&at(0.5, 0.0, 0.5), &only(target, block(name)));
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
    fn chaleur_autour_du_joueur() {
        let around = |state| survey(&at(0.5, 0.0, 0.5), &only([0, 0, 0], state));
        let heat = |state| {
            let found = around(state);
            (found.lava, found.flames, found.embers)
        };
        assert_eq!(heat(block("minecraft:lava")), (true, 0.0, 0.0));
        assert_eq!(heat(block("minecraft:fire")), (false, 1.0, 0.0));
        assert_eq!(heat(block("minecraft:soul_fire")), (false, 2.0, 0.0));
        let campfire =
            |name: &str, lit| state_with(state_to_block(block(name)).id, &[("lit", lit)]).unwrap();
        let plain = "minecraft:campfire";
        assert_eq!(heat(campfire(plain, "true")), (false, 0.0, 1.0));
        assert_eq!(heat(campfire(plain, "false")), (false, 0.0, 0.0));
        let soul = "minecraft:soul_campfire";
        assert_eq!(heat(campfire(soul, "true")), (false, 0.0, 2.0));
        assert!(is_hot_floor(block("minecraft:magma_block")));
        assert!(!is_hot_floor(0));
        let beside = survey(
            &at(0.5, 0.0, 0.5),
            &only([1, 0, 0], block("minecraft:lava")),
        );
        assert_eq!(beside, Surroundings::default());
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
        let under = |x: f64, y: f64, z: f64| ground(&at(x, y, z), &states);
        assert_eq!(under(0.9, 1.0, 0.5), stone);
        assert_eq!(under(1.1, 1.0, 0.5), hay);
        assert_eq!(under(2.2, 1.0, 0.5), hay);
        assert_eq!(under(0.9, 1.0, 1.2), stone);
        assert_eq!(under(2.5, 1.0, 0.5), 0);
        assert_eq!(under(0.5, 3.0, 0.5), 0);
        let fence = block("minecraft:oak_fence");
        let post = only([0, 0, 0], fence);
        assert_eq!(ground(&at(0.5, 1.5, 0.5), &post), fence);
    }
}
