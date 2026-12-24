use std::sync::LazyLock;

use verdigris_protocol::commands::{Tree, full_tree};

use super::call::{Call, Outcome};
use super::visit::Pending;
use super::{chat, gamerule, help, landing, players, sanctions, saving, teleport, time, world};

pub(crate) type Handler = for<'a> fn(&'a Call) -> Pending<'a, Outcome>;

const ALIASES: &[&str] = &["tell", "tp", "w", "xp"];

const TABLE: &[(&str, Handler)] = &[
    ("ban", |call| Box::pin(sanctions::ban(call))),
    ("ban-ip", |call| Box::pin(sanctions::ban_ip(call))),
    ("banlist", |call| Box::pin(sanctions::ban_list(call))),
    ("defaultgamemode", |call| {
        Box::pin(players::default_gamemode(call))
    }),
    ("deop", |call| Box::pin(sanctions::deop(call))),
    ("difficulty", |call| Box::pin(world::difficulty(call))),
    ("experience", |call| Box::pin(players::experience(call))),
    ("gamemode", |call| Box::pin(players::gamemode(call))),
    ("gamerule", |call| Box::pin(gamerule::gamerule(call))),
    ("give", |call| Box::pin(players::give(call))),
    ("help", |call| Box::pin(help::help(call))),
    ("kick", |call| Box::pin(sanctions::kick(call))),
    ("kill", |call| Box::pin(players::kill(call))),
    ("list", |call| Box::pin(help::list(call))),
    ("me", |call| Box::pin(chat::me(call))),
    ("msg", |call| Box::pin(chat::msg(call))),
    ("op", |call| Box::pin(sanctions::op(call))),
    ("pardon", |call| Box::pin(sanctions::pardon(call))),
    ("pardon-ip", |call| Box::pin(sanctions::pardon_ip(call))),
    ("save-all", |call| Box::pin(saving::save_all(call))),
    ("save-off", |call| Box::pin(saving::autosave(call, false))),
    ("save-on", |call| Box::pin(saving::autosave(call, true))),
    ("say", |call| Box::pin(chat::say(call))),
    ("seed", |call| Box::pin(world::seed(call))),
    ("setworldspawn", |call| {
        Box::pin(landing::set_world_spawn(call))
    }),
    ("spawnpoint", |call| Box::pin(landing::spawnpoint(call))),
    ("stop", |call| Box::pin(saving::stop(call))),
    ("teleport", |call| Box::pin(teleport::teleport(call))),
    ("time", |call| Box::pin(time::time(call))),
    ("weather", |call| Box::pin(world::weather(call))),
    ("whitelist", |call| Box::pin(sanctions::white_list(call))),
];

static TREE: LazyLock<Tree> = LazyLock::new(|| {
    let branches = TABLE.iter().map(|(branch, _)| *branch);
    let branches: Vec<&str> = branches.chain(ALIASES.iter().copied()).collect();
    full_tree().restricted(&branches)
});

pub(crate) fn tree() -> &'static Tree {
    &TREE
}

pub fn command_tree_payload(level: u8) -> Vec<u8> {
    TREE.payload(level)
}

fn is_under(route: &str, branch: &str) -> bool {
    let rest = route.strip_prefix(branch);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

pub(super) fn handler(route: &str) -> Option<Handler> {
    let fitting = TABLE.iter().filter(|(branch, _)| is_under(route, branch));
    fitting
        .max_by_key(|(branch, _)| branch.len())
        .map(|(_, handler)| *handler)
}
