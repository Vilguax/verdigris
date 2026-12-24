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

fn holds(payload: &[u8], node: &[u8]) -> bool {
    payload.windows(node.len()).any(|bytes| bytes == node)
}

#[test]
fn well_known_nodes_keep_their_bytes() {
    let payload = full_tree().payload(4);
    let nodes: [&[u8]; 9] = [
        b"\x06\0\x05count\x03\x01\0\0\0\x01",
        b"\x06\0\x07message\x14",
        b"\x06\0\x04time\x2b\0\0\0\0",
        b"\x06\0\x04time\x2b\x80\0\0\0",
        b"\x16\0\x0atimemarker\x24\x14minecraft:ask_server",
        b"\x06\0\x06target\x06\x02",
        b"\x08gamemode\x2a",
        b"\x07targets\x06\x02",
        b"\x0bdestination\x06\x01",
    ];
    for node in nodes {
        assert!(holds(&payload, node), "{}", node.escape_ascii());
    }
    let greedy = b"\x07message\x05\x02";
    assert!(!holds(&payload, greedy), "message n'est pas un texte libre");
}

#[test]
fn redirections_and_levels_follow_the_tree() {
    let nodes = decode(&full_tree().payload(4));
    let named = |name: &str| {
        let mut roots = nodes[0].children.iter().copied();
        roots.find(|&root| nodes[root].name == name)
    };
    for (alias, target) in [("tp", "teleport"), ("xp", "experience"), ("w", "msg")] {
        assert_eq!(nodes[named(alias).unwrap()].redirect, named(target));
    }
    let known = ["msg", "give", "kick", "time", "gamemode", "teleport"];
    let nodes = decode(&full_tree().restricted(&known).payload(4));
    for node in nodes.iter().filter(|node| node.flags & KIND == 2) {
        assert_eq!(node.flags & 0x20, 0, "argument restreint : {}", node.name);
    }
    for (name, level) in [("me", 0), ("xp", 2), ("op", 3), ("stop", 4)] {
        let seen = |level: u8| full_tree().roots(level).contains(&name);
        assert!(seen(level) && (level == 0 || !seen(level - 1)), "{name}");
    }
}

#[test]
fn usages_read_like_the_help_page() {
    let tree = full_tree();
    let usages = tree.usages(ROOT, 4);
    for expected in [
        "gamemode <gamemode> [<target>]",
        "experience (add|set|query)",
        "save-all [flush]",
        "ban <targets> [<reason>]",
        "banlist [ips|players]",
        "tp -> teleport",
    ] {
        assert!(usages.iter().any(|usage| usage == expected), "{expected}");
    }
}

#[test]
fn an_error_shows_the_ten_characters_before_it() {
    let fault = Fault::new("command.unknown.argument").at(16);
    let lines = fault.lines("abcdefghijklmnop");
    let shown: Vec<_> = lines[1].extra.iter().map(|part| &part.content).collect();
    let text = |text: &str| crate::Content::Text(text.to_owned());
    assert_eq!(shown[..2], [&text("..."), &text("ghijklmnop")]);
    assert_eq!(lines[1].style.color.as_deref(), Some("gray"));
    let wrapped = failure_line(lines[0].clone());
    assert_eq!(wrapped.style.color.as_deref(), Some("red"));
}
