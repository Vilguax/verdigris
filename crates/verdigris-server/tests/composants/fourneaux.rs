use verdigris_protocol::{block_update_payload, container_set_data_payload, open_screen_payload};

use super::*;

const PLACE: BlockPos = BlockPos {
    x: 2,
    y: -60,
    z: -3,
};
const COLD: i32 = 24122;
const LIT: i32 = 24121;

impl Client {
    async fn gather(&mut self, mut wanted: Vec<Frame>) {
        let search = async {
            while !wanted.is_empty() {
                let frame = self.next().await.expect("connexion fermée");
                wanted.retain(|expected| *expected != frame);
            }
        };
        if timeout(Duration::from_secs(60), search).await.is_err() {
            panic!("trames jamais reçues : {wanted:?}");
        }
    }
}

fn slot(window: i32, state: i32, slot: i16, name: &str, count: i32) -> Frame {
    let stack = if count == 0 {
        ItemStack::Empty
    } else {
        ItemStack::new(id(name), count)
    };
    let payload = container_set_slot_payload(window, state, slot, stack);
    (clientbound::CONTAINER_SET_SLOT, payload)
}

fn data(window: i32, id: i16, value: i16) -> Frame {
    let payload = container_set_data_payload(window, id, value);
    (clientbound::CONTAINER_SET_DATA, payload)
}

fn title(window: i32) -> Frame {
    let name = Component::translate("container.blast_furnace");
    let payload = open_screen_payload(window, 10, &name);
    (clientbound::OPEN_SCREEN, payload)
}

#[tokio::test]
async fn a_blast_furnace_cooks_for_everyone_and_survives_a_restart() {
    let server = Server::start("fourneau").await;
    let mut alice = Client::join(server.addr, "Alice").await;
    alice.look(180.0, 0.0).await;
    for (case, name, count) in [
        (36, "minecraft:blast_furnace", 1),
        (37, "minecraft:raw_iron", 3),
        (38, "minecraft:coal", 2),
    ] {
        alice
            .creative_slot(case, &ItemStack::new(id(name), count))
            .await;
    }
    alice.use_item_on(PLACE.offset(0, -1, 0)).await;
    alice
        .gather(vec![(
            clientbound::BLOCK_UPDATE,
            block_update_payload(PLACE, COLD),
        )])
        .await;

    let mut bob = Client::join(server.addr, "Bob").await;
    bob.use_item_on(PLACE).await;
    let opened = bob.settle().await;
    assert_eq!(opened[0], title(1));
    assert_eq!(opened[1].0, clientbound::CONTAINER_SET_CONTENT);
    assert_eq!(opened[2..], [0, 1, 2, 3].map(|field| data(1, field, 0)));

    alice.use_item_on(PLACE).await;
    alice.settle().await;
    alice.click(1, 1, 31, QUICK_MOVE).await;
    assert_eq!(
        alice.settle().await,
        [
            slot(1, 2, 0, "minecraft:raw_iron", 3),
            slot(1, 3, 31, "", 0),
            data(1, 3, 200),
        ]
    );
    bob.gather(vec![data(1, 3, 200)]).await;
    alice.click(1, 3, 32, QUICK_MOVE).await;
    let lit = (clientbound::BLOCK_UPDATE, block_update_payload(PLACE, LIT));
    for client in [&mut alice, &mut bob] {
        client
            .gather(vec![lit.clone(), data(1, 1, 800), data(1, 3, 100)])
            .await;
    }

    alice.command("give Alice minecraft:dirt 5").await;
    let mut given = alice.until(clientbound::CONTAINER_SET_SLOT).await;
    while given[..2] != [1, 7] {
        given = alice.until(clientbound::CONTAINER_SET_SLOT).await;
    }
    assert_eq!(given, slot(1, 7, 31, "minecraft:dirt", 5).1);

    let mut shown = bob.until(clientbound::CONTAINER_SET_SLOT).await;
    while shown[3] != 2 {
        shown = bob.until(clientbound::CONTAINER_SET_SLOT).await;
    }
    assert_eq!(shown[4..], [1, 0xFA, 0x07, 0, 0]);
    bob.click(1, 0, 2, PICKUP).await;
    let taken = [1, 0xFA, 0x07, 0, 0];
    let content = bob.until(clientbound::CONTAINER_SET_CONTENT).await;
    assert!(content.ends_with(&taken));
    bob.close_window(1).await;
    alice.close_window(1).await;

    let (_, dir) = server.close().await;
    let server = Server::open(dir).await;
    let mut carol = Client::join(server.addr, "Carol").await;
    carol.use_item_on(PLACE).await;
    let resumed = carol.settle().await;
    assert_eq!(resumed[0], title(1));
    let mut start = vec![1, 1, 39];
    write_item_stack(&ItemStack::new(id("minecraft:raw_iron"), 2), &mut start);
    write_item_stack(&ItemStack::new(id("minecraft:coal"), 1), &mut start);
    start.push(0);
    assert_eq!(resumed[1].1[..start.len()], start);
    let left = i16::from_be_bytes([resumed[2].1[3], resumed[2].1[4]]);
    assert!((1..=701).contains(&left), "combustion restante {left}");
    assert_eq!(resumed[3], data(1, 1, 800));
    assert_eq!(resumed[5], data(1, 3, 100));
    server.discard().await;
}
