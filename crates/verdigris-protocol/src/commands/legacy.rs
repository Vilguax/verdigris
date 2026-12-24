use crate::error::ProtocolError;
use crate::play::decode_bounded_string;
use crate::primitives::{write_i32, write_string};
use crate::text::{ClickEvent, Component, Content, Style};
use crate::varint::{read_var_int, write_var_int};

pub const PARSER_BOOL: i32 = 0;
pub const PARSER_FLOAT: i32 = 1;
pub const PARSER_DOUBLE: i32 = 2;
pub const PARSER_INTEGER: i32 = 3;
pub const PARSER_LONG: i32 = 4;
pub const PARSER_STRING: i32 = 5;
pub const PARSER_ENTITY: i32 = 6;
pub const PARSER_GAME_PROFILE: i32 = 7;
pub const PARSER_VEC3: i32 = 10;
pub const PARSER_ITEM_STACK: i32 = 14;
pub const PARSER_MESSAGE: i32 = 20;
pub const PARSER_RESOURCE_LOCATION: i32 = 36;
pub const PARSER_GAMEMODE: i32 = 0x2a;
pub const PARSER_TIME: i32 = 0x2b;

pub const STRING_SINGLE_WORD: i32 = 0;
pub const STRING_QUOTABLE: i32 = 1;
pub const STRING_GREEDY: i32 = 2;

pub const ENTITY_SINGLE: u8 = 0x01;
pub const ENTITY_PLAYERS_ONLY: u8 = 0x02;

pub const FLAG_TYPE_MASK: u8 = 0x03;
pub const FLAG_ROOT: u8 = 0x00;
pub const FLAG_LITERAL: u8 = 0x01;
pub const FLAG_ARGUMENT: u8 = 0x02;
pub const FLAG_EXECUTABLE: u8 = 0x04;
pub const FLAG_REDIRECT: u8 = 0x08;
pub const FLAG_SUGGESTIONS: u8 = 0x10;
pub const FLAG_RESTRICTED: u8 = 0x20;

pub const ASK_SERVER: &str = "minecraft:ask_server";

pub const ENTITY_EVENT_PERMISSION_BASE: u8 = 24;
pub const MAX_PERMISSION_LEVEL: u8 = 4;
pub const RESTRICTED_LEVEL: u8 = 2;
const ADMIN_LEVEL: u8 = 3;
const OWNER_LEVEL: u8 = 4;

pub const CHAT_TYPE_CHAT_HOLDER: i32 = 1;
pub const CHAT_TYPE_MSG_INCOMING_HOLDER: i32 = 3;
pub const CHAT_TYPE_MSG_OUTGOING_HOLDER: i32 = 4;
pub const CHAT_TYPE_SAY_HOLDER: i32 = 5;

pub const MAX_SUGGESTION_LEN_DEFAULT: usize = 256;
pub const MAX_SUGGESTION_LEN_OP: usize = 32500;
pub const MAX_SUGGESTIONS: usize = 1000;

pub const GAMEMODES: [&str; 4] = ["adventure", "creative", "spectator", "survival"];
pub const TIME_MARKERS: [&str; 4] = [
    "minecraft:day",
    "minecraft:midnight",
    "minecraft:night",
    "minecraft:noon",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parser {
    Integer,
    IntegerMin(i32),
    StringGreedy,
    StringWord,
    Message,
    Entity { flags: u8 },
    GameProfile,
    GameMode,
    Vec3,
    ItemStack,
    TimeMin(i32),
    ResourceLocation,
}

impl Parser {
    fn id(self) -> i32 {
        match self {
            Parser::Integer | Parser::IntegerMin(_) => PARSER_INTEGER,
            Parser::StringGreedy | Parser::StringWord => PARSER_STRING,
            Parser::Message => PARSER_MESSAGE,
            Parser::Entity { .. } => PARSER_ENTITY,
            Parser::GameProfile => PARSER_GAME_PROFILE,
            Parser::GameMode => PARSER_GAMEMODE,
            Parser::Vec3 => PARSER_VEC3,
            Parser::ItemStack => PARSER_ITEM_STACK,
            Parser::TimeMin(_) => PARSER_TIME,
            Parser::ResourceLocation => PARSER_RESOURCE_LOCATION,
        }
    }

    fn write_properties(self, out: &mut Vec<u8>) {
        match self {
            Parser::Integer => out.push(0x00),
            Parser::IntegerMin(min) => {
                out.push(0x01);
                write_i32(min, out);
            }
            Parser::StringGreedy => write_var_int(STRING_GREEDY, out),
            Parser::StringWord => write_var_int(STRING_SINGLE_WORD, out),
            Parser::Entity { flags } => out.push(flags),
            Parser::Message => {}
            Parser::GameProfile => {}
            Parser::GameMode => {}
            Parser::Vec3 => {}
            Parser::ItemStack => {}
            Parser::TimeMin(min) => write_i32(min, out),
            Parser::ResourceLocation => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    Root,
    Literal,
    Argument,
}

#[derive(Debug, Clone)]
struct Node {
    kind: NodeKind,
    name: &'static str,
    parser: Option<Parser>,
    executable: bool,
    redirect: Option<usize>,
    suggestions: bool,
    level: u8,
    top: bool,
    children: Vec<usize>,
}

struct Builder {
    nodes: Vec<Node>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            nodes: vec![Node {
                kind: NodeKind::Root,
                name: "",
                parser: None,
                executable: false,
                redirect: None,
                suggestions: false,
                level: 0,
                top: false,
                children: Vec::new(),
            }],
        }
    }

    fn literal(&mut self, parent: usize, name: &'static str, level: u8, executable: bool) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            kind: NodeKind::Literal,
            name,
            parser: None,
            executable,
            redirect: None,
            suggestions: false,
            level,
            top: parent == 0,
            children: Vec::new(),
        });
        self.nodes[parent].children.push(index);
        index
    }

    #[allow(clippy::too_many_arguments)]
    fn argument(
        &mut self,
        parent: usize,
        name: &'static str,
        parser: Parser,
        level: u8,
        executable: bool,
        suggestions: bool,
    ) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            kind: NodeKind::Argument,
            name,
            parser: Some(parser),
            executable,
            redirect: None,
            suggestions,
            level,
            top: false,
            children: Vec::new(),
        });
        self.nodes[parent].children.push(index);
        index
    }

    fn redirect_literal(
        &mut self,
        parent: usize,
        name: &'static str,
        level: u8,
        target: usize,
    ) -> usize {
        let index = self.literal(parent, name, level, false);
        self.nodes[index].redirect = Some(target);
        index
    }
}

fn full_tree() -> Vec<Node> {
    let mut b = Builder::new();
    let root = 0;

    let help = b.literal(root, "help", 0, true);
    b.argument(help, "command", Parser::StringGreedy, 0, true, false);

    let list = b.literal(root, "list", 0, true);
    b.literal(list, "uuids", 0, true);

    let msg = b.literal(root, "msg", 0, false);
    let msg_targets = b.argument(
        msg,
        "targets",
        Parser::Entity {
            flags: ENTITY_PLAYERS_ONLY,
        },
        0,
        false,
        false,
    );
    b.argument(msg_targets, "message", Parser::Message, 0, true, false);
    b.redirect_literal(root, "tell", 0, msg);
    b.redirect_literal(root, "w", 0, msg);

    let say = b.literal(root, "say", 2, false);
    b.argument(say, "message", Parser::Message, 2, true, false);

    let gamemode = b.literal(root, "gamemode", 2, false);
    let gamemode_mode = b.argument(gamemode, "gamemode", Parser::GameMode, 2, true, false);
    b.argument(
        gamemode_mode,
        "target",
        Parser::Entity {
            flags: ENTITY_PLAYERS_ONLY,
        },
        2,
        true,
        false,
    );

    let give = b.literal(root, "give", 2, false);
    let give_target = b.argument(
        give,
        "targets",
        Parser::Entity {
            flags: ENTITY_PLAYERS_ONLY,
        },
        2,
        false,
        false,
    );
    let give_item = b.argument(give_target, "item", Parser::ItemStack, 2, true, false);
    b.argument(give_item, "count", Parser::IntegerMin(1), 2, true, false);

    let teleport = b.literal(root, "teleport", 2, false);
    b.argument(teleport, "location", Parser::Vec3, 2, true, false);
    b.argument(
        teleport,
        "destination",
        Parser::Entity {
            flags: ENTITY_SINGLE,
        },
        2,
        true,
        false,
    );
    let tp_targets = b.argument(
        teleport,
        "targets",
        Parser::Entity { flags: 0 },
        2,
        false,
        false,
    );
    b.argument(tp_targets, "location", Parser::Vec3, 2, true, false);
    b.argument(
        tp_targets,
        "destination",
        Parser::Entity {
            flags: ENTITY_SINGLE,
        },
        2,
        true,
        false,
    );
    b.redirect_literal(root, "tp", 2, teleport);

    let time = b.literal(root, "time", 2, false);
    let time_set = b.literal(time, "set", 2, false);
    b.argument(time_set, "time", Parser::TimeMin(0), 2, true, false);
    b.argument(
        time_set,
        "timemarker",
        Parser::ResourceLocation,
        2,
        true,
        true,
    );
    let time_add = b.literal(time, "add", 2, false);
    b.argument(time_add, "time", Parser::TimeMin(i32::MIN), 2, true, false);
    let time_query = b.literal(time, "query", 2, false);
    b.literal(time_query, "daytime", 2, true);

    let weather = b.literal(root, "weather", 2, false);
    b.literal(weather, "clear", 2, true);
    b.literal(weather, "rain", 2, true);
    b.literal(weather, "thunder", 2, true);

    let kill = b.literal(root, "kill", 2, true);
    b.argument(kill, "targets", Parser::Entity { flags: 0 }, 2, true, false);

    let difficulty = b.literal(root, "difficulty", 2, true);
    for name in ["peaceful", "easy", "normal", "hard"] {
        b.literal(difficulty, name, 2, true);
    }
    add_experience_commands(&mut b);
    add_list_commands(&mut b);
    add_session_commands(&mut b);

    b.nodes
}

fn add_experience_commands(b: &mut Builder) {
    let experience = b.literal(0, "experience", 2, false);
    let players = Parser::Entity {
        flags: ENTITY_PLAYERS_ONLY,
    };
    for (action, amount) in [("add", Parser::Integer), ("set", Parser::IntegerMin(0))] {
        let action = b.literal(experience, action, 2, false);
        let target = b.argument(action, "target", players, 2, false, false);
        let amount = b.argument(target, "amount", amount, 2, true, false);
        b.literal(amount, "points", 2, true);
        b.literal(amount, "levels", 2, true);
    }
    let query = b.literal(experience, "query", 2, false);
    let player = Parser::Entity {
        flags: ENTITY_PLAYERS_ONLY | ENTITY_SINGLE,
    };
    let target = b.argument(query, "target", player, 2, false, false);
    b.literal(target, "points", 2, true);
    b.literal(target, "levels", 2, true);
    b.redirect_literal(0, "xp", 2, experience);
}

fn add_list_commands(b: &mut Builder) {
    let level = ADMIN_LEVEL;
    let (word, message) = (Parser::StringWord, Parser::Message);
    for (name, target, parser, reason) in [
        ("op", "targets", Parser::GameProfile, false),
        ("deop", "targets", Parser::GameProfile, false),
        ("ban", "targets", Parser::GameProfile, true),
        ("ban-ip", "target", word, true),
        ("pardon", "targets", Parser::GameProfile, false),
        ("pardon-ip", "target", word, false),
    ] {
        let command = b.literal(0, name, level, false);
        let target = b.argument(command, target, parser, level, true, false);
        if reason {
            b.argument(target, "reason", message, level, true, false);
        }
    }

    let banlist = b.literal(0, "banlist", level, true);
    b.literal(banlist, "ips", level, true);
    b.literal(banlist, "players", level, true);

    let whitelist = b.literal(0, "whitelist", level, false);
    for name in ["on", "off", "list", "reload"] {
        b.literal(whitelist, name, level, true);
    }
    for name in ["add", "remove"] {
        let change = b.literal(whitelist, name, level, false);
        b.argument(change, "targets", Parser::GameProfile, level, true, false);
    }
}

fn add_session_commands(b: &mut Builder) {
    let kick = b.literal(0, "kick", ADMIN_LEVEL, false);
    let players = Parser::Entity {
        flags: ENTITY_PLAYERS_ONLY,
    };
    let targets = b.argument(kick, "targets", players, ADMIN_LEVEL, true, false);
    b.argument(targets, "reason", Parser::Message, ADMIN_LEVEL, true, false);

    b.literal(0, "stop", OWNER_LEVEL, true);
    let save_all = b.literal(0, "save-all", OWNER_LEVEL, true);
    b.literal(save_all, "flush", OWNER_LEVEL, true);
    b.literal(0, "save-on", OWNER_LEVEL, true);
    b.literal(0, "save-off", OWNER_LEVEL, true);
}

fn flags_for(node: &Node) -> u8 {
    let mut flags = match node.kind {
        NodeKind::Root => FLAG_ROOT,
        NodeKind::Literal => FLAG_LITERAL,
        NodeKind::Argument => FLAG_ARGUMENT,
    };
    if node.executable {
        flags |= FLAG_EXECUTABLE;
    }
    if node.redirect.is_some() {
        flags |= FLAG_REDIRECT;
    }
    if node.suggestions {
        flags |= FLAG_SUGGESTIONS;
    }
    if node.top && node.level >= RESTRICTED_LEVEL {
        flags |= FLAG_RESTRICTED;
    }
    flags
}

fn visible(nodes: &[Node], index: usize, level: u8) -> bool {
    nodes[index].level <= level
}

fn bfs(nodes: &[Node], level: u8) -> (Vec<Option<usize>>, Vec<usize>) {
    let mut remap = vec![None; nodes.len()];
    let mut order = Vec::new();
    remap[0] = Some(0);
    order.push(0);
    let mut head = 0;
    while head < order.len() {
        let current = order[head];
        head += 1;
        for &child in &nodes[current].children {
            if visible(nodes, child, level) && remap[child].is_none() {
                remap[child] = Some(order.len());
                order.push(child);
            }
        }
        if let Some(target) = nodes[current].redirect
            && visible(nodes, target, level)
            && remap[target].is_none()
        {
            remap[target] = Some(order.len());
            order.push(target);
        }
    }
    (remap, order)
}

fn encode_node(node: &Node, remap: &[Option<usize>], out: &mut Vec<u8>) {
    out.push(flags_for(node));
    let children: Vec<usize> = node
        .children
        .iter()
        .filter(|&&child| visible_remapped(remap, child))
        .map(|&child| remap[child].unwrap())
        .collect();
    write_var_int(children.len() as i32, out);
    for child in children {
        write_var_int(child as i32, out);
    }
    if let Some(target) = node.redirect
        && let Some(mapped) = remap[target]
    {
        write_var_int(mapped as i32, out);
    }
    if node.kind != NodeKind::Root {
        write_string(node.name, out);
    }
    if node.kind == NodeKind::Argument
        && let Some(parser) = node.parser
    {
        write_var_int(parser.id(), out);
        parser.write_properties(out);
    }
    if node.suggestions {
        write_string(ASK_SERVER, out);
    }
}

fn visible_remapped(remap: &[Option<usize>], index: usize) -> bool {
    remap[index].is_some()
}

fn build_payload(level: u8) -> Vec<u8> {
    let nodes = full_tree();
    let (remap, order) = bfs(&nodes, level);
    let mut out = Vec::new();
    write_var_int(order.len() as i32, &mut out);
    for &index in &order {
        encode_node(&nodes[index], &remap, &mut out);
    }
    write_var_int(0, &mut out);
    out
}

fn cached_payloads() -> &'static [Vec<u8>; (MAX_PERMISSION_LEVEL as usize) + 1] {
    static PAYLOADS: std::sync::OnceLock<[Vec<u8>; (MAX_PERMISSION_LEVEL as usize) + 1]> =
        std::sync::OnceLock::new();
    PAYLOADS.get_or_init(|| std::array::from_fn(|level| build_payload(level as u8)))
}

pub fn commands_payload(level: u8) -> Vec<u8> {
    cached_payloads()[level.min(MAX_PERMISSION_LEVEL) as usize].clone()
}

pub fn root_command_names(level: u8) -> Vec<&'static str> {
    let nodes = full_tree();
    nodes[0]
        .children
        .iter()
        .filter(|&&child| visible(&nodes, child, level))
        .map(|&child| nodes[child].name)
        .collect()
}

pub fn command_visible(level: u8, name: &str) -> bool {
    let nodes = full_tree();
    nodes[0]
        .children
        .iter()
        .any(|&child| nodes[child].name == name && visible(&nodes, child, level))
}

fn node_usage(nodes: &[Node], index: usize, level: u8) -> String {
    let node = &nodes[index];
    let repr = match node.kind {
        NodeKind::Root => String::new(),
        NodeKind::Literal => node.name.to_owned(),
        NodeKind::Argument => format!("<{}>", node.name),
    };
    if let Some(target) = node.redirect
        && visible(nodes, target, level)
    {
        return format!("{repr} -> {}", nodes[target].name);
    }
    let children: Vec<usize> = node
        .children
        .iter()
        .copied()
        .filter(|&child| visible(nodes, child, level))
        .collect();
    if children.is_empty() {
        return repr;
    }
    let child_part = if children.len() == 1 {
        node_usage(nodes, children[0], level)
    } else {
        let parts: Vec<String> = children
            .iter()
            .map(|&child| match nodes[child].kind {
                NodeKind::Argument => node_usage(nodes, child, level),
                _ => nodes[child].name.to_owned(),
            })
            .collect();
        format!("({})", parts.join("|"))
    };
    if node.executable {
        format!("{repr} [{child_part}]")
    } else if repr.is_empty() {
        child_part
    } else {
        format!("{repr} {child_part}")
    }
}

pub fn command_usage(level: u8, name: &str) -> Option<String> {
    let nodes = full_tree();
    let index = nodes[0]
        .children
        .iter()
        .copied()
        .find(|&child| nodes[child].name == name && visible(&nodes, child, level))?;
    Some(format!("/{}", node_usage(&nodes, index, level)))
}

pub fn command_usages(level: u8) -> Vec<String> {
    let nodes = full_tree();
    nodes[0]
        .children
        .iter()
        .copied()
        .filter(|&child| visible(&nodes, child, level) && nodes[child].redirect.is_none())
        .map(|child| format!("/{}", node_usage(&nodes, child, level)))
        .collect()
}

pub fn entity_event_permission_payload(entity_id: i32, level: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.extend_from_slice(&entity_id.to_be_bytes());
    out.push(ENTITY_EVENT_PERMISSION_BASE + level.min(MAX_PERMISSION_LEVEL));
    out
}

pub fn command_suggestions_empty_payload(id: i32) -> Vec<u8> {
    let mut out = Vec::new();
    write_var_int(id, &mut out);
    write_var_int(0, &mut out);
    write_var_int(0, &mut out);
    write_var_int(0, &mut out);
    out
}

pub fn decode_command_suggestion(body: &[u8]) -> Result<(i32, String), ProtocolError> {
    let mut cursor = body;
    let id = match read_var_int(cursor)? {
        Some((value, consumed)) => {
            cursor = &cursor[consumed..];
            value
        }
        None => return Err(ProtocolError::UnexpectedEof),
    };
    let (text, consumed) = decode_bounded_string(cursor, crate::MAX_STRING_LEN)?;
    cursor = &cursor[consumed..];
    if !cursor.is_empty() {
        return Err(ProtocolError::TrailingBytes);
    }
    Ok((id, text))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    pub start: u32,
    pub length: u32,
}

fn completion_tree() -> &'static [Node] {
    static TREE: std::sync::OnceLock<Vec<Node>> = std::sync::OnceLock::new();
    TREE.get_or_init(full_tree)
}

fn utf16_len(text: &str) -> u32 {
    text.chars().map(|ch| ch.len_utf16() as u32).sum()
}

fn navigate(nodes: &[Node], current: usize, token: &str) -> Option<usize> {
    let mut literal = None;
    let mut argument = None;
    for &child in &nodes[current].children {
        match nodes[child].kind {
            NodeKind::Literal if nodes[child].name == token => literal = Some(child),
            NodeKind::Argument if argument.is_none() => argument = Some(child),
            _ => {}
        }
    }
    let chosen = literal.or(argument)?;
    Some(match nodes[chosen].redirect {
        Some(target) => target,
        None => chosen,
    })
}

fn push_prefixed<'a>(pool: &[&'a str], word: &str, out: &mut Vec<&'a str>) {
    for &candidate in pool {
        if candidate.starts_with(word) {
            out.push(candidate);
        }
    }
}

fn push_resources(pool: &[&'static str], word: &str, out: &mut Vec<&str>) {
    for &candidate in pool {
        let path_match = candidate
            .split_once(':')
            .is_some_and(|(_, path)| path.starts_with(word));
        if candidate.starts_with(word) || path_match {
            out.push(candidate);
        }
    }
}

fn collect_candidates<'a>(
    nodes: &[Node],
    current: usize,
    word: &str,
    players: &[&'a str],
    out: &mut Vec<&'a str>,
) {
    for &child in &nodes[current].children {
        match nodes[child].kind {
            NodeKind::Literal => {
                if nodes[child].name.starts_with(word) {
                    out.push(nodes[child].name);
                }
            }
            NodeKind::Argument => match nodes[child].parser {
                Some(Parser::GameMode) => push_prefixed(&GAMEMODES, word, out),
                Some(Parser::ResourceLocation) => push_resources(&TIME_MARKERS, word, out),
                Some(Parser::Entity { .. } | Parser::GameProfile) => {
                    push_prefixed(players, word, out)
                }
                _ => {}
            },
            NodeKind::Root => {}
        }
    }
}

pub fn suggest_completions<'a>(
    command_with_slash: &str,
    players: &[&'a str],
    out: &mut Vec<&'a str>,
) -> Option<Completion> {
    let has_slash = command_with_slash.starts_with('/');
    let rest = command_with_slash
        .strip_prefix('/')
        .unwrap_or(command_with_slash);

    let word_start = match rest.rfind(' ') {
        Some(idx) => idx + 1,
        None => 0,
    };
    let (prefix, word) = rest.split_at(word_start);
    let slash_units = u32::from(has_slash);
    let start = slash_units + utf16_len(prefix);
    let length = utf16_len(word);

    let nodes = completion_tree();
    let mut current = 0usize;
    let completed = prefix.trim_end_matches(' ');
    if !completed.is_empty() {
        for token in completed.split(' ') {
            current = navigate(nodes, current, token)?;
        }
    }

    collect_candidates(nodes, current, word, players, out);
    if out.is_empty() {
        None
    } else {
        Some(Completion { start, length })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgParseError {
    GameModeInvalid,
    IntegerInvalid,
    IntegerTooLow,
    EntityNotFoundPlayer,
    ItemIdInvalid,
    Vec3Invalid,
    TimeInvalid,
    Incomplete,
}

pub fn parse_gamemode(token: &str) -> Result<i32, ArgParseError> {
    match token {
        "survival" | "s" | "0" => Ok(0),
        "creative" | "c" | "1" => Ok(1),
        "adventure" | "a" | "2" => Ok(2),
        "spectator" | "sp" | "3" => Ok(3),
        _ => Err(ArgParseError::GameModeInvalid),
    }
}

pub fn parse_integer(token: &str, min: i32) -> Result<i32, ArgParseError> {
    let value: i32 = token.parse().map_err(|_| ArgParseError::IntegerInvalid)?;
    if value < min {
        return Err(ArgParseError::IntegerTooLow);
    }
    Ok(value)
}

pub fn parse_time(token: &str) -> Result<i32, ArgParseError> {
    if token.is_empty() {
        return Err(ArgParseError::TimeInvalid);
    }
    let (digits, scale) = match token.chars().last() {
        Some('d') => (&token[..token.len() - 1], 24000),
        Some('s') => (&token[..token.len() - 1], 20),
        Some('t') => (&token[..token.len() - 1], 1),
        _ => (token, 1),
    };
    let value: f32 = digits.parse().map_err(|_| ArgParseError::TimeInvalid)?;
    Ok((value * scale as f32).floor() as i32)
}

pub fn parse_resource_location(token: &str) -> Result<String, ArgParseError> {
    if token.is_empty() {
        return Err(ArgParseError::Incomplete);
    }
    let normalized = if token.contains(':') {
        token.to_owned()
    } else {
        format!("minecraft:{token}")
    };
    for ch in normalized.chars() {
        let ok = ch.is_ascii_lowercase()
            || ch.is_ascii_digit()
            || matches!(ch, '_' | '-' | '.' | '/' | ':');
        if !ok {
            return Err(ArgParseError::ItemIdInvalid);
        }
    }
    Ok(normalized)
}

pub fn parse_vec3(tokens: &[&str]) -> Result<[f64; 3], ArgParseError> {
    if tokens.len() != 3 {
        return Err(ArgParseError::Vec3Invalid);
    }
    let mut out = [0.0f64; 3];
    for (slot, token) in out.iter_mut().zip(tokens) {
        let digits = token.strip_prefix('~').unwrap_or(token);
        if digits.is_empty() {
            *slot = 0.0;
        } else {
            *slot = digits.parse().map_err(|_| ArgParseError::Vec3Invalid)?;
        }
    }
    Ok(out)
}

pub fn argument_error_component(key: &str, arg: &str) -> Component {
    failure(Component::translate(key).with(crate::text::Arg::Str(arg.to_owned())))
}

pub fn failure(inner: Component) -> Component {
    Component {
        content: Content::Text(String::new()),
        style: Style {
            color: Some("red".to_owned()),
            ..Style::default()
        },
        extra: vec![inner],
    }
}

pub fn unknown_command_components(input: &str, cursor: usize) -> Vec<Component> {
    syntax_error_components("command.unknown.command", input, cursor)
}

pub fn syntax_error_components(key: &str, input: &str, cursor: usize) -> Vec<Component> {
    let first = Component {
        content: Content::Text(String::new()),
        style: Style {
            color: Some("red".to_owned()),
            ..Style::default()
        },
        extra: vec![Component::translate(key)],
    };
    vec![first, context_component(input, cursor)]
}

pub fn context_component(input: &str, cursor: usize) -> Component {
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let (ellipsis, start) = if cursor > 10 {
        (true, cursor - 10)
    } else {
        (false, 0)
    };
    let before: String = chars[start..cursor].iter().collect();
    let after: String = chars[cursor..].iter().collect();

    let mut extra = Vec::new();
    if ellipsis {
        extra.push(Component::text("…"));
    }
    if !before.is_empty() {
        extra.push(Component::text(before));
    }
    if !after.is_empty() {
        extra.push(Component {
            content: Content::Text(after),
            style: Style {
                color: Some("red".to_owned()),
                underlined: Some(true),
                ..Style::default()
            },
            extra: Vec::new(),
        });
    }
    extra.push(Component {
        content: Content::Translatable {
            key: "command.context.here".to_owned(),
            args: Vec::new(),
        },
        style: Style {
            color: Some("red".to_owned()),
            italic: Some(true),
            ..Style::default()
        },
        extra: Vec::new(),
    });

    Component {
        content: Content::Text(String::new()),
        style: Style {
            color: Some("gray".to_owned()),
            click: Some(ClickEvent {
                action: "suggest_command".to_owned(),
                value: format!("/{input}"),
            }),
            ..Style::default()
        },
        extra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::write_nbt;

    type DecodedNode = (u8, Vec<usize>, Option<usize>, Option<String>);

    fn decode_tree(payload: &[u8]) -> (Vec<DecodedNode>, usize) {
        let mut cursor = payload;
        let (count, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        let mut nodes = Vec::new();
        for _ in 0..count {
            let flags = cursor[0];
            cursor = &cursor[1..];
            let (nchildren, c) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[c..];
            let mut children = Vec::new();
            for _ in 0..nchildren {
                let (child, c) = read_var_int(cursor).unwrap().unwrap();
                cursor = &cursor[c..];
                children.push(child as usize);
            }
            let redirect = if flags & FLAG_REDIRECT != 0 {
                let (target, c) = read_var_int(cursor).unwrap().unwrap();
                cursor = &cursor[c..];
                Some(target as usize)
            } else {
                None
            };
            let name = if flags & FLAG_TYPE_MASK != FLAG_ROOT {
                let (len, c) = read_var_int(cursor).unwrap().unwrap();
                cursor = &cursor[c..];
                let text = core::str::from_utf8(&cursor[..len as usize])
                    .unwrap()
                    .to_owned();
                cursor = &cursor[len as usize..];
                Some(text)
            } else {
                None
            };
            if flags & FLAG_TYPE_MASK == FLAG_ARGUMENT {
                let (parser, c) = read_var_int(cursor).unwrap().unwrap();
                cursor = &cursor[c..];
                match parser {
                    PARSER_INTEGER => {
                        let pflags = cursor[0];
                        cursor = &cursor[1..];
                        if pflags & 0x01 != 0 {
                            cursor = &cursor[4..];
                        }
                        if pflags & 0x02 != 0 {
                            cursor = &cursor[4..];
                        }
                    }
                    PARSER_STRING => {
                        let (_, c) = read_var_int(cursor).unwrap().unwrap();
                        cursor = &cursor[c..];
                    }
                    PARSER_ENTITY => cursor = &cursor[1..],
                    PARSER_TIME => cursor = &cursor[4..],
                    _ => {}
                }
            }
            if flags & FLAG_SUGGESTIONS != 0 {
                let (len, c) = read_var_int(cursor).unwrap().unwrap();
                cursor = &cursor[c..];
                cursor = &cursor[len as usize..];
            }
            nodes.push((flags, children, redirect, name));
        }
        let (root, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c..];
        assert!(cursor.is_empty());
        (nodes, root as usize)
    }

    #[test]
    fn full_tree_builds_without_panic() {
        let nodes = full_tree();
        assert!(nodes.len() > 10);
        for node in &nodes {
            for &child in &node.children {
                assert!(child < nodes.len());
            }
            if let Some(target) = node.redirect {
                assert!(target < nodes.len());
            }
        }
    }

    #[test]
    fn level_zero_root_children_are_exactly_social_commands() {
        assert_eq!(
            root_command_names(0),
            vec!["help", "list", "msg", "tell", "w"]
        );
    }

    #[test]
    fn level_four_root_children_include_operator_commands() {
        let names = root_command_names(4);
        for expected in [
            "help",
            "list",
            "msg",
            "tell",
            "w",
            "say",
            "gamemode",
            "give",
            "teleport",
            "tp",
            "time",
            "weather",
            "kill",
            "difficulty",
            "experience",
            "xp",
        ] {
            assert!(names.contains(&expected), "{expected} manquant");
        }
    }

    #[test]
    fn administration_starts_at_level_three() {
        let admin = &root_command_names(3)[16..];
        assert_eq!(
            admin,
            [
                "op",
                "deop",
                "ban",
                "ban-ip",
                "pardon",
                "pardon-ip",
                "banlist",
                "whitelist",
                "kick"
            ]
        );
        assert_eq!(
            &root_command_names(4)[25..],
            ["stop", "save-all", "save-on", "save-off"]
        );
        assert_eq!(command_usage(4, "save-all").unwrap(), "/save-all [flush]");
        assert_eq!(root_command_names(2).len(), 16);
        assert!(!command_visible(2, "op") && command_visible(3, "op"));
        assert_eq!(
            command_usage(3, "ban").unwrap(),
            "/ban <targets> [<reason>]"
        );
        assert_eq!(
            command_usage(3, "banlist").unwrap(),
            "/banlist [(ips|players)]"
        );
        let payload = commands_payload(3);
        let mut profile = vec![0x06, 0x00, 0x07];
        profile.extend_from_slice(b"targets");
        profile.push(0x07);
        assert_eq!(occurrences(&payload, &profile), 5, "sans propriété");
        let mut out = Vec::new();
        let found = suggest_completions("/whitelist add Te", &["Testeur"], &mut out);
        assert!(found.is_some());
        assert_eq!(out, ["Testeur"]);
    }

    #[test]
    fn payload_decodes_and_root_index_is_zero() {
        let payload = commands_payload(0);
        let (nodes, root) = decode_tree(&payload);
        assert_eq!(root, 0);
        assert_eq!(nodes[0].0 & FLAG_TYPE_MASK, FLAG_ROOT);
        let literal_names: Vec<String> = nodes[0]
            .1
            .iter()
            .map(|&i| nodes[i].3.clone().unwrap())
            .collect();
        assert_eq!(literal_names, vec!["help", "list", "msg", "tell", "w"]);
    }

    #[test]
    fn tp_redirects_to_teleport_index() {
        let payload = commands_payload(4);
        let (nodes, _) = decode_tree(&payload);
        let tp = nodes
            .iter()
            .position(|n| n.3.as_deref() == Some("tp"))
            .unwrap();
        let teleport = nodes
            .iter()
            .position(|n| n.3.as_deref() == Some("teleport"))
            .unwrap();
        assert_eq!(nodes[tp].2, Some(teleport));
    }

    #[test]
    fn give_count_node_exact_bytes() {
        let mut out = Vec::new();
        let node = Node {
            kind: NodeKind::Argument,
            name: "count",
            parser: Some(Parser::IntegerMin(1)),
            executable: true,
            redirect: None,
            suggestions: false,
            level: 2,
            top: false,
            children: Vec::new(),
        };
        let remap = vec![Some(0usize)];
        let node = Node { level: 0, ..node };
        encode_node(&node, &remap, &mut out);
        assert_eq!(
            out,
            vec![
                0x06, 0x00, 0x05, 0x63, 0x6f, 0x75, 0x6e, 0x74, 0x03, 0x01, 0x00, 0x00, 0x00, 0x01
            ]
        );
    }

    #[test]
    fn integer_properties_min_one() {
        let mut out = Vec::new();
        Parser::IntegerMin(1).write_properties(&mut out);
        assert_eq!(out, vec![0x01, 0x00, 0x00, 0x00, 0x01]);
    }

    #[test]
    fn unbounded_integer_carries_no_bound() {
        let mut out = Vec::new();
        write_var_int(Parser::Integer.id(), &mut out);
        Parser::Integer.write_properties(&mut out);
        assert_eq!(out, [0x03, 0x00]);
    }

    #[test]
    fn experience_and_xp_share_one_tree() {
        assert_eq!(
            command_usage(4, "experience").as_deref(),
            Some("/experience (add|set|query)")
        );
        let (nodes, _) = decode_tree(&commands_payload(4));
        let named = |name: &str| nodes.iter().position(|n| n.3.as_deref() == Some(name));
        assert_eq!(nodes[named("xp").unwrap()].2, named("experience"));
        assert!(!command_visible(1, "experience") && !command_visible(1, "xp"));

        let mut out = Vec::new();
        suggest_completions("/xp add Alice 5 ", &[], &mut out).unwrap();
        assert_eq!(out, ["points", "levels"]);
        out.clear();
        suggest_completions("/experience query ", &["Alice"], &mut out).unwrap();
        assert_eq!(out, ["Alice"]);
    }

    #[test]
    fn time_properties_min_zero_with_parser_id() {
        let mut out = Vec::new();
        write_var_int(Parser::TimeMin(0).id(), &mut out);
        Parser::TimeMin(0).write_properties(&mut out);
        assert_eq!(out, vec![0x2b, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn entity_properties_flags() {
        let mut out = Vec::new();
        Parser::Entity {
            flags: ENTITY_PLAYERS_ONLY,
        }
        .write_properties(&mut out);
        assert_eq!(out, vec![0x02]);
    }

    #[test]
    fn gamemode_node_carries_restricted_and_absent_for_level_zero() {
        let op = commands_payload(4);
        let (op_nodes, _) = decode_tree(&op);
        let gamemode = op_nodes
            .iter()
            .find(|n| n.3.as_deref() == Some("gamemode"))
            .unwrap();
        assert_ne!(gamemode.0 & FLAG_RESTRICTED, 0);

        let social = commands_payload(0);
        let (social_nodes, _) = decode_tree(&social);
        assert!(
            social_nodes
                .iter()
                .all(|n| n.3.as_deref() != Some("gamemode"))
        );
    }

    #[test]
    fn time_value_node_has_ask_server_suggestion() {
        let payload = commands_payload(4);
        let (nodes, _) = decode_tree(&payload);
        let suggesting = nodes
            .iter()
            .find(|n| n.0 & FLAG_SUGGESTIONS != 0)
            .expect("un noeud porte ask_server");
        assert_eq!(suggesting.3.as_deref(), Some("timemarker"));
    }

    fn contains(payload: &[u8], needle: &[u8]) -> bool {
        payload.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn message_nodes_use_message_parser() {
        let payload = commands_payload(4);
        let mut needle = vec![0x06, 0x00, 0x07];
        needle.extend_from_slice(b"message");
        needle.push(0x14);
        assert!(contains(&payload, &needle));
        let mut greedy = vec![0x06, 0x00, 0x07];
        greedy.extend_from_slice(b"message");
        greedy.extend_from_slice(&[0x05, 0x02]);
        assert!(!contains(&payload, &greedy));
    }

    #[test]
    fn time_set_nodes_match_capture() {
        let payload = commands_payload(4);
        let mut time = vec![0x06, 0x00, 0x04];
        time.extend_from_slice(b"time");
        time.extend_from_slice(&[0x2b, 0x00, 0x00, 0x00, 0x00]);
        assert!(contains(&payload, &time));
        let mut marker = vec![0x16, 0x00, 0x0a];
        marker.extend_from_slice(b"timemarker");
        marker.extend_from_slice(&[0x24, 0x14]);
        marker.extend_from_slice(b"minecraft:ask_server");
        assert!(contains(&payload, &marker));
        let mut add = vec![0x06, 0x00, 0x04];
        add.extend_from_slice(b"time");
        add.extend_from_slice(&[0x2b, 0x80, 0x00, 0x00, 0x00]);
        assert!(contains(&payload, &add));
    }

    #[test]
    fn only_top_literals_are_restricted() {
        let payload = commands_payload(4);
        let (nodes, _) = decode_tree(&payload);
        for node in &nodes {
            if node.0 & FLAG_TYPE_MASK == FLAG_ARGUMENT {
                assert_eq!(
                    node.0 & FLAG_RESTRICTED,
                    0,
                    "argument restreint: {:?}",
                    node.3
                );
            }
        }
        let mut target = vec![0x06, 0x00, 0x06];
        target.extend_from_slice(b"target");
        target.extend_from_slice(&[0x06, 0x02]);
        assert!(contains(&payload, &target));
        let mut targets = vec![0x07];
        targets.extend_from_slice(b"targets");
        targets.extend_from_slice(&[0x06, 0x02]);
        let occurrences = payload
            .windows(targets.len())
            .filter(|w| *w == targets.as_slice())
            .count();
        assert_eq!(occurrences, 3, "targets de msg, de give et de kick");
        let mut count = vec![0x06, 0x00, 0x05];
        count.extend_from_slice(b"count");
        count.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00, 0x01]);
        assert!(contains(&payload, &count));
    }

    fn reencode_with_offsets(level: u8) -> (Vec<u8>, Vec<usize>, Vec<Node>, Vec<Option<usize>>) {
        let nodes = full_tree();
        let (remap, order) = bfs(&nodes, level);
        let mut out = Vec::new();
        write_var_int(order.len() as i32, &mut out);
        let mut offsets = vec![0usize; nodes.len()];
        for &index in &order {
            offsets[index] = out.len();
            encode_node(&nodes[index], &remap, &mut out);
        }
        write_var_int(0, &mut out);
        (out, offsets, nodes, remap)
    }

    fn baked_node(nodes: &[Node], remap: &[Option<usize>], index: usize) -> Vec<u8> {
        let mut out = Vec::new();
        encode_node(&nodes[index], remap, &mut out);
        out
    }

    fn occurrences(payload: &[u8], needle: &[u8]) -> usize {
        payload
            .windows(needle.len())
            .filter(|w| *w == needle)
            .count()
    }

    #[test]
    fn gamemode_nodes_exact_bytes_at_bfs_offsets() {
        let (payload, offsets, nodes, remap) = reencode_with_offsets(4);
        assert_eq!(
            payload,
            commands_payload(4),
            "réencodage identique au payload"
        );
        assert_eq!(*payload.last().unwrap(), 0x00, "rootIndex = 0");
        let (count, _) = read_var_int(&payload).unwrap().unwrap();
        assert_eq!(count as usize, remap.iter().filter(|m| m.is_some()).count());

        let lit = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Literal && n.name == "gamemode")
            .unwrap();
        let arg = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Argument && n.name == "gamemode")
            .unwrap();
        let tgt = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Argument && n.name == "target")
            .unwrap();

        for &src in &[lit, arg, tgt] {
            let baked = baked_node(&nodes, &remap, src);
            let offset = offsets[src];
            assert_eq!(
                &payload[offset..offset + baked.len()],
                &baked[..],
                "octets du noeud à l'offset BFS attendu"
            );
            assert_eq!(
                occurrences(&payload, &baked),
                1,
                "noeud unique dans le payload"
            );
        }

        let lit_bytes = baked_node(&nodes, &remap, lit);
        assert_eq!(
            lit_bytes[0], 0x21,
            "littéral gamemode: littéral + restreint"
        );
        let arg_bytes = baked_node(&nodes, &remap, arg);
        assert_eq!(
            arg_bytes[0], 0x06,
            "argument gamemode: argument + exécutable"
        );
        assert_eq!(
            *arg_bytes.last().unwrap(),
            0x2a,
            "parser gamemode 0x2a sans propriété"
        );
        let tgt_bytes = baked_node(&nodes, &remap, tgt);
        assert_eq!(tgt_bytes[0], 0x06, "argument target: argument + exécutable");
        assert_eq!(
            &tgt_bytes[tgt_bytes.len() - 2..],
            &[0x06, 0x02],
            "parser entity 0x06 + propriété joueurs uniquement 0x02"
        );

        let root_children: Vec<usize> = nodes[0]
            .children
            .iter()
            .filter(|&&c| remap[c].is_some())
            .map(|&c| remap[c].unwrap())
            .collect();
        assert!(
            root_children.contains(&remap[lit].unwrap()),
            "le littéral gamemode figure dans les enfants de la racine"
        );
    }

    #[test]
    fn teleport_subtree_exact_bytes_at_bfs_offsets() {
        let (payload, offsets, nodes, remap) = reencode_with_offsets(4);
        assert_eq!(
            payload,
            commands_payload(4),
            "réencodage identique au payload"
        );
        let teleport = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Literal && n.name == "teleport")
            .unwrap();
        let children = nodes[teleport].children.clone();
        assert_eq!(children.len(), 3);
        let loc = children[0];
        let dest = children[1];
        let targets = children[2];
        assert_eq!(nodes[loc].name, "location");
        assert_eq!(nodes[dest].name, "destination");
        assert_eq!(nodes[targets].name, "targets");
        let tloc = nodes[targets].children[0];
        let tdest = nodes[targets].children[1];
        assert_eq!(nodes[tloc].name, "location");
        assert_eq!(nodes[tdest].name, "destination");

        for &src in &[teleport, loc, dest, targets, tloc, tdest] {
            let baked = baked_node(&nodes, &remap, src);
            let offset = offsets[src];
            assert_eq!(
                &payload[offset..offset + baked.len()],
                &baked[..],
                "octets du noeud à l'offset BFS attendu"
            );
        }
        assert_eq!(
            occurrences(&payload, &baked_node(&nodes, &remap, teleport)),
            1,
            "littéral teleport unique"
        );
        assert_eq!(
            occurrences(&payload, &baked_node(&nodes, &remap, targets)),
            1,
            "argument targets unique"
        );

        assert_eq!(
            baked_node(&nodes, &remap, teleport)[0],
            0x21,
            "teleport: littéral + restreint"
        );
        let loc_bytes = baked_node(&nodes, &remap, loc);
        assert_eq!(loc_bytes[0], 0x06, "location: argument + exécutable");
        assert_eq!(
            *loc_bytes.last().unwrap(),
            0x0a,
            "parser vec3 0x0a sans propriété"
        );
        let dest_bytes = baked_node(&nodes, &remap, dest);
        assert_eq!(dest_bytes[0], 0x06, "destination: argument + exécutable");
        assert_eq!(
            &dest_bytes[dest_bytes.len() - 2..],
            &[0x06, 0x01],
            "parser entity 0x06 + single 0x01"
        );
        let targets_bytes = baked_node(&nodes, &remap, targets);
        assert_eq!(targets_bytes[0], 0x02, "targets: argument non exécutable");
        assert_eq!(
            &targets_bytes[targets_bytes.len() - 2..],
            &[0x06, 0x00],
            "parser entity 0x06 + multiples 0x00"
        );
        let tloc_bytes = baked_node(&nodes, &remap, tloc);
        assert_eq!(tloc_bytes[0], 0x06);
        assert_eq!(*tloc_bytes.last().unwrap(), 0x0a);
        let tdest_bytes = baked_node(&nodes, &remap, tdest);
        assert_eq!(&tdest_bytes[tdest_bytes.len() - 2..], &[0x06, 0x01]);
    }

    #[test]
    fn give_nodes_exact_bytes_at_bfs_offsets() {
        let (payload, offsets, nodes, remap) = reencode_with_offsets(4);
        assert_eq!(
            payload,
            commands_payload(4),
            "réencodage identique au payload"
        );

        let give = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Literal && n.name == "give")
            .unwrap();
        let targets = nodes[give].children[0];
        assert_eq!(nodes[targets].name, "targets");
        assert_eq!(
            nodes[targets].parser,
            Some(Parser::Entity {
                flags: ENTITY_PLAYERS_ONLY
            })
        );
        let item = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Argument && n.name == "item")
            .unwrap();
        let count = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Argument && n.name == "count")
            .unwrap();

        for &src in &[give, targets, item, count] {
            let baked = baked_node(&nodes, &remap, src);
            let offset = offsets[src];
            assert_eq!(
                &payload[offset..offset + baked.len()],
                &baked[..],
                "octets du noeud à l'offset BFS attendu"
            );
        }

        let give_bytes = baked_node(&nodes, &remap, give);
        assert_eq!(give_bytes[0], 0x21, "give: littéral + restreint");
        assert_eq!(give_bytes[1], 0x01, "give: un seul enfant");
        assert_eq!(
            &give_bytes[give_bytes.len() - 5..],
            &[0x04, b'g', b'i', b'v', b'e'],
            "give: nom en fin de noeud"
        );

        let targets_bytes = baked_node(&nodes, &remap, targets);
        assert_eq!(targets_bytes[0], 0x02, "targets: argument non exécutable");
        assert_eq!(
            &targets_bytes[targets_bytes.len() - 2..],
            &[0x06, 0x02],
            "parser entity + joueurs uniquement"
        );

        let item_bytes = baked_node(&nodes, &remap, item);
        assert_eq!(item_bytes[0], 0x06, "item: argument + exécutable");
        assert_eq!(
            *item_bytes.last().unwrap(),
            0x0e,
            "parser item_stack 0x0e sans propriété"
        );

        let count_bytes = baked_node(&nodes, &remap, count);
        assert_eq!(
            count_bytes,
            vec![
                0x06, 0x00, 0x05, b'c', b'o', b'u', b'n', b't', 0x03, 0x01, 0x00, 0x00, 0x00, 0x01
            ],
            "count: argument exécutable sans enfant, integer min 1"
        );
    }

    #[test]
    fn give_arbre_connecte() {
        let payload = commands_payload(4);
        let (nodes, _) = decode_tree(&payload);
        let give = nodes
            .iter()
            .position(|n| n.3.as_deref() == Some("give"))
            .unwrap();
        assert_eq!(nodes[give].1.len(), 1, "give a exactement un enfant");
        let targets = nodes[give].1[0];
        assert_eq!(nodes[targets].3.as_deref(), Some("targets"));
        assert_ne!(
            nodes[targets].3.as_deref(),
            Some("item"),
            "l'enfant de give est targets, pas item"
        );
        assert_eq!(nodes[targets].1.len(), 1);
        let item = nodes[targets].1[0];
        assert_eq!(nodes[item].3.as_deref(), Some("item"));
        assert_eq!(nodes[item].1.len(), 1);
        let count = nodes[item].1[0];
        assert_eq!(nodes[count].3.as_deref(), Some("count"));

        assert_ne!(nodes[item].0 & FLAG_EXECUTABLE, 0, "item exécutable");
        assert_ne!(nodes[count].0 & FLAG_EXECUTABLE, 0, "count exécutable");
        assert!(nodes[count].1.is_empty(), "count n'a pas d'enfant");

        assert!(
            nodes[0].1.contains(&give),
            "la racine référence le littéral give"
        );
    }

    #[test]
    fn tp_literal_redirect_form_bytes() {
        let (_payload, _offsets, nodes, remap) = reencode_with_offsets(4);
        let teleport = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Literal && n.name == "teleport")
            .unwrap();
        let tp = nodes
            .iter()
            .position(|n| n.kind == NodeKind::Literal && n.name == "tp")
            .unwrap();
        let tp_bytes = baked_node(&nodes, &remap, tp);
        let mut expected = vec![0x29u8, 0x00];
        write_var_int(remap[teleport].unwrap() as i32, &mut expected);
        expected.extend_from_slice(&[0x02, 0x74, 0x70]);
        assert_eq!(tp_bytes, expected, "forme tp 29 00 <idx> 02 74 70");
    }

    #[test]
    fn root_children_order_is_preserved_at_level_four() {
        let payload = commands_payload(4);
        let (nodes, _) = decode_tree(&payload);
        let names: Vec<&str> = nodes[0]
            .1
            .iter()
            .map(|&i| nodes[i].3.as_deref().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "help",
                "list",
                "msg",
                "tell",
                "w",
                "say",
                "gamemode",
                "give",
                "teleport",
                "tp",
                "time",
                "weather",
                "kill",
                "difficulty",
                "experience",
                "xp",
                "op",
                "deop",
                "ban",
                "ban-ip",
                "pardon",
                "pardon-ip",
                "banlist",
                "whitelist",
                "kick",
                "stop",
                "save-all",
                "save-on",
                "save-off",
            ],
            "les littéraux racine gardent leur ordre, teleport/tp non déplacés"
        );
    }

    #[test]
    fn entity_event_permission_bytes() {
        assert_eq!(
            entity_event_permission_payload(7, 0),
            vec![0x00, 0x00, 0x00, 0x07, 24]
        );
        assert_eq!(
            entity_event_permission_payload(7, 4),
            vec![0x00, 0x00, 0x00, 0x07, 28]
        );
    }

    #[test]
    fn suggestions_empty_payload_varint_id() {
        assert_eq!(
            command_suggestions_empty_payload(1),
            vec![0x01, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            command_suggestions_empty_payload(300),
            vec![0xac, 0x02, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn decode_command_suggestion_reads_id_and_text() {
        let mut body = Vec::new();
        write_var_int(5, &mut body);
        write_string("gamemode ", &mut body);
        assert_eq!(
            decode_command_suggestion(&body).unwrap(),
            (5, "gamemode ".to_owned())
        );
    }

    #[test]
    fn suggest_gamemode_prefix_yields_creative() {
        let mut out = Vec::new();
        let completion = suggest_completions("/gamemode cr", &[], &mut out).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 10,
                length: 2
            }
        );
        assert_eq!(out, vec!["creative"]);
    }

    #[test]
    fn suggest_gamemode_empty_token_yields_sorted_modes() {
        let mut out = Vec::new();
        let completion = suggest_completions("/gamemode ", &[], &mut out).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 10,
                length: 0
            }
        );
        out.sort_unstable();
        assert_eq!(out, vec!["adventure", "creative", "spectator", "survival"]);
    }

    #[test]
    fn suggest_time_markers_empty_and_prefixed() {
        let mut all = Vec::new();
        let completion = suggest_completions("/time set ", &[], &mut all).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 10,
                length: 0
            }
        );
        all.sort_unstable();
        assert_eq!(
            all,
            vec![
                "minecraft:day",
                "minecraft:midnight",
                "minecraft:night",
                "minecraft:noon"
            ]
        );

        let mut day = Vec::new();
        let completion = suggest_completions("/time set d", &[], &mut day).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 10,
                length: 1
            }
        );
        assert_eq!(day, vec!["minecraft:day"]);
    }

    #[test]
    fn suggest_players_for_entity_argument() {
        let mut out = Vec::new();
        let players = ["Alice", "Bob"];
        let completion = suggest_completions("/msg ", &players, &mut out).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 5,
                length: 0
            }
        );
        out.sort_unstable();
        assert_eq!(out, vec!["Alice", "Bob"]);
    }

    #[test]
    fn suggest_unparseable_returns_none() {
        let mut out = Vec::new();
        assert_eq!(suggest_completions("/zzz", &[], &mut out), None);
        assert!(out.is_empty());
    }

    #[test]
    fn suggest_offset_uses_utf16_for_non_bmp() {
        let mut out = Vec::new();
        let players = ["Alice"];
        let completion = suggest_completions("/gamemode \u{10437} Al", &players, &mut out).unwrap();
        assert_eq!(
            completion,
            Completion {
                start: 13,
                length: 2
            }
        );
        assert_eq!(out, vec!["Alice"]);
    }

    #[test]
    fn parse_gamemode_rejects_unknown() {
        assert_eq!(parse_gamemode("creative"), Ok(1));
        assert_eq!(parse_gamemode("foo"), Err(ArgParseError::GameModeInvalid));
    }

    #[test]
    fn parse_time_suffixes() {
        assert_eq!(parse_time("1d"), Ok(24000));
        assert_eq!(parse_time("20s"), Ok(400));
        assert_eq!(parse_time("5t"), Ok(5));
        assert_eq!(parse_time("10"), Ok(10));
        assert_eq!(parse_time("x"), Err(ArgParseError::TimeInvalid));
    }

    #[test]
    fn smart_usage_gamemode() {
        assert_eq!(
            command_usage(4, "gamemode").as_deref(),
            Some("/gamemode <gamemode> [<target>]")
        );
    }

    #[test]
    fn argument_error_is_red_with_translate() {
        let component = argument_error_component("argument.gamemode.invalid", "foo");
        assert_eq!(component.style.color.as_deref(), Some("red"));
        let mut buf = Vec::new();
        write_nbt(&mut buf, &component);
        assert!(!buf.is_empty());
    }

    #[test]
    fn unknown_command_yields_two_components() {
        let components = unknown_command_components("frobnicate", 0);
        assert_eq!(components.len(), 2);
        assert_eq!(components[0].style.color.as_deref(), Some("red"));
        match &components[0].extra[0].content {
            Content::Translatable { key, .. } => assert_eq!(key, "command.unknown.command"),
            other => panic!("inattendu {other:?}"),
        }
        assert_eq!(components[1].style.color.as_deref(), Some("gray"));
    }

    #[test]
    fn context_shows_ellipsis_past_ten_chars() {
        let component = context_component("abcdefghijklmnop", 16);
        match &component.extra[0].content {
            Content::Text(text) => assert_eq!(text, "…"),
            other => panic!("inattendu {other:?}"),
        }
    }
}
