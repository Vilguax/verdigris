use std::collections::HashMap;

use serde_json::{Value, from_value};
use verdigris_protocol::collision::FluidKind;
use verdigris_protocol::physics_tables::FluidState;
use verdigris_protocol::{
    AIR_STATE, BlockPos, ItemStack, block_id_of_name, block_item_of_state, state_with,
};

use super::bodies::{at_rest, body_at, fall, slowed};
use super::level::Effect;
use super::tests::{Scene, at, state};
use super::{Outcome, Simulation};
use crate::current::push;
use crate::presence::scene::{packets, scene as watched};

const BODIES: &str = include_str!("../../../../tests-data/falling-bodies.json");

type Row = (i32, f64, f64, f64, f64, f64, f64, bool);

struct Case {
    name: String,
    kind: String,
    blocks: Vec<[i32; 7]>,
    pos: [f64; 3],
    velocity: [f64; 3],
    ticks: Vec<Row>,
}

impl Case {
    fn read(case: &Value) -> Case {
        Case {
            name: from_value(case["name"].clone()).unwrap(),
            kind: from_value(case["kind"].clone()).unwrap(),
            blocks: from_value(case["blocks"].clone()).unwrap(),
            pos: from_value(case["pos"].clone()).unwrap(),
            velocity: from_value(case["velocity"].clone()).unwrap(),
            ticks: from_value(case["ticks"].clone()).unwrap(),
        }
    }

    fn first_gap(&self, ground: &HashMap<i32, i32>) -> Option<String> {
        let state = |[x, y, z]: [i32; 3]| {
            self.blocks
                .iter()
                .rev()
                .find(|b| {
                    (b[0]..=b[3]).contains(&x)
                        && (b[1]..=b[4]).contains(&y)
                        && (b[2]..=b[5]).contains(&z)
                })
                .map(|b| b[6])
                .or_else(|| ground.get(&y).copied())
                .unwrap_or(0)
        };
        let mut body = body_at(self.pos, self.velocity, self.kind == "falling_block");
        let mut now = 0;
        for &(tick, x, y, z, vx, vy, vz, on_ground) in &self.ticks {
            while now < tick {
                now += 1;
                fall(&mut body, &state);
                body.velocity = slowed(body.velocity);
                if body.on_ground {
                    body.velocity = at_rest(body.velocity);
                }
                if self.kind == "tnt" {
                    push(&body.bounds(), &mut body.velocity, &state);
                }
            }
            let gap = body
                .pos
                .iter()
                .chain(&body.velocity)
                .zip([x, y, z, vx, vy, vz])
                .map(|(got, want)| (got - want).abs())
                .fold(0.0, f64::max);
            if gap > 1e-12 || body.on_ground != on_ground {
                return Some(format!(
                    "{} {} tick {tick}: {body:?} au lieu de {:?} {on_ground}",
                    self.kind,
                    self.name,
                    [x, y, z, vx, vy, vz]
                ));
            }
        }
        None
    }
}

#[test]
fn bodies_move_like_on_the_official_server() {
    let raw: Value = serde_json::from_str(BODIES).unwrap();
    let ground: Vec<(i32, i32)> = from_value(raw["ground"].clone()).unwrap();
    let ground = ground.into_iter().collect();
    let cases = raw["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 70);
    let gaps: Vec<String> = cases
        .iter()
        .filter_map(|case| Case::read(case).first_gap(&ground))
        .collect();
    assert_eq!(gaps, [""; 0]);
}

fn drop_from(height: i32, block: u16) -> (Scene, BlockPos) {
    let scene = Scene::new();
    scene.place(at(5, 64 + height, 5), block);
    (scene, at(5, 64, 5))
}

fn wait(scene: &mut Scene, ticks: usize, done: impl Fn(&Scene) -> bool) -> (i64, Vec<Effect>) {
    let mut effects = Vec::new();
    for _ in 0..ticks {
        effects.extend(scene.step().effects);
        if done(scene) {
            return (scene.now, effects);
        }
    }
    panic!("toujours en attente apres {ticks} ticks");
}

fn landed(scene: &Scene) -> bool {
    scene.now > 6 && scene.simulation.bodies.list.is_empty()
}

fn crushes(effects: &[Effect]) -> Vec<f32> {
    let amount = |effect: &Effect| match effect {
        Effect::Crush(crush) => Some(crush.amount),
        _ => None,
    };
    effects.iter().filter_map(amount).collect()
}

fn events(effects: &[Effect]) -> Vec<(i32, i32)> {
    let event = |effect: &Effect| match effect {
        Effect::Event { kind, data, .. } => Some((*kind, *data)),
        _ => None,
    };
    effects.iter().filter_map(event).collect()
}

fn drops(effects: &[Effect]) -> Vec<ItemStack> {
    let stack = |effect: &Effect| match effect {
        Effect::Drop { stack, .. } => Some(stack.clone()),
        _ => None,
    };
    effects.iter().filter_map(stack).collect()
}

fn item(block: u16) -> ItemStack {
    ItemStack::new(block_item_of_state(i32::from(block)).unwrap(), 1)
}

fn made(name: &str, properties: &[(&str, &str)]) -> u16 {
    let block = block_id_of_name(&format!("minecraft:{name}")).unwrap();
    state_with(block, properties).unwrap() as u16
}

#[test]
fn sand_follows_the_official_positions() {
    let (mut scene, floor) = drop_from(6, state("sand"));
    let expected = [
        (2, 69.96, Some(-0.03920000076293945)),
        (3, 69.88079999923706, None),
        (4, 69.76318399697875, None),
        (10, 68.29271922587557, None),
    ];
    for (tick, height, speed) in expected {
        while scene.now < tick {
            scene.step();
        }
        let body = &scene.simulation.bodies.list[0].body;
        assert!((body.pos[1] + 124.0 - height).abs() < 1e-12, "tick {tick}");
        assert!(speed.is_none_or(|speed| speed == body.velocity[1]));
        assert_eq!(scene.state(at(5, 70, 5)), AIR_STATE);
    }
    wait(&mut scene, 40, landed);
    assert_eq!(scene.state(floor), state("sand"));
}

#[test]
fn sand_lands_on_the_official_tick_from_every_height() {
    let heights = [
        (1, 8),
        (2, 11),
        (3, 14),
        (4, 16),
        (5, 18),
        (6, 19),
        (7, 21),
        (8, 22),
        (10, 25),
        (15, 31),
        (20, 36),
        (30, 45),
        (40, 53),
        (64, 70),
    ];
    for (height, tick) in heights {
        let (mut scene, floor) = drop_from(height, state("gravel"));
        let (now, effects) = wait(&mut scene, 90, landed);
        assert_eq!((now, scene.state(floor)), (tick, state("gravel")));
        assert_eq!(effects, []);
    }
}

#[test]
fn falling_sand_sends_the_captured_packets() {
    let (registry, world, mut channels) = watched(1);
    let mut simulation = Simulation::seeded(1);
    let sand = state("sand");
    let start = BlockPos { x: 5, y: -57, z: 5 };
    world.place_state(start, sand, 99);
    let mut seen = Vec::new();
    for tick in 1..=15 {
        registry.tick_time();
        simulation.tick(&registry, &world);
        let found = packets(&mut channels[0]);
        seen.extend(found.into_iter().map(|(id, body)| (tick, id, body)));
    }
    let order: Vec<(i32, i32)> = seen.iter().map(|&(tick, id, _)| (tick, id)).collect();
    assert_eq!(
        order,
        [
            (1, 0x08),
            (2, 0x08),
            (2, 0x00),
            (2, 0x01),
            (2, 0x65),
            (2, 0x00),
            (2, 0x36),
            (14, 0x08),
            (14, 0x08),
            (14, 0x25),
            (14, 0x4E),
        ]
    );
    let id = &seen[10].2[1..];
    let packed = start.to_long().to_be_bytes();
    let spawn = &seen[3].2;
    assert_eq!(spawn[..id.len()], *id);
    let rest = &spawn[id.len() + 16..];
    assert_eq!(rest[0], 52);
    let place: Vec<u8> = [5.5f64, -57.0, 5.5]
        .iter()
        .flat_map(|part| part.to_be_bytes())
        .collect();
    assert_eq!(rest[1..25], place[..]);
    assert_eq!(rest[25..], [0, 0, 0, 0, sand as u8]);
    assert_eq!(seen[4].2, [id, &[8, 10], &packed, &[0xFF]].concat());
    assert_eq!(seen[6].2, [id, &[0; 7]].concat());
    let floor = BlockPos { y: -60, ..start }.to_long().to_be_bytes();
    let settled = [&floor[..], &[sand as u8]].concat();
    assert_eq!([&seen[8].2, &seen[9].2], [&settled, &settled]);
}

#[test]
fn an_anvil_hurts_by_its_height_and_wears_out() {
    for height in 1..=24 {
        let (mut scene, floor) = drop_from(height, state("anvil"));
        let (_, effects) = wait(&mut scene, 60, landed);
        let blocks = match height {
            3 | 4 => height,
            _ => height - 1,
        };
        let expected = (blocks > 0).then(|| (blocks * 2).min(40) as f32);
        assert_eq!(crushes(&effects), Vec::from_iter(expected), "{height}");
        assert_eq!(events(&effects), [(1031, 0)]);
        let there = scene.state(floor);
        if height >= 20 {
            assert_eq!(there, state("chipped_anvil"));
        } else {
            assert!([state("anvil"), state("chipped_anvil")].contains(&there));
        }
    }
    let (mut scene, floor) = drop_from(20, state("damaged_anvil"));
    let (_, effects) = wait(&mut scene, 60, landed);
    assert_eq!(scene.state(floor), AIR_STATE);
    assert_eq!(events(&effects), [(1029, 0)]);
    assert_eq!(drops(&effects), []);
}

#[test]
fn sand_replaces_or_breaks_according_to_the_ground() {
    let sand = state("sand");
    let water = FluidState::source(FluidKind::Water).block_state();
    for ground in [
        AIR_STATE,
        state("short_grass"),
        made("snow", &[("layers", "1")]),
        water,
    ] {
        let (mut scene, floor) = drop_from(3, sand);
        scene.build(floor, ground);
        let (_, effects) = wait(&mut scene, 40, landed);
        assert_eq!(scene.state(floor), sand, "{ground}");
        assert_eq!(drops(&effects), [], "{ground}");
    }
    for ground in [
        state("torch"),
        made("oak_slab", &[("type", "bottom")]),
        made("snow", &[("layers", "2")]),
        state("soul_sand"),
        state("farmland"),
    ] {
        let (mut scene, floor) = drop_from(3, sand);
        scene.build(floor, ground);
        let (_, effects) = wait(&mut scene, 40, landed);
        assert_eq!(scene.state(floor), ground);
        assert_eq!(scene.state(at(5, 65, 5)), AIR_STATE, "{ground}");
        assert_eq!(drops(&effects), [item(sand)], "{ground}");
    }
    let (mut scene, floor) = drop_from(3, sand);
    scene.build(floor, state("oak_leaves"));
    wait(&mut scene, 40, landed);
    assert_eq!(scene.state(at(5, 65, 5)), sand);
}

#[test]
fn powder_snow_bears_sand_unless_it_falls_from_too_high() {
    let snow = state("powder_snow");
    for (height, bears) in [(1, true), (2, true), (3, true), (4, false), (6, false)] {
        let (mut scene, floor) = drop_from(height, state("sand"));
        scene.build(floor, snow);
        let settled = |scene: &Scene| scene.now > 6 && scene.simulation.bodies.list.is_empty();
        let (_, effects) = wait(&mut scene, 60, settled);
        let above = scene.state(at(5, 65, 5));
        assert_eq!(scene.state(floor), snow);
        assert_eq!(above == state("sand"), bears, "{height}");
        assert_eq!(drops(&effects).is_empty(), bears, "{height}");
    }
}

#[test]
fn a_cobweb_holds_the_sand_until_it_gives_up() {
    let (mut scene, floor) = drop_from(3, state("sand"));
    scene.build(floor, state("cobweb"));
    for _ in 0..400 {
        scene.step();
    }
    assert_eq!(scene.simulation.bodies.list.len(), 1);
    let (_, effects) = wait(&mut scene, 300, landed);
    assert_eq!(drops(&effects), [item(state("sand"))]);
    assert_eq!(scene.state(floor), state("cobweb"));
}

#[test]
fn powder_hardens_against_water() {
    let (powder, solid) = (state("white_concrete_powder"), state("white_concrete"));
    let water = FluidState::source(FluidKind::Water).block_state();
    let (mut scene, floor) = drop_from(3, powder);
    scene.build(floor, water);
    let (_, effects) = wait(&mut scene, 40, landed);
    assert_eq!(scene.state(floor), solid);
    assert_eq!(drops(&effects), []);

    let mut scene = Scene::new();
    scene.build(at(6, 64, 5), water);
    scene.place(floor, powder);
    scene.step();
    assert_eq!(scene.state(floor), solid, "pose contre l'eau");

    let mut scene = Scene::new();
    scene.build(floor, powder);
    scene.build(at(5, 63, 5), water);
    scene.place(at(5, 65, 5), state("stone"));
    scene.step();
    assert_eq!(scene.state(floor), powder, "eau dessous seulement");
    scene.place(at(4, 64, 5), water);
    scene.step();
    assert_eq!(scene.state(floor), solid, "eau posee a cote");
}

#[test]
fn suspicious_sand_never_settles() {
    let brittle = state("suspicious_sand");
    let (mut scene, floor) = drop_from(3, brittle);
    let (now, effects) = wait(&mut scene, 40, landed);
    assert_eq!((now, scene.state(floor)), (14, AIR_STATE));
    assert_eq!(events(&effects), [(2001, i32::from(brittle))]);
    assert_eq!(drops(&effects), []);
}

#[test]
fn a_dragon_egg_waits_five_ticks() {
    let (mut scene, floor) = drop_from(1, state("dragon_egg"));
    for _ in 0..4 {
        scene.step();
    }
    assert_eq!(scene.state(at(5, 65, 5)), state("dragon_egg"));
    scene.step();
    assert_eq!(scene.state(at(5, 65, 5)), AIR_STATE);
    wait(&mut scene, 20, landed);
    assert_eq!(scene.state(floor), state("dragon_egg"));
}

fn spike(direction: &str, thickness: &str) -> u16 {
    made(
        "pointed_dripstone",
        &[("vertical_direction", direction), ("thickness", thickness)],
    )
}

#[test]
fn a_loose_stalactite_falls_whole_and_hurts_by_its_length() {
    for (length, height, blow) in [(1, 2, 6.0), (1, 3, 18.0), (7, 2, 7.0), (9, 2, 9.0)] {
        let mut scene = Scene::new();
        let top = 63 + height + length;
        scene.build(at(5, top + 1, 5), state("stone"));
        for y in 64 + height..=top {
            let thickness = if y == 64 + height { "tip" } else { "middle" };
            scene.build(at(5, y, 5), spike("down", thickness));
        }
        scene.place(at(5, top + 1, 5), AIR_STATE);
        let (_, effects) = wait(&mut scene, 60, landed);
        assert_eq!(crushes(&effects), [blow], "{length} depuis {height}");
        assert_eq!(drops(&effects).len(), length as usize);
        assert_eq!(events(&effects), vec![(1045, 0); length as usize]);
    }
}

#[test]
fn a_loose_stalagmite_breaks_where_it_stands() {
    let mut scene = Scene::new();
    scene.build(at(5, 64, 5), state("stone"));
    scene.build(at(5, 65, 5), spike("up", "tip"));
    scene.place(at(5, 64, 5), AIR_STATE);
    let Outcome { effects, .. } = scene.step();
    assert_eq!(scene.state(at(5, 65, 5)), AIR_STATE);
    assert_eq!(drops(&effects), [item(state("pointed_dripstone"))]);
    assert!(scene.simulation.bodies.list.is_empty());
}

#[test]
fn a_supported_stack_only_falls_when_disturbed() {
    let mut scene = Scene::new();
    let sand = state("sand");
    for y in 66..=69 {
        scene.build(at(5, y, 5), sand);
    }
    for _ in 0..5 {
        scene.step();
    }
    assert_eq!(scene.state(at(5, 66, 5)), sand, "rien ne l'a touche");
    scene.place(at(6, 66, 5), state("stone"));
    wait(&mut scene, 60, landed);
    for y in 64..=67 {
        assert_eq!(scene.state(at(5, y, 5)), sand, "{y}");
    }
    assert_eq!(scene.state(at(5, 68, 5)), AIR_STATE);
}

#[test]
fn sand_at_the_edge_of_the_loaded_world_stays_put() {
    let mut scene = Scene::new();
    let edge = at(47, 70, 5);
    scene.place(edge, state("sand"));
    for _ in 0..30 {
        scene.step();
    }
    assert_eq!(scene.state(edge), state("sand"));
    let bottom = BlockPos { x: 5, y: -64, z: 5 };
    scene.place(bottom, state("sand"));
    wait(&mut scene, 200, |scene| {
        scene.now > 40 && scene.simulation.bodies.list.is_empty()
    });
    assert_eq!(scene.state(bottom), AIR_STATE);
}
