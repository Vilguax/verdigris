use verdigris_protocol::play::packet_ids::serverbound::MOVE_PLAYER_ROT;

use super::*;

const MAIN: u8 = 0;
const OFF: u8 = 1;
const SWAP: u8 = 7;
const DROP: u8 = 4;
const BLOCK_CHANGED_ACK: i32 = 0x04;
const PACK_SLOT: u16 = 9;
const RAISED: [u8; 3] = [8, 0, 1];
const LOWERED: [u8; 3] = [8, 0, 0];
const FULL: i64 = 40;
const SHORT: i64 = 5;
const SOUTH: [f32; 2] = [0.0, 0.0];
const NORTH: [f32; 2] = [180.0, 0.0];
const STAND: [f64; 3] = [2.5, -60.0, 1.5];
const BESIDE: [f64; 3] = [4.5, -60.0, 1.5];
const EYES: f64 = 1.62_f32 as f64;
const BELOW_EYES: f64 = 0.1_f32 as f64;
const TWANG: &str = "minecraft:entity.arrow.shoot";

fn id(name: &str) -> i32 {
    item_id_of_name(&format!("minecraft:{name}")).unwrap()
}

fn enchanted(levels: &[(&str, i32)]) -> ItemComponents {
    let registry = network_data().registry("minecraft:enchantment").unwrap();
    let mut value = Vec::new();
    write_var_int(levels.len() as i32, &mut value);
    for (name, level) in levels {
        let enchantment = registry.entry_id(&format!("minecraft:{name}")).unwrap();
        write_var_int(enchantment, &mut value);
        write_var_int(*level, &mut value);
    }
    let ty = component_type_id("minecraft:enchantments").unwrap();
    ItemComponents::EMPTY.with(ty, value).unwrap()
}

impl Client {
    async fn stow(&mut self, slot: u16, stack: &ItemStack) {
        self.send(SET_CREATIVE_MODE_SLOT, |body| {
            write_u16(slot, body);
            match stack {
                ItemStack::Empty => body.push(0),
                ItemStack::Item {
                    item,
                    count,
                    components,
                } => {
                    write_var_int(*count, body);
                    write_var_int(*item, body);
                    components.write_delimited(body);
                }
            }
        })
        .await;
    }

    async fn equip(&mut self, items: &[(u16, ItemStack)]) {
        self.play_in("creative").await;
        for slot in [
            FIRST_HOTBAR_SLOT,
            FIRST_HOTBAR_SLOT + 1,
            PACK_SLOT,
            OFFHAND_SLOT,
        ] {
            let wanted = items.iter().find(|(place, _)| *place == slot);
            let stack = wanted.map_or(ItemStack::Empty, |(_, stack)| stack.clone());
            self.stow(slot, &stack).await;
        }
        self.play_in("survival").await;
    }

    async fn raise(&mut self, hand: u8, [yaw, pitch]: [f32; 2]) {
        self.send(USE_ITEM, |body| {
            body.push(hand);
            write_var_int(7, body);
            body.extend(yaw.to_be_bytes());
            body.extend(pitch.to_be_bytes());
        })
        .await;
    }

    async fn look(&mut self, [yaw, pitch]: [f32; 2]) {
        self.send(MOVE_PLAYER_ROT, |body| {
            body.extend(yaw.to_be_bytes());
            body.extend(pitch.to_be_bytes());
            body.push(1);
        })
        .await;
    }
}

fn poses(entity: i32, pose: [u8; 3]) -> impl Fn(&Packet) -> bool {
    move |packet| {
        let data = about(SET_ENTITY_DATA, entity)(packet);
        data.is_some_and(|data| data.starts_with(&pose))
    }
}

fn arrows_of(seen: &[Packet], archer: i32, kind: &str) -> Vec<i32> {
    let wanted = static_registry_id(ENTITY_TYPE_REGISTRY, &format!("minecraft:{kind}"));
    let mut owner = Vec::new();
    write_var_int(archer, &mut owner);
    let added = seen
        .iter()
        .filter(|(id, body)| *id == ADD_ENTITY && body.ends_with(&owner));
    added
        .map(|(_, body)| kind_of(body))
        .filter(|(_, kind)| Some(*kind) == wanted)
        .map(|(entity, _)| entity)
        .collect()
}

fn departure(seen: &[Packet], arrow: i32) -> ([f64; 3], [f64; 3]) {
    let found = followed(seen, arrow);
    let body = &found[0].1;
    let (_, used) = read_var_int(&body[16..]).unwrap().unwrap();
    let speed = &body[16 + used + 24..];
    (place(&body[16 + used..]), read_velocity(speed).unwrap().0)
}

fn shows(entity: i32, slot: u8, stack: ItemStack) -> impl Fn(&Packet) -> bool {
    let mut wanted = vec![slot];
    write_item_stack(&stack, &mut wanted);
    move |packet| about(SET_EQUIPMENT, entity)(packet).is_some_and(|worn| worn == wanted)
}

fn worn(name: &str, damage: i32) -> ItemStack {
    ItemStack::with_components(id(name), 1, ItemComponents::EMPTY.with_damage(damage))
}

fn wall(world: &World) {
    let stone = default_state_of_name("minecraft:stone").unwrap();
    for x in -2..=6 {
        for y in -60..=-56 {
            world.set_state(x, y, 14, stone as u16);
        }
    }
}

#[tokio::test]
async fn un_joueur_tire_a_l_arc_et_l_autre_voit_le_bras_la_fleche_et_le_retrait() {
    let world = TestWorld::prepared(wall, |players| players).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    bob.stop_at(BESIDE).await;
    let bow = ItemStack::new(id("bow"), 1);
    let quiver = ItemStack::new(id("arrow"), 5);
    let gear = [(FIRST_HOTBAR_SLOT, bow), (PACK_SLOT, quiver)];
    alice.equip(&gear).await;

    let (mut own, mut seen) = (Vec::new(), Vec::new());
    alice.raise(MAIN, SOUTH).await;
    let tense = poses(archer, RAISED);
    alice.watch(&mut own, |own| own.iter().any(&tense)).await;
    alice.linger(&mut own, FULL).await;
    assert!(own.contains(&(BLOCK_CHANGED_ACK, vec![7])));
    assert!(arrows_of(&own, archer, "arrow").is_empty());
    alice.act(RELEASE).await;

    let used = shows(archer, 0, worn("bow", 1));
    let planted = plays(SOUND, "minecraft:entity.arrow.hit");
    let over = |seen: &[Packet]| seen.iter().any(&used) && seen.iter().any(&planted);
    bob.watch(&mut seen, over).await;
    let spent = slot_shows(PACK_SLOT, ItemStack::new(id("arrow"), 4));
    let scratched = slot_shows(FIRST_HOTBAR_SLOT, worn("bow", 1));
    let over = |own: &[Packet]| own.iter().any(&scratched) && own.iter().any(&planted);
    alice.watch(&mut own, over).await;

    let twang = plays(SOUND, TWANG);
    let loose = poses(archer, LOWERED);
    let [arrow] = arrows_of(&seen, archer, "arrow")[..] else {
        panic!("une seule flèche attendue");
    };
    assert!(rank(&seen, &tense) < rank(&seen, about_any(arrow)));
    for told in [&own, &seen] {
        assert_eq!(arrows_of(told, archer, "arrow"), [arrow]);
        let ranks = [
            rank(told, about_any(arrow)),
            rank(told, &twang),
            rank(told, &loose),
        ];
        assert!(ranks.is_sorted(), "flèche, son, bras baissé : {ranks:?}");
        let ([x, y, z], [_, _, speed]) = departure(told, arrow);
        assert_eq!([x, y, z], [2.5, -60.0 + EYES - BELOW_EYES, 1.5]);
        assert!((2.8..3.2).contains(&speed), "{speed}");
        let first = &followed(told, arrow)[1..4];
        let critical = (SET_ENTITY_DATA, vec![8, 0, 1, 0xFF]);
        assert_eq!([&first[0], &first[2]], [&critical, &critical]);
        assert_eq!(
            (first[1].0, &first[1].1[..6]),
            (MOVE_ENTITY_POS_ROT, &[0; 6][..])
        );
    }
    assert!(rank(&seen, &loose) < rank(&seen, &used));
    let slots = [
        rank(&own, &loose),
        rank(&own, &spent),
        rank(&own, &scratched),
    ];
    assert!(slots.is_sorted(), "bras, munition, arc : {slots:?}");
    assert!(!seen.iter().any(&spent) && !own.iter().any(&used));

    let ([x, y, _], _) = departure(&seen, arrow);
    alice.linger(&mut own, SHORT).await;
    alice.stop_at([x, y.floor() - 1.0, 13.0]).await;
    let taken =
        |packet: &Packet| packet.0 == TAKE_ITEM_ENTITY && numbers(&packet.1) == [arrow, archer, 1];
    bob.watch(&mut seen, |seen| {
        seen.iter().any(taken) && seen.iter().any(|packet| removes(packet, arrow))
    })
    .await;
    let back = slot_shows(PACK_SLOT, ItemStack::new(id("arrow"), 5));
    alice.watch(&mut own, |own| own.iter().any(&back)).await;
    world.close().await;
}

fn about_any(entity: i32) -> impl Fn(&Packet) -> bool {
    move |(id, body)| *id == ADD_ENTITY && kind_of(body).0 == entity
}

#[tokio::test]
async fn les_fleches_d_un_joueur_blessent_une_vache_et_un_autre_joueur() {
    const HIT_PLAYER: [u8; 5] = [6, 0, 0, 0, 0];
    const PIT: [f64; 3] = [8.5, -62.0, 4.5];
    let dig = |world: &World| {
        for y in [-62, -61] {
            world.set_state(8, y, 4, 0);
        }
    };
    let world = TestWorld::prepared(dig, |players| players).await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let archer = alice.entity_id;
    alice.stop_at([8.5, -60.0, 3.2]).await;
    bob.stop_at([8.5, -60.0, -5.5]).await;
    let bow = ItemStack::new(id("bow"), 1);
    let quiver = ItemStack::new(id("arrow"), 5);
    alice
        .equip(&[(FIRST_HOTBAR_SLOT, bow), (OFFHAND_SLOT, quiver)])
        .await;
    let cow = world.players.spawn_creature("minecraft:cow", PIT).unwrap();

    let (mut own, mut seen) = (Vec::new(), Vec::new());
    for (victim, aim) in [(cow, [0.0, 58.5]), (bob.entity_id, NORTH)] {
        alice.raise(MAIN, SOUTH).await;
        alice.linger(&mut own, FULL).await;
        alice.look(aim).await;
        alice.act(RELEASE).await;
        let struck = |seen: &[Packet]| {
            seen.iter()
                .any(|one| about(DAMAGE_EVENT, victim)(one).is_some())
        };
        alice.watch(&mut own, struck).await;
        bob.watch(&mut seen, struck).await;
        for told in [&own, &seen] {
            let arrow = *arrows_of(told, archer, "arrow").last().unwrap();
            let blow = told.iter().find_map(about(DAMAGE_EVENT, victim)).unwrap();
            assert_eq!(numbers(&blow), [damage::ARROW, archer + 1, arrow + 1]);
        }
        let arrow = *arrows_of(&seen, archer, "arrow").last().unwrap();
        let gone = |seen: &[Packet]| seen.iter().any(|one| removes(one, arrow));
        alice.watch(&mut own, gone).await;
        bob.watch(&mut seen, gone).await;
    }
    let hurt = |seen: &[Packet]| gauges(seen).iter().any(|health| *health < 20.0);
    bob.watch(&mut seen, hurt).await;
    let health = *gauges(&seen).last().unwrap();
    assert!((9.0..=14.0).contains(&health), "{health}");
    assert!(own.contains(&(GAME_EVENT, HIT_PLAYER.to_vec())));
    let wounded = |seen: &[Packet]| {
        let health = last_health(&followed(seen, cow));
        health.is_some_and(|health| health <= 4.0)
    };
    bob.watch(&mut seen, wounded).await;
    world.close().await;
}

#[tokio::test]
async fn arc_relache_aussitot_vide_ou_creatif() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    let bow = ItemStack::new(id("bow"), 1);
    let twang = plays(SOUND, TWANG);
    let tense = poses(archer, RAISED);
    let loose = poses(archer, LOWERED);
    let gear = [
        (FIRST_HOTBAR_SLOT, bow.clone()),
        (PACK_SLOT, ItemStack::new(id("arrow"), 5)),
    ];
    alice.equip(&gear).await;
    let mut own = Vec::new();
    alice.raise(MAIN, SOUTH).await;
    alice.act(RELEASE).await;
    alice.watch(&mut own, |own| own.iter().any(&loose)).await;
    alice.linger(&mut own, SHORT).await;
    assert!(own.iter().any(&tense), "bras levé puis baissé");
    assert!(arrows_of(&own, archer, "arrow").is_empty() && !own.iter().any(&twang));
    assert!(!own.iter().any(|(id, _)| *id == CONTAINER_SET_SLOT));

    alice.equip(&gear[..1]).await;
    own.clear();
    alice.raise(MAIN, SOUTH).await;
    alice.linger(&mut own, FULL).await;
    alice.act(RELEASE).await;
    alice.linger(&mut own, SHORT).await;
    assert!(own.contains(&(BLOCK_CHANGED_ACK, vec![7])));
    assert!(!own.iter().any(&tense), "aucune munition, bras baissé");
    assert!(arrows_of(&own, archer, "arrow").is_empty() && !own.iter().any(&twang));

    alice.play_in("creative").await;
    own.clear();
    alice.raise(MAIN, SOUTH).await;
    alice.linger(&mut own, FULL).await;
    alice.act(RELEASE).await;
    let shot = |own: &[Packet]| own.iter().any(&twang) && own.iter().any(&loose);
    alice.watch(&mut own, shot).await;
    alice.linger(&mut own, SHORT).await;
    assert_eq!(arrows_of(&own, archer, "arrow").len(), 1);
    assert!(!own.iter().any(|(id, _)| *id == CONTAINER_SET_SLOT));
    world.close().await;
}

#[tokio::test]
async fn derniere_fleche_de_la_main_gauche_et_arc_casse() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let mut bob = Client::join(&world, "Bob").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    bob.stop_at(BESIDE).await;
    let glowing = ItemStack::new(id("spectral_arrow"), 1);
    let gear = [
        (FIRST_HOTBAR_SLOT, worn("bow", 383)),
        (OFFHAND_SLOT, glowing),
    ];
    alice.equip(&gear).await;
    let mut seen = Vec::new();
    bob.linger(&mut seen, SHORT).await;
    seen.clear();
    let mut own = Vec::new();
    alice.raise(MAIN, SOUTH).await;
    alice.linger(&mut own, FULL).await;
    alice.act(RELEASE).await;
    let bared = |packet: &Packet| {
        let worn = about(SET_EQUIPMENT, archer)(packet);
        worn.is_some_and(|worn| worn == [0x80, 0, 1, 0])
    };
    bob.watch(&mut seen, |seen| seen.iter().any(bared)).await;
    let arrows = arrows_of(&seen, archer, "spectral_arrow");
    assert_eq!(arrows.len(), 1);
    let mut broken = archer.to_be_bytes().to_vec();
    broken.push(MAIN_HAND_BROKEN);
    let ranks = [
        rank(&seen, about_any(arrows[0])),
        rank(&seen, |packet| *packet == (ENTITY_EVENT, broken.clone())),
        rank(&seen, plays(SOUND, TWANG)),
        rank(&seen, poses(archer, LOWERED)),
        rank(&seen, bared),
    ];
    assert!(ranks.is_sorted(), "{ranks:?}");
    let empty = |slot| slot_shows(slot, ItemStack::Empty);
    let last = empty(OFFHAND_SLOT);
    alice.watch(&mut own, |own| own.iter().any(&last)).await;
    let first = rank(&own, empty(FIRST_HOTBAR_SLOT));
    assert!(first < rank(&own, last), "cases dans l'ordre du menu");
    world.close().await;
}

#[tokio::test]
async fn le_mouvement_du_tireur_s_ajoute_a_la_fleche() {
    const STEP: f64 = 0.9;
    const WEST: [f32; 2] = [90.0, 0.0];
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    let bow = ItemStack::new(id("bow"), 1);
    alice.equip(&[(FIRST_HOTBAR_SLOT, bow)]).await;
    alice.play_in("creative").await;
    let mut own = Vec::new();
    let [x, y, z] = STAND;
    for (step, aim, wanted) in [(STEP, SOUTH, STEP), (0.0, SOUTH, 0.0), (0.0, WEST, -3.0)] {
        own.clear();
        alice.stop_at(STAND).await;
        alice.raise(MAIN, aim).await;
        alice.linger(&mut own, FULL).await;
        alice.walk_to([x + step, y, z]).await;
        alice.act(RELEASE).await;
        let heard = |own: &[Packet]| own.iter().any(plays(SOUND, TWANG));
        alice.watch(&mut own, heard).await;
        let [arrow] = arrows_of(&own, archer, "arrow")[..] else {
            panic!("une seule flèche attendue");
        };
        let ([start, _, _], [speed, _, _]) = departure(&own, arrow);
        assert_eq!(start, x + step);
        assert!((speed - wanted).abs() < 0.25, "{speed} au lieu de {wanted}");
    }
    world.close().await;
}

#[tokio::test]
async fn changer_d_emplacement_echanger_jeter_ou_mourir_annule_le_tir() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    let bow = ItemStack::new(id("bow"), 1);
    let quiver = ItemStack::new(id("arrow"), 5);
    let gear = [
        (FIRST_HOTBAR_SLOT, bow.clone()),
        (PACK_SLOT, quiver),
        (OFFHAND_SLOT, worn("bow", 9)),
    ];
    let tense = poses(archer, RAISED);
    let loose = poses(archer, LOWERED);
    let mut own = Vec::new();
    for action in [None, Some(SWAP), Some(DROP)] {
        alice.select(0).await;
        alice.equip(&gear).await;
        own.clear();
        alice.raise(MAIN, SOUTH).await;
        alice.linger(&mut own, FULL).await;
        assert!(own.iter().any(&tense) && !own.iter().any(&loose));
        match action {
            Some(action) => alice.act(action).await,
            None => alice.select(1).await,
        }
        alice.watch(&mut own, |own| own.iter().any(&loose)).await;
        alice.act(RELEASE).await;
        alice.linger(&mut own, SHORT).await;
        assert!(arrows_of(&own, archer, "arrow").is_empty(), "{action:?}");
        assert!(!own.iter().any(plays(SOUND, TWANG)), "{action:?}");
    }

    alice.equip(&gear).await;
    own.clear();
    alice.raise(MAIN, SOUTH).await;
    alice.linger(&mut own, FULL).await;
    let above = [STAND[0], -57.0, STAND[2]];
    let deadly = world
        .players
        .loose_arrow(None, above, [0.0, -1.0, 0.0], 20.0);
    assert!(deadly.is_some());
    let dead = |own: &[Packet]| own.iter().any(|(id, _)| *id == PLAYER_COMBAT_KILL);
    alice.watch(&mut own, dead).await;
    alice.act(RELEASE).await;
    alice.linger(&mut own, SHORT).await;
    assert!(arrows_of(&own, archer, "arrow").is_empty());
    assert!(!own.iter().any(plays(SOUND, TWANG)));
    world.close().await;
}

#[tokio::test]
async fn arc_en_main_gauche_a_tirs_multiples() {
    let world = TestWorld::flat().await;
    let mut alice = Client::join(&world, "Alice").await;
    let archer = alice.entity_id;
    alice.stop_at(STAND).await;
    let fan = enchanted(&[("multishot", 1)]);
    let bow = ItemStack::with_components(id("bow"), 1, fan.clone());
    let quiver = ItemStack::new(id("arrow"), 5);
    alice
        .equip(&[(OFFHAND_SLOT, bow), (PACK_SLOT, quiver)])
        .await;
    let mut own = Vec::new();
    alice.raise(OFF, SOUTH).await;
    let tense = poses(archer, [8, 0, 3]);
    alice.watch(&mut own, |own| own.iter().any(&tense)).await;
    alice.linger(&mut own, FULL).await;
    alice.act(RELEASE).await;
    let used = ItemStack::with_components(id("bow"), 1, fan.with_damage(3));
    let scratched = slot_shows(OFFHAND_SLOT, used);
    alice
        .watch(&mut own, |own| own.iter().any(&scratched))
        .await;
    let arrows = arrows_of(&own, archer, "arrow");
    assert_eq!(arrows.len(), 3);
    let yaws = arrows.iter().map(|arrow| {
        let (_, [x, _, z]) = departure(&own, *arrow);
        x.atan2(z).to_degrees()
    });
    for (yaw, wanted) in yaws.zip([0.0, 10.0, -10.0]) {
        assert!((yaw - wanted).abs() < 4.0, "{yaw} au lieu de {wanted}");
    }
    assert!(
        own.iter()
            .any(slot_shows(PACK_SLOT, ItemStack::new(id("arrow"), 4)))
    );
    assert!(own.iter().any(poses(archer, [8, 0, 2])));
    let sounds = own.iter().filter(|one| plays(SOUND, TWANG)(one));
    assert_eq!(sounds.count(), 1);
    world.close().await;
}
