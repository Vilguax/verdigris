use std::sync::Arc;

use tokio::task::spawn_blocking;
use tracing::warn;
use verdigris_protocol::chunk::blocks_rain;
use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::physics_tables::{
    block_has_tag, fluid_state, is_legacy_solid, is_top_full,
};
use verdigris_protocol::survival::{OVERWORLD, set_default_spawn_position_payload};
use verdigris_protocol::{BlockPos, GameMode, WORLD_MAX_Y, WORLD_MIN_Y, World, state_to_block};
use verdigris_worldgen::lcg::Lcg;

use crate::creatures::wrap;
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::spawn_position;
use crate::surroundings::{Posture, Stance};
use crate::teleport::seed_rng;

const FARTHEST: i32 = 30_000_000;
const HIGHEST: i32 = 20_000_000;
const STEEPEST: f32 = 90.0;
const BORDER: i32 = 29_999_984;
const MOST_COLUMNS: i64 = 1_024;
const STRIDE: i64 = 17;
const FORCED_LIFT: f64 = 0.1;
const OPEN_BLOCKS: [&str; 3] = [
    "minecraft:all_signs",
    "minecraft:banners",
    "minecraft:pressure_plates",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpawnPoint {
    pub(crate) pos: [i32; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum Home {
    #[default]
    World,
    Forced(SpawnPoint),
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Landing {
    pub(crate) pos: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) homeless: bool,
}

pub(crate) fn is_within([x, y, z]: [i32; 3]) -> bool {
    let sides = -FARTHEST..FARTHEST;
    sides.contains(&x) && sides.contains(&z) && (-HIGHEST..HIGHEST).contains(&y)
}

impl SpawnPoint {
    pub(crate) fn new(pos: [i32; 3], yaw: f32, pitch: f32) -> Self {
        SpawnPoint {
            pos,
            yaw: wrap(yaw),
            pitch: pitch.clamp(-STEEPEST, STEEPEST),
        }
    }

    pub(crate) fn natural(world: &World) -> Self {
        SpawnPoint::new(
            spawn_position(world).map(|axis| axis.floor() as i32),
            0.0,
            0.0,
        )
    }

    pub(crate) fn corner(&self) -> [f64; 3] {
        self.pos.map(f64::from)
    }

    fn above(&self, lift: f64) -> [f64; 3] {
        let [x, y, z] = self.corner();
        [x + 0.5, y + lift, z + 0.5]
    }

    pub(crate) fn middle(&self) -> [f64; 3] {
        self.above(0.5)
    }

    pub(crate) fn payload(&self) -> Vec<u8> {
        let [x, y, z] = self.pos;
        set_default_spawn_position_payload(OVERWORLD, BlockPos { x, y, z }, self.yaw, self.pitch)
    }

    pub(crate) fn read(stored: &Compound) -> Option<Self> {
        let dimension = stored.get("dimension")?.as_text()?;
        let Some(Tag::IntArray(pos)) = stored.get("pos") else {
            return None;
        };
        let pos = pos.as_slice().try_into().ok().filter(|pos| is_within(*pos));
        let angle = |name| {
            let angle = stored.get(name).map_or(Some(0.0), Tag::as_f64)? as f32;
            angle.is_finite().then_some(angle)
        };
        (dimension == OVERWORLD).then_some(SpawnPoint::new(pos?, angle("yaw")?, angle("pitch")?))
    }

    pub(crate) fn write(&self, stored: &mut Compound) {
        stored.set("dimension", Tag::text(OVERWORLD));
        stored.set("pos", Tag::IntArray(self.pos.to_vec()));
        stored.set("yaw", Tag::Float(self.yaw));
        stored.set("pitch", Tag::Float(self.pitch));
    }
}

impl Home {
    pub(crate) fn read(root: &Compound) -> Self {
        let Some(stored) = root.get("respawn") else {
            return Home::World;
        };
        let stored = stored.as_compound();
        let forced = stored.filter(|stored| {
            let forced = stored.get("forced").and_then(Tag::as_i32);
            forced.is_some_and(|forced| forced != 0)
        });
        forced
            .and_then(SpawnPoint::read)
            .map_or(Home::Unread, Home::Forced)
    }

    pub(crate) fn write(&self, root: &mut Compound) {
        match self {
            Home::World => {
                root.remove("respawn");
            }
            Home::Forced(point) => {
                let mut stored = Compound::new();
                point.write(&mut stored);
                stored.set("forced", Tag::Byte(1));
                root.set("respawn", Tag::Compound(stored));
            }
            Home::Unread => {}
        }
    }
}

struct Site<'w>(&'w World);

impl Site<'_> {
    fn state(&self, [x, y, z]: [i32; 3]) -> i32 {
        i32::from(self.0.state_at(x, y, z))
    }

    fn wet(&self, at: [i32; 3]) -> bool {
        fluid_state(self.state(at)).is_some()
    }

    fn holds(&self, [x, y, z]: [i32; 3]) -> bool {
        let body = Stance {
            feet: SpawnPoint::new([x, y, z], 0.0, 0.0).above(0.0),
            posture: Posture::Standing,
        };
        !self.wet([x, y, z])
            && !self.wet([x, y + 1, z])
            && body.fits(Posture::Standing, &|at| self.state(at))
    }

    fn ground(&self, x: i32, z: i32) -> Option<[i32; 3]> {
        let mut depths = (WORLD_MIN_Y..=WORLD_MAX_Y).rev();
        let top = depths.find(|y| blocks_rain(self.state([x, *y, z]) as u16))?;
        let mut below = (WORLD_MIN_Y..=top).rev().map(|y| [x, y, z]);
        let floor = below.find(|at| self.wet(*at) || is_top_full(self.state(*at)))?;
        let feet = [x, floor[1] + 1, z];
        (!self.wet(floor) && self.holds(feet)).then_some(feet)
    }

    fn climb(&self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        let mut feet = [x, y.min(WORLD_MAX_Y + 1), z];
        while feet[1] <= WORLD_MAX_Y && !self.holds(feet) {
            feet[1] += 1;
        }
        while feet[1] > WORLD_MIN_Y + 1 && self.holds([x, feet[1] - 1, z]) {
            feet[1] -= 1;
        }
        feet
    }

    fn is_open(&self, at: [i32; 3]) -> bool {
        let state = self.state(at);
        let block = state_to_block(state).id;
        let dry = !is_legacy_solid(state) && fluid_state(state).is_none();
        dry || OPEN_BLOCKS.iter().any(|tag| block_has_tag(block, tag))
    }

    fn accepts(&self, [x, y, z]: [i32; 3]) -> bool {
        self.is_open([x, y, z]) && self.is_open([x, y + 1, z])
    }
}

fn columns([x, _, z]: [i32; 3], radius: i32, dice: &mut Lcg) -> impl Iterator<Item = (i32, i32)> {
    let room = BORDER.saturating_sub(x.abs().max(z.abs()));
    let radius = radius.min(room).max(0);
    let side = i64::from(radius) * 2 + 1;
    let count = side.saturating_mul(side).min(MOST_COLUMNS);
    let step = if count > STRIDE - 1 {
        STRIDE
    } else {
        count - 1
    };
    let start = i64::from(dice.next_int_bounded(count as i32));
    (0..count).map(move |rank| {
        let cell = (start + step * rank) % count;
        let away = |cells: i64| cells as i32 - radius;
        (x + away(cell % side), z + away(cell / side))
    })
}

fn around(world: &World, point: &SpawnPoint, radius: Option<i32>, dice: &mut Lcg) -> [f64; 3] {
    let site = Site(world);
    let found = radius
        .and_then(|radius| columns(point.pos, radius, dice).find_map(|(x, z)| site.ground(x, z)));
    let feet = found.unwrap_or_else(|| site.climb(point.pos));
    SpawnPoint::new(feet, 0.0, 0.0).above(0.0)
}

fn find(registry: &PlayerRegistry, world: &World, home: Home) -> Landing {
    if let Home::Forced(point) = home
        && Site(world).accepts(point.pos)
    {
        return Landing {
            pos: point.above(FORCED_LIFT),
            yaw: point.yaw,
            pitch: point.pitch,
            homeless: false,
        };
    }
    let point = registry.world_spawn(world);
    let adventurous = registry.default_gamemode() == GameMode::Adventure;
    let radius = registry.rules.number(Rule::RespawnRadius);
    let mut dice = Lcg::from_seed(seed_rng() as i64);
    Landing {
        pos: around(world, &point, (!adventurous).then_some(radius), &mut dice),
        yaw: point.yaw,
        pitch: point.pitch,
        homeless: matches!(home, Home::Forced(_)),
    }
}

pub(crate) async fn land(
    registry: &Arc<PlayerRegistry>,
    world: &Arc<World>,
    home: Home,
) -> Landing {
    let (registry, world) = (Arc::clone(registry), Arc::clone(world));
    let found = spawn_blocking(move || find(&registry, &world, home)).await;
    found.unwrap_or_else(|err| {
        warn!(erreur = %err, "point d'apparition introuvable");
        Landing {
            pos: crate::PLAY_SPAWN_FALLBACK,
            yaw: 0.0,
            pitch: 0.0,
            homeless: false,
        }
    })
}

pub(crate) async fn world_spawn(registry: &Arc<PlayerRegistry>, world: &Arc<World>) -> SpawnPoint {
    let (registry, world) = (Arc::clone(registry), Arc::clone(world));
    let found = spawn_blocking(move || registry.world_spawn(&world)).await;
    found.unwrap_or(SpawnPoint::new([0; 3], 0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::Value;
    use verdigris_protocol::default_state_of_name;

    use super::*;

    const LANDINGS: &str = include_str!("../../../tests-data/landings.json");

    fn whole(value: &Value) -> [i32; 3] {
        [0, 1, 2].map(|axis| value[axis].as_i64().unwrap() as i32)
    }

    fn replay(kind: &str, check: impl Fn(&World, SpawnPoint, &Value)) {
        let cases: Value = serde_json::from_str(LANDINGS).unwrap();
        for case in cases[kind].as_array().unwrap() {
            let world = World::flat().unwrap();
            for block in case["blocks"].as_array().unwrap() {
                let [x, y, z] = whole(block);
                let name = format!("minecraft:{}", block[3].as_str().unwrap());
                let state = default_state_of_name(&name).unwrap();
                world.set_state(x, y, z, state as u16);
            }
            check(
                &world,
                SpawnPoint::new(whole(&case["point"]), 0.0, 0.0),
                case,
            );
        }
    }

    #[test]
    fn a_world_spawn_lands_where_the_official_server_does() {
        replay("world", |world, point, case| {
            for (mode, radius) in [("survival", Some(0)), ("adventure", None)] {
                let Some(expected) = case.get(mode) else {
                    continue;
                };
                let landed = around(world, &point, radius, &mut Lcg::from_seed(3));
                let landed = serde_json::json!(landed);
                assert_eq!(&landed, expected, "{} {mode}", case["case"]);
            }
        });
    }

    #[test]
    fn a_forced_point_is_followed_when_the_official_server_follows_it() {
        replay("forced", |world, point, case| {
            let accepted = Site(world).accepts(point.pos);
            assert_eq!(accepted, case["accepted"], "{}", case["case"]);
        });
    }

    #[test]
    fn the_radius_scatters_the_landings_of_the_world_spawn() {
        let world = World::flat().unwrap();
        let registry = PlayerRegistry::new("motd", 20);
        registry.move_world_spawn(SpawnPoint::new([100, -60, 100], 30.0, 5.0));
        let scattered = |radius| {
            registry.rules.set(Rule::RespawnRadius, radius);
            let landings = (0..60).map(|_| find(&registry, &world, Home::World));
            let landings: Vec<Landing> = landings.collect();
            assert!(landings.iter().all(|it| (it.yaw, it.pitch) == (30.0, 5.0)));
            let reach = f64::from(radius);
            let near = |it: &Landing| (it.pos[0] - 100.5).abs().max((it.pos[2] - 100.5).abs());
            assert!(
                landings
                    .iter()
                    .all(|it| near(it) <= reach && it.pos[1] == -60.0)
            );
            let places = landings.iter().map(|it| it.pos.map(f64::to_bits));
            places.collect::<HashSet<_>>().len()
        };
        assert_eq!(scattered(0), 1);
        assert!(scattered(2) > 5);
    }

    #[test]
    fn the_columns_of_a_radius_are_tried_once_each() {
        let mut dice = Lcg::from_seed(9);
        for (radius, count) in [(0, 1), (1, 9), (2, 25), (10, 441), (1_000, 1_024)] {
            let tried: HashSet<(i32, i32)> = columns([7, 0, -7], radius, &mut dice).collect();
            assert_eq!(tried.len(), count, "rayon {radius}");
            let inside = |(x, z): &(i32, i32)| (x - 7).abs().max((z + 7).abs()) <= radius;
            assert!(tried.iter().all(inside));
        }
        let mut far = columns([i32::MAX, 0, 0], i32::MAX, &mut dice);
        assert_eq!(far.next(), Some((i32::MAX, 0)), "borné au bord du monde");
    }

    #[test]
    fn a_lost_home_brings_back_to_the_world_spawn() {
        let world = World::flat().unwrap();
        let registry = PlayerRegistry::new("motd", 20);
        let inside = SpawnPoint::new([5, -62, 5], 90.0, 45.0);
        let lost = find(&registry, &world, Home::Forced(inside));
        assert_eq!((lost.pos, lost.homeless), ([0.5, -60.0, 0.5], true));
        let outside = SpawnPoint::new([5, -60, 5], 90.0, 45.0);
        let kept = find(&registry, &world, Home::Forced(outside));
        assert_eq!((kept.pos, kept.homeless), ([5.5, -59.9, 5.5], false));
        assert_eq!((kept.yaw, kept.pitch), (90.0, 45.0));
        assert!(!find(&registry, &world, Home::Unread).homeless);
    }

    #[test]
    fn a_home_keeps_the_shape_of_the_player_file() {
        let mut root = Compound::new();
        let point = SpawnPoint::new([5, -60, -5], 450.0, 100.0);
        Home::Forced(point).write(&mut root);
        let stored = root.get("respawn").unwrap().as_compound().unwrap();
        assert_eq!(stored.get("pos"), Some(&Tag::IntArray(vec![5, -60, -5])));
        assert_eq!(stored.get("yaw"), Some(&Tag::Float(90.0)));
        assert_eq!(stored.get("pitch"), Some(&Tag::Float(90.0)));
        assert_eq!(stored.get("forced"), Some(&Tag::Byte(1)));
        assert_eq!(Home::read(&root), Home::Forced(point));

        let bed = |name: &str, tag| {
            let mut stored = stored.clone();
            stored.set(name, tag);
            let mut root = Compound::new();
            root.set("respawn", Tag::Compound(stored));
            root
        };
        for mut foreign in [
            bed("forced", Tag::Byte(0)),
            bed("dimension", Tag::text("minecraft:the_nether")),
            bed("pos", Tag::IntArray(vec![1, 2])),
            bed("pos", Tag::IntArray(vec![FARTHEST, 0, 0])),
            bed("yaw", Tag::Float(f32::INFINITY)),
        ] {
            let before = foreign.clone();
            let home = Home::read(&foreign);
            assert_eq!(home, Home::Unread);
            home.write(&mut foreign);
            assert_eq!(foreign, before, "gardé tel quel");
        }
        Home::World.write(&mut root);
        assert_eq!(root.get("respawn"), None);
    }
}
