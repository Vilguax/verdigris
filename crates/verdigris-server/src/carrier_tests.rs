use std::collections::{BTreeMap, BTreeSet};

use verdigris_protocol::carriers::state_from_item;
use verdigris_protocol::nbtfile::{Compound, Tag, decode_network_nbt};
use verdigris_protocol::{
    AIR_STATE, BLOCK_ENTITY_TYPE_REGISTRY, BlockPos, ItemComponents, ItemStack, World,
    block_entity_type, blocks_data, component_type_id, item_id_of_name, state_to_block,
    static_registry_name,
};
use verdigris_worldgen::xoroshiro::Xoroshiro;

use crate::enchants::tests::enchanted;
use crate::loot::{block_drops, block_loot};
use crate::mining::has_correct_tool;
use crate::mining_gear::Tool;

const ORACLE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests-data/oracle-porteurs/porteurs.tsv"
));
const POS: BlockPos = BlockPos { x: 3, y: 70, z: 9 };
const ALICE: i32 = 1;
const NO_PACKET: &str = "-";
const OTHER_KINDS: [&str; 2] = ["mob_spawner", "brushable_block"];

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn components(hex: &str) -> ItemComponents {
    let encoded = bytes(hex);
    let mut cursor = &encoded[..];
    let components = ItemComponents::read(&mut cursor).unwrap();
    assert!(cursor.is_empty());
    components
}

fn stacks(list: &str) -> Vec<ItemStack> {
    list.split(',')
        .filter(|stack| !stack.is_empty())
        .map(|stack| {
            let parts: Vec<&str> = stack.split(' ').collect();
            let [count, name, patch] = parts[..] else {
                panic!("pile illisible {stack}");
            };
            let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            ItemStack::with_components(item, count.parse().unwrap(), components(patch))
        })
        .collect()
}

fn totals(stacks: Vec<ItemStack>) -> BTreeMap<(i32, Vec<u8>), i32> {
    let mut totals = BTreeMap::new();
    for stack in stacks {
        let ItemStack::Item {
            item,
            count,
            components,
        } = stack
        else {
            panic!("pile vide repandue");
        };
        let mut patch = Vec::new();
        components.write(&mut patch);
        *totals.entry((item, patch)).or_default() += count;
    }
    totals
}

fn sorted(tag: &Tag) -> String {
    let fields = |compound: &Compound| {
        let fields = compound.iter();
        fields
            .map(|(name, tag)| (name.to_text().unwrap(), sorted(tag)))
            .collect::<BTreeMap<_, _>>()
    };
    match tag {
        Tag::Compound(compound) => format!("{:?}", fields(compound)),
        Tag::List(_) => {
            let items = tag.as_list().unwrap().iter();
            format!("{:?}", items.map(sorted).collect::<Vec<_>>())
        }
        other => format!("{other:?}"),
    }
}

fn readable(tag: &[u8]) -> String {
    sorted(&decode_network_nbt(&mut &tag[..]).unwrap())
}

fn kind_name(kind: i32) -> &'static str {
    static_registry_name(BLOCK_ENTITY_TYPE_REGISTRY, kind)
        .unwrap()
        .trim_start_matches("minecraft:")
}

#[test]
fn every_carrier_matches_the_vanilla_oracle() {
    let world = World::flat().unwrap();
    let loot = block_loot().unwrap();
    let silk = [("silk_touch", 1)];
    let pickaxe = item_id_of_name("minecraft:diamond_pickaxe").unwrap();
    let tools = [Tool::default(), Tool::of(Some(&enchanted(pickaxe, &silk)))];
    let mut seen = BTreeMap::new();
    for line in ORACLE.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [
            block,
            kind,
            case,
            clicked,
            item,
            placed,
            by_hand,
            by_silk,
            whole,
            spilled,
            tag,
        ] = fields[..]
        else {
            panic!("ligne illisible {line}");
        };
        let context = format!("{block}, {case}");
        let item = components(item);
        let state = state_from_item(clicked.parse().unwrap(), &item);
        assert_eq!(state, placed.parse::<i32>().unwrap(), "{context}");
        world.place_dressed(POS, state as u16, ALICE, &item);
        let entity = world.block_entity(POS).unwrap();
        assert_eq!(kind_name(entity.kind()), kind, "{context}");
        seen.insert(block, kind);

        let shown = entity.network_tag().map(|tag| readable(&tag));
        let expected = (tag != NO_PACKET).then(|| readable(&bytes(tag)));
        assert_eq!(shown, expected, "{context}");

        let entity = world.pack(POS).unwrap();
        let carried = entity.components();
        for (tool, expected) in tools.iter().zip([by_hand, by_silk]) {
            let mut rng = Xoroshiro::from_seed(1);
            let alone = |_| i32::from(AIR_STATE);
            let drops = block_drops(loot, state, tool, &alone, Some(&carried), &mut rng);
            let expected = if has_correct_tool(state, tool.item) {
                stacks(expected)
            } else {
                Vec::new()
            };
            assert_eq!(drops, expected, "{context}, {tool:?}");
        }
        let kept = entity.creative_item(state);
        assert_eq!(Vec::from_iter(kept), stacks(whole), "{context}");
        let contents = world.place_state(POS, AIR_STATE, ALICE).contents;
        assert_eq!(totals(contents), totals(stacks(spilled)), "{context}");
    }
    let known = blocks_data().blocks.iter().filter_map(|block| {
        let kind = kind_name(block_entity_type(block.first_state)?);
        let name = state_to_block(block.first_state).name.as_str();
        Some((name.trim_start_matches("minecraft:"), kind))
    });
    let known: BTreeMap<&str, &str> = known
        .filter(|(_, kind)| !OTHER_KINDS.contains(kind))
        .collect();
    assert_eq!(seen, known);
    assert_eq!(seen.values().collect::<BTreeSet<_>>().len(), 19);
}

#[test]
fn a_promised_loot_waits_in_the_containers_that_draw_it() {
    let promise = {
        let mut fields = Compound::new();
        fields.set("loot_table", Tag::text("minecraft:chests/simple_dungeon"));
        fields.set("seed", Tag::Long(5));
        let ty = component_type_id("minecraft:container_loot").unwrap();
        let value =
            verdigris_protocol::component_nbt::component_from_nbt(ty, &Tag::Compound(fields));
        ItemComponents::EMPTY.with(ty, value.unwrap()).unwrap()
    };
    let world = World::flat()
        .unwrap()
        .with_loot(crate::chest_loot().unwrap());
    let place = |block: &str| {
        let block = blocks_data()
            .blocks
            .iter()
            .find(|known| known.name == format!("minecraft:{block}"))
            .unwrap();
        world.place_dressed(POS, block.first_state as u16, ALICE, &promise);
        world.block_entity(POS).unwrap()
    };
    for block in [
        "barrel",
        "chest",
        "crafter",
        "dispenser",
        "dropper",
        "hopper",
        "shulker_box",
        "trapped_chest",
    ] {
        let entity = place(block);
        let loot = entity.loot().unwrap();
        assert_eq!(
            (loot.table.as_str(), loot.seed),
            ("minecraft:chests/simple_dungeon", 5),
            "{block}"
        );
        assert!(entity.carried().is_empty(), "{block}");
        let opened = world.open_container(POS).unwrap();
        assert!(opened.loot().is_none(), "{block}");
        assert!(opened.non_empty_slots().count() > 0, "{block}");
        assert!(
            opened
                .non_empty_slots()
                .all(|(slot, _)| slot < opened.slot_count()),
            "{block}"
        );
        world.place_state(POS, AIR_STATE, ALICE);
    }
    for block in ["furnace", "decorated_pot", "white_banner"] {
        let entity = place(block);
        assert_eq!(entity.loot(), None, "{block}");
        assert_eq!(entity.carried(), &promise, "{block}");
        world.place_state(POS, AIR_STATE, ALICE);
    }
}
