use verdigris_protocol::{ItemStack, item_id_of_name, offline_uuid};

use super::bench::Bench;

const NO_ENTITY: &str = "No entity was found";

fn place(bench: &Bench, name: &str) -> ([f64; 3], [f32; 2]) {
    let sheet = bench.registry.sheet_of(offline_uuid(name)).unwrap();
    (sheet.pos, [sheet.yaw, sheet.pitch])
}

async fn crowd() -> Bench {
    let mut bench = Bench::open(&[("Chef", 4)]).await;
    for name in ["Chef", "Alice", "Bob"] {
        bench.enter(name).await;
    }
    bench
}

#[tokio::test]
async fn whole_coordinates_are_centered_and_relative_ones_are_not() {
    let mut bench = crowd().await;
    for (input, expected) in [
        ("tp Alice 0 100 0", [0.5, 100.0, 0.5]),
        ("tp Alice 0.0 100 0.0", [0.0, 100.0, 0.0]),
        ("tp Alice -5 64 -5", [-4.5, 64.0, -4.5]),
        ("tp Alice -0 64 -0", [0.5, 64.0, 0.5]),
    ] {
        bench.ask(input).await;
        assert_eq!(place(&bench, "Alice").0, expected, "{input}");
    }
    bench.ask("tp Chef 3.25 70 -8.75").await;
    bench.heard("Chef").await;
    bench.say_as("Chef", "tp Alice ~ ~1 ~").await;
    assert_eq!(place(&bench, "Alice").0, [3.25, 71.0, -8.75]);
    bench.ask("tp Chef 0.0 64 0.0 0 0").await;
    bench.heard("Chef").await;
    bench.say_as("Chef", "tp Alice ^1 ^2 ^3").await;
    let ahead = place(&bench, "Alice").0;
    let expected = [1.0, 66.0, 3.0];
    assert!(
        ahead
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 1e-6),
        "{ahead:?}"
    );
}

#[tokio::test]
async fn malformed_and_distant_coordinates_move_nobody() {
    let bench = crowd().await;
    let before = place(&bench, "Alice");
    let mut refused = Vec::new();
    for token in ["NaN", "nan", "inf", "infinity", "-inf", "+inf", "Infinity"] {
        for near in ["", "~"] {
            refused.push(format!("tp Alice {near}{token} 100 0"));
            refused.push(format!("tp Alice 0 {near}{token} 0"));
        }
    }
    refused.extend(["tp Alice ^2 ~ ~", "tp Alice abc 1 2"].map(str::to_owned));
    for input in refused {
        let answer = bench.ask(&input).await;
        assert!(answer.ends_with("<--[HERE]"), "{input} : {answer}");
    }
    let far = "Invalid position for teleport";
    bench
        .answers(&[
            ("tp Alice 30000000 0 0", far),
            ("tp Alice 0 -20000000 0", far),
            (
                "tp Alice 1e3 0 0",
                "Incorrect argument for commandtp Alice 1e3 0 0<--[HERE]",
            ),
        ])
        .await;
    assert_eq!(place(&bench, "Alice"), before);
}

#[tokio::test]
async fn a_destination_is_one_entity_and_gives_its_rotation() {
    let bench = crowd().await;
    bench
        .answers(&[
            ("tp Alice Ghost", NO_ENTITY),
            ("tp Ghost Alice", NO_ENTITY),
            (
                "tp Bob 1.5 -60 2.5 370 -100",
                "Teleported Bob to 1.500000, -60.000000, 2.500000",
            ),
            ("tp Alice Bob", "Teleported Alice to Bob"),
            ("tp @a Bob", "Teleported 3 entities to Bob"),
            (
                "tp @a 1 2 3",
                "Teleported 3 entities to 1.500000, 2.000000, 3.500000",
            ),
        ])
        .await;
    let bob = place(&bench, "Bob");
    assert_eq!(bob, ([1.5, 2.0, 3.5], [10.0, -90.0]));
    assert_eq!(place(&bench, "Alice"), bob);
}

#[tokio::test]
async fn selectors_filter_sort_and_cut() {
    let bench = crowd().await;
    for input in ["tp Chef 0 -60 0", "tp Alice 10 -60 0", "tp Bob 20 -60 0"] {
        bench.ask(input).await;
    }
    let set = |name: &str| format!("Set 5 experience levels on {name}");
    for (selector, reached) in [
        ("@a[x=1]", "3 players"),
        ("@a[x=0,y=-60,z=0,distance=..5]", "Chef"),
        ("@a[x=0,y=-60,z=0,distance=5..15]", "Alice"),
        ("@a[x=0,y=-60,z=0,sort=furthest,limit=1]", "Bob"),
        ("@a[x=0,y=-60,z=0,sort=nearest,limit=2]", "2 players"),
        ("@a[x=19,y=-61,z=-1,dx=3,dy=3,dz=3]", "Bob"),
        ("@a[name=!Bob]", "2 players"),
        ("@a[name=Bob]", "Bob"),
        ("@e[type=player,limit=1]", "Chef"),
        ("@a[level=5]", "3 players"),
        ("@a[gamemode=!creative,name=Alice]", "Alice"),
        ("@a[nbt={XpLevel:5},name=Alice]", "Alice"),
    ] {
        let answer = bench.ask(&format!("xp set {selector} 5 levels")).await;
        assert_eq!(answer, set(reached), "{selector}");
    }
    for selector in [
        "@a[level=6..]",
        "@a[nbt={XpLevel:6}]",
        "@a[name=bob]",
        "@a[tag=x]",
    ] {
        let answer = bench.ask(&format!("xp set {selector} 5 levels")).await;
        assert_eq!(answer, "No player was found", "{selector}");
    }
}

#[tokio::test]
async fn things_of_the_world_are_named_moved_and_killed() {
    let mut bench = crowd().await;
    let stone = item_id_of_name("minecraft:stone").unwrap();
    let items = &bench.registry.items;
    items.hand([5.0, -59.0, 5.0], [0.0, 0.0], ItemStack::new(stone, 3), 1);
    bench.registry.orbs.award([8.0, -60.0, 8.0], 1);
    bench
        .answers(&[
            (
                "tp @e[type=item] 1.5 -60 1.5",
                "Teleported Stone to 1.500000, -60.000000, 1.500000",
            ),
            (
                "kill @e[type=item,x=1.5,y=-60,z=1.5,distance=..1]",
                "Killed Stone",
            ),
            ("kill @e[type=item]", NO_ENTITY),
            ("kill @e[type=experience_orb]", "Killed Experience Orb"),
            ("kill @e[type=!player]", NO_ENTITY),
        ])
        .await;
    assert!(bench.registry.items.stacks().is_empty());
    assert!(!bench.heard("Chef").await.is_empty());
}

#[tokio::test]
async fn gifts_fill_the_inventory_then_fall_at_the_feet() {
    let bench = crowd().await;
    let malformed = "Malformed item: 'Item cannot be both damageable and stackable'";
    bench
        .answers(&[
            ("give Alice diamond", "Gave 1 [Diamond] to Alice"),
            (
                "give Alice minecraft:diamond 5",
                "Gave 5 [Diamond] to Alice",
            ),
            ("give @a dirt 3", "Gave 3 [Dirt] to 3 players"),
            (
                "give Alice ender_pearl 1601",
                "Can't give more than 1600 of [Ender Pearl]",
            ),
            ("give Alice stone[max_damage=10]", malformed),
            ("give Ghost stone[max_damage=10]", "No player was found"),
            (
                "give Alice diamondz",
                "Unknown item 'minecraft:diamondz'...ive Alice diamondz<--[HERE]",
            ),
            (
                "give Alice stone 0",
                "Integer must not be less than 1: found 0...ice stone 0<--[HERE]",
            ),
            (
                "give Bob diamond_sword[damage=1] 40",
                "Gave 40 [Diamond Sword] to Bob",
            ),
        ])
        .await;
    bench.settle_items();
    let sword = item_id_of_name("minecraft:diamond_sword").unwrap();
    let fallen = bench.registry.items.stacks();
    assert_eq!(fallen.len(), 5);
    let is_sword =
        |stack: &ItemStack| matches!(stack, ItemStack::Item { item, .. } if *item == sword);
    assert!(fallen.iter().all(is_sword));
}
