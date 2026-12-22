use std::collections::BTreeMap;

use verdigris_protocol::{AIR_STATE, BlockPos, block_id_of_name, state_with};
use verdigris_worldgen::lcg::Lcg;

use super::level::Effect;
use super::tests::{Scene, at, state};

const HEARTH: BlockPos = at(5, 65, 5);

fn flame(age: i32) -> u16 {
    let fire = block_id_of_name("minecraft:fire").unwrap();
    state_with(fire, &[("age", &age.to_string())]).unwrap() as u16
}

fn scene(seed: i64) -> Scene {
    let mut scene = Scene::new();
    scene.simulation.random_tick_speed = 0;
    scene.simulation.rng = Lcg::from_seed(seed);
    scene
}

type Step<'a> = (i64, &'a [(i32, i32)], &'a [((i32, i32, i32), u16)]);

fn drawn(mut from: Lcg, to: &Lcg, draws: &[(i32, i32)]) {
    for &(bound, value) in draws {
        assert_eq!(from.next_int_bounded(bound), value, "borne {bound}");
    }
    assert_eq!(from.next_long(), to.clone().next_long(), "tirages en trop");
}

#[test]
fn planks_and_wool_burn_draw_for_draw_like_the_official_server() {
    let mut scene = scene(7);
    scene.build(at(5, 64, 5), state("oak_planks"));
    scene.build(at(5, 64, 6), state("white_wool"));
    scene.place(HEARTH, flame(0));
    let steps: [Step<'_>; 5] = [
        (1, &[(10, 6)], &[((5, 65, 5), flame(0))]),
        (
            36,
            &[
                (10, 4),
                (3, 0),
                (300, 244),
                (300, 280),
                (250, 4),
                (10, 8),
                (250, 149),
                (300, 150),
                (300, 234),
                (100, 0),
                (5, 2),
                (10, 8),
                (100, 11),
                (100, 95),
                (100, 62),
            ],
            &[
                ((4, 64, 6), flame(0)),
                ((5, 64, 5), AIR_STATE),
                ((5, 65, 5), AIR_STATE),
            ],
        ),
        (
            74,
            &[
                (10, 1),
                (3, 0),
                (300, 207),
                (300, 279),
                (250, 92),
                (250, 174),
                (300, 183),
                (300, 151),
                (100, 18),
                (100, 4),
                (100, 39),
            ],
            &[],
        ),
        (
            105,
            &[
                (10, 0),
                (3, 0),
                (300, 11),
                (10, 3),
                (5, 3),
                (10, 9),
                (300, 291),
                (250, 35),
                (250, 242),
                (300, 118),
                (300, 6),
            ],
            &[((5, 64, 6), flame(0))],
        ),
        (135, &[(10, 6), (3, 2), (10, 5)], &[]),
    ];
    for (tick, draws, changes) in steps {
        let before = loop {
            let before = scene.simulation.rng.clone();
            if scene.now == tick - 1 {
                break before;
            }
            assert!(scene.changes().is_empty(), "tick {}", scene.now);
        };
        let expected: BTreeMap<_, _> = changes.iter().copied().collect();
        assert_eq!(scene.changes(), expected, "tick {tick}");
        drawn(before, &scene.simulation.rng, draws);
    }
    assert_eq!(scene.state(at(4, 64, 6)), flame(1));
}

#[test]
fn a_flame_needs_a_floor_or_fuel_and_turns_blue_on_soul_soil() {
    let mut scene = scene(1);
    let soul_fire = state("soul_fire");
    for (index, (floor, beside, placed, kept)) in [
        ("stone", "air", flame(3), true),
        ("glass", "air", flame(3), true),
        ("air", "air", flame(3), false),
        ("air", "stone", flame(3), false),
        ("air", "oak_planks", flame(3), true),
        ("soul_soil", "air", soul_fire, true),
        ("stone", "air", soul_fire, false),
    ]
    .into_iter()
    .enumerate()
    {
        let pos = at(-20 + 4 * index as i32, 90, 5);
        scene.build(pos.offset(0, -1, 0), state(floor));
        scene.build(pos.offset(1, 0, 0), state(beside));
        scene.place(pos, placed);
        scene.step();
        assert_eq!(
            scene.state(pos),
            if kept { placed } else { AIR_STATE },
            "{floor} {beside}"
        );
        scene.place(pos.offset(0, -1, 0), state("soul_sand"));
        scene.step();
        assert_eq!(
            scene.state(pos),
            if kept { soul_fire } else { AIR_STATE },
            "{floor} {beside}"
        );
    }
}

#[test]
fn a_flame_licks_the_fuel_around_it_until_a_floor_appears() {
    let mut scene = scene(1);
    scene.build(at(6, 80, 5), state("oak_planks"));
    scene.build(at(5, 81, 5), state("oak_planks"));
    scene.build(at(5, 80, 4), state("oak_door"));
    scene.place(at(5, 80, 5), flame(0));
    scene.step();
    scene.place(at(4, 80, 5), state("oak_planks"));
    scene.step();
    let fire = block_id_of_name("minecraft:fire").unwrap();
    let sides = |sides: &[(&str, &str)]| state_with(fire, sides).unwrap() as u16;
    let around = [("east", "true"), ("up", "true"), ("west", "true")];
    assert_eq!(scene.state(at(5, 80, 5)), sides(&around));
    scene.place(at(5, 79, 5), state("stone"));
    scene.step();
    assert_eq!(scene.state(at(5, 80, 5)), flame(0));
}

fn burning_hut(seed: i64, change: impl FnOnce(&mut Scene)) -> (Scene, i64) {
    let mut scene = scene(seed);
    for x in 3..=7 {
        for z in 3..=7 {
            scene.build(at(x, 64, z), state("oak_planks"));
        }
    }
    scene.place(HEARTH, flame(0));
    scene.step();
    change(&mut scene);
    let planks = |scene: &Scene| {
        let cells = (3..=7).flat_map(|x| (3..=7).map(move |z| at(x, 64, z)));
        cells
            .filter(|&pos| scene.state(pos) == state("oak_planks"))
            .count() as i64
    };
    for _ in 0..4000 {
        scene.step();
    }
    let left = planks(&scene);
    (scene, left)
}

#[test]
fn a_wooden_floor_burns_unless_nobody_is_near_or_it_rains() {
    let (scene, left) = burning_hut(3, |_| {});
    assert!(left < 15, "{left} planches");
    assert_eq!(scene.state(HEARTH), AIR_STATE);

    let (scene, left) = burning_hut(3, |scene| scene.conditions.players.clear());
    assert_eq!(left, 25);
    assert_eq!(scene.state(HEARTH), flame(0));
    assert_eq!(scene.planned(), 1);

    let (scene, left) = burning_hut(3, |scene| {
        scene.conditions.players = vec![[5.0, 65.0 - 124.0, 5.0 + 128.0]];
    });
    assert_eq!((left, scene.state(HEARTH)), (25, flame(0)));

    let (scene, left) = burning_hut(3, |scene| scene.conditions.raining = true);
    assert!(left > 20, "{left} planches");
    assert_eq!(scene.state(HEARTH), AIR_STATE);
}

#[test]
fn rain_spares_a_flame_under_a_roof_or_on_netherrack() {
    for (floor, roof, lives) in [
        ("coal_block", "stone", true),
        ("coal_block", "glass", true),
        ("coal_block", "torch", false),
        ("netherrack", "air", true),
    ] {
        let mut scene = scene(2);
        scene.conditions.raining = true;
        scene.build(at(5, 64, 5), state(floor));
        for (x, z) in [(5, 5), (4, 5), (6, 5), (5, 4), (5, 6)] {
            scene.build(at(x, 70, z), state(roof));
        }
        scene.place(HEARTH, flame(0));
        for _ in 0..400 {
            scene.step();
        }
        assert_eq!(lives, scene.state(HEARTH) != AIR_STATE, "{floor} {roof}");
    }
}

#[test]
fn a_player_who_removes_a_flame_is_heard_but_a_dying_one_is_silent() {
    let events = |scene: &mut Scene| -> Vec<i32> {
        let effects = scene.step().effects.into_iter();
        effects
            .filter_map(|effect| match effect {
                Effect::Event { kind, .. } => Some(kind),
                _ => None,
            })
            .collect()
    };
    let mut scene = scene(1);
    scene.place(at(5, 64, 5), flame(0));
    assert!(events(&mut scene).is_empty());
    scene.place(at(5, 64, 5), AIR_STATE);
    assert_eq!(events(&mut scene), [1009]);
    scene.place(at(5, 64, 5), flame(0));
    scene.step();
    scene.place(at(5, 63, 5), AIR_STATE);
    assert!(events(&mut scene).is_empty());
    assert_eq!(scene.state(at(5, 64, 5)), AIR_STATE);
}

#[test]
fn lava_lights_what_burns_nearby_but_only_around_a_player() {
    for (fuel, watched, lit) in [
        ("oak_planks", true, true),
        ("chest", true, true),
        ("stone", true, false),
        ("oak_planks", false, false),
    ] {
        let mut scene = scene(4);
        scene.simulation.random_tick_speed = 100;
        if !watched {
            scene.conditions.players.clear();
        }
        scene.build(at(5, 64, 5), state("lava"));
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            scene.build(at(5 + dx, 64, 5 + dz), state("stone"));
            scene.build(at(5 + 2 * dx, 65, 5 + 2 * dz), state(fuel));
        }
        let mut flames = 0;
        for _ in 0..200 {
            let changes = scene.changes();
            flames += changes
                .values()
                .filter(|&&state| super::fire::is_fire(state))
                .count();
        }
        assert_eq!(flames > 0, lit, "{fuel} {watched}");
        assert_eq!(scene.state(at(5, 64, 5)), state("lava"));
    }
}

#[test]
fn burnt_tnt_is_lit_instead_of_dropped() {
    let mut scene = scene(4);
    let charge = at(5, 64, 5);
    scene.build(at(5, 63, 5), state("obsidian"));
    scene.build(charge, state("tnt"));
    scene.place(HEARTH, flame(0));
    while scene.state(charge) == state("tnt") {
        assert!(scene.now < 2000);
        assert_eq!(scene.simulation.bodies.list.len(), 0);
        let burnt = scene.step().effects;
        let lit = scene.state(charge) != state("tnt");
        let hiss = |effect: &Effect| matches!(effect, Effect::Sound(noise) if noise.name == "minecraft:entity.tnt.primed");
        assert_eq!(burnt.iter().any(hiss), lit);
        assert!(
            !burnt
                .iter()
                .any(|effect| matches!(effect, Effect::Drop { .. }))
        );
    }
    assert_eq!(scene.simulation.bodies.list.len(), 1);
}
