use super::*;
use crate::play::{take_string, take_var_int};
use crate::varint::write_var_int;

const CAPTURES: [(u8, &[u8]); 4] = [
    (
        0,
        include_bytes!("../../../../tests-data/commands/tree-0.bin"),
    ),
    (
        2,
        include_bytes!("../../../../tests-data/commands/tree-2.bin"),
    ),
    (
        3,
        include_bytes!("../../../../tests-data/commands/tree-3.bin"),
    ),
    (
        4,
        include_bytes!("../../../../tests-data/commands/tree-4.bin"),
    ),
];
const KIND: u8 = 3;
const REDIRECT: u8 = 8;
const SUGGESTIONS: u8 = 16;

struct Sent {
    flags: u8,
    children: Vec<usize>,
    redirect: Option<usize>,
    name: String,
    tail: Vec<u8>,
}

fn index(cursor: &mut &[u8]) -> usize {
    usize::try_from(take_var_int(cursor).unwrap()).unwrap()
}

fn skip_properties(name: &str, cursor: &mut &[u8]) {
    let mut skip = |len: usize| *cursor = &cursor[len..];
    let widths = [("float", 4), ("double", 8), ("integer", 4), ("long", 8)];
    let number = widths
        .iter()
        .find(|(kind, _)| name == format!("brigadier:{kind}"));
    if let Some((_, width)) = number {
        let flags = cursor[0];
        *cursor = &cursor[1 + width * flags.count_ones() as usize..];
        return;
    }
    match name {
        "brigadier:string" | "minecraft:entity" | "minecraft:score_holder" => skip(1),
        "minecraft:time" => skip(4),
        name if name.starts_with("minecraft:resource") && name != "minecraft:resource_location" => {
            take_string(cursor, 256).unwrap();
        }
        _ => {}
    }
}

fn full_kinds() -> Vec<String> {
    let raw: serde_json::Value =
        serde_json::from_str(include_str!("../../data/26.3/commands.json")).unwrap();
    serde_json::from_value(raw["arguments"].clone()).unwrap()
}

fn decode(mut cursor: &[u8]) -> Vec<Sent> {
    let cursor = &mut cursor;
    let count = index(cursor);
    let kinds = full_kinds();
    let nodes = (0..count).map(|number| {
        let flags = cursor[0];
        *cursor = &cursor[1..];
        let children = (0..index(cursor)).map(|_| index(cursor)).collect();
        let redirect = (flags & REDIRECT != 0).then(|| index(cursor));
        let name = match number {
            0 => String::new(),
            _ => take_string(cursor, 256).unwrap(),
        };
        let start = *cursor;
        if flags & KIND == 2 {
            let kind = index(cursor);
            skip_properties(&kinds[kind], cursor);
            if flags & SUGGESTIONS != 0 {
                take_string(cursor, 256).unwrap();
            }
        }
        Sent {
            flags,
            children,
            redirect,
            name,
            tail: start[..start.len() - cursor.len()].to_vec(),
        }
    });
    let nodes = nodes.collect();
    assert_eq!(*cursor, [0]);
    nodes
}

fn without_other_roots(nodes: &[Sent], roots: &[&str]) -> Vec<u8> {
    let kept = |parent: usize| {
        let children = nodes[parent].children.iter().copied();
        let children = children
            .filter(move |&child| parent != 0 || roots.contains(&nodes[child].name.as_str()));
        children.collect::<Vec<usize>>()
    };
    let mut order = vec![0];
    let mut next = 0;
    while let Some(&node) = order.get(next) {
        next += 1;
        for reached in kept(node).into_iter().chain(nodes[node].redirect) {
            if !order.contains(&reached) {
                order.push(reached);
            }
        }
    }
    let number = |node: usize| order.iter().position(|&known| known == node).unwrap() as i32;
    let mut out = Vec::new();
    write_var_int(order.len() as i32, &mut out);
    for &node in &order {
        let sent = &nodes[node];
        out.push(sent.flags);
        let children = kept(node);
        write_var_int(children.len() as i32, &mut out);
        for child in children {
            write_var_int(number(child), &mut out);
        }
        if let Some(target) = sent.redirect {
            write_var_int(number(target), &mut out);
        }
        if node != 0 {
            crate::primitives::write_string(&sent.name, &mut out);
        }
        out.extend(&sent.tail);
    }
    write_var_int(0, &mut out);
    out
}

#[test]
fn the_whole_tree_is_sent_to_the_byte() {
    for (level, capture) in CAPTURES {
        assert!(full_tree().payload(level) == capture, "niveau {level}");
    }
    assert_eq!(full_tree().payload(1), full_tree().payload(0));
}

#[test]
fn a_part_of_the_tree_is_sent_to_the_byte() {
    let parts: [&[&str]; 3] = [
        &["list", "msg", "tell", "w", "teleport", "tp", "whitelist"],
        &["execute", "seed"],
        &["xp", "experience", "help", "me"],
    ];
    for roots in parts {
        let tree = full_tree().restricted(roots);
        for (level, capture) in CAPTURES {
            let expected = without_other_roots(&decode(capture), roots);
            assert!(tree.payload(level) == expected, "{roots:?} niveau {level}");
        }
    }
}
