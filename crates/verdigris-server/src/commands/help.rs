use verdigris_protocol::commands::{Fault, ROOT};
use verdigris_protocol::{Arg, Component};

use super::call::{Call, Outcome};
use super::table::tree;
use super::text::{boxed, joined, text};
use crate::playerdata::dashed_uuid;

pub(super) async fn help(call: &Call) -> Outcome {
    let level = call.source.level;
    let typed: Option<&str> = call.given("command");
    let (start, node) = match typed {
        None => ("/".to_owned(), ROOT),
        Some(typed) => {
            let walk = tree().walk(typed, 0, level);
            let first = walk.stages.first();
            let reached = first.and_then(|stage| stage.nodes.last());
            let (node, _) = reached.ok_or_else(|| Fault::new("commands.help.failed"))?;
            (format!("/{typed} "), *node)
        }
    };
    let usages = tree().usages(node, level);
    for usage in &usages {
        call.tell(&Component::text(format!("{start}{usage}")));
    }
    Ok(usages.len() as i32)
}

pub(super) async fn list(call: &Call) -> Outcome {
    let registry = &call.realm.registry;
    let players = registry.sheets();
    let with_ids = call.route() == "list uuids";
    let names = players.iter().map(|sheet| {
        if with_ids {
            return Component::translate("commands.list.nameAndId")
                .with(text(sheet.name.as_str()))
                .with(text(dashed_uuid(sheet.uuid)));
        }
        verdigris_protocol::player_display_name(&sheet.name, sheet.uuid)
    });
    let count = players.len() as i32;
    let line = Component::translate("commands.list.players")
        .with(Arg::Int(count))
        .with(Arg::Int(registry.max_players()))
        .with(boxed(joined(names.collect())));
    call.tell(&line);
    Ok(count)
}
