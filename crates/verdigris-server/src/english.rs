mod names;
mod reading;

use verdigris_protocol::commands::{double_text, float_text};
use verdigris_protocol::{Arg, Component, Content};

const TABLES: &[&[(&str, &str)]] = &[TEXTS, reading::TEXTS];

const TEXTS: &[(&str, &str)] = &[
    ("argument.entity.notfound.entity", "No entity was found"),
    ("argument.entity.notfound.player", "No player was found"),
    (
        "argument.entity.selector.unknown",
        "Unknown selector type '%s'",
    ),
    (
        "argument.entity.toomany",
        "Only one entity is allowed, but the provided selector allows more than one",
    ),
    ("argument.gamemode.invalid", "Unknown game mode: %s"),
    ("argument.id.invalid", "Invalid ID"),
    ("argument.item.id.invalid", "Unknown item '%s'"),
    (
        "argument.player.toomany",
        "Only one player is allowed, but the provided selector allows more than one",
    ),
    ("argument.player.unknown", "That player does not exist"),
    ("argument.pos.missing.double", "Expected a coordinate"),
    ("chat.square_brackets", "[%s]"),
    ("chat.type.admin", "[%s: %s]"),
    ("chat.type.announcement", "[%s] %s"),
    ("command.context.here", "<--[HERE]"),
    (
        "command.failed",
        "An unexpected error occurred while trying to execute that command",
    ),
    ("command.unknown.argument", "Incorrect argument for command"),
    (
        "command.unknown.command",
        "Unknown or incomplete command. See below for error",
    ),
    (
        "commands.ban.failed",
        "Nothing changed. The player is already banned",
    ),
    ("commands.ban.success", "Banned %s: %s"),
    (
        "commands.banip.failed",
        "Nothing changed. That IP is already banned",
    ),
    ("commands.banip.info", "This ban affects %s player(s): %s"),
    (
        "commands.banip.invalid",
        "Invalid IP address or unknown player",
    ),
    ("commands.banip.success", "Banned IP %s: %s"),
    ("commands.banlist.entry", "%s was banned by %s: %s"),
    ("commands.banlist.list", "There are %s ban(s):"),
    ("commands.banlist.none", "There are no bans"),
    (
        "commands.defaultgamemode.success",
        "The default game mode is now %s",
    ),
    (
        "commands.deop.failed",
        "Nothing changed. The player is not an operator",
    ),
    (
        "commands.deop.success",
        "Made %s no longer a server operator",
    ),
    (
        "commands.difficulty.failure",
        "The difficulty did not change; it is already set to %s",
    ),
    ("commands.difficulty.query", "The difficulty is %s"),
    (
        "commands.difficulty.success",
        "The difficulty has been set to %s",
    ),
    (
        "commands.experience.add.levels.success.multiple",
        "Gave %s experience levels to %s players",
    ),
    (
        "commands.experience.add.levels.success.single",
        "Gave %s experience levels to %s",
    ),
    (
        "commands.experience.add.points.success.multiple",
        "Gave %s experience points to %s players",
    ),
    (
        "commands.experience.add.points.success.single",
        "Gave %s experience points to %s",
    ),
    (
        "commands.experience.query.levels",
        "%s has %s experience levels",
    ),
    (
        "commands.experience.query.points",
        "%s has %s experience points",
    ),
    (
        "commands.experience.set.levels.success.multiple",
        "Set %s experience levels on %s players",
    ),
    (
        "commands.experience.set.levels.success.single",
        "Set %s experience levels on %s",
    ),
    (
        "commands.experience.set.points.invalid",
        "Cannot set experience points above the maximum points for the player's current level",
    ),
    (
        "commands.experience.set.points.success.multiple",
        "Set %s experience points on %s players",
    ),
    (
        "commands.experience.set.points.success.single",
        "Set %s experience points on %s",
    ),
    (
        "commands.gamemode.success.other",
        "Set %s's game mode to %s",
    ),
    ("commands.gamemode.success.self", "Set own game mode to %s"),
    (
        "commands.gamerule.not_set",
        "Game rule %s is already set to %s",
    ),
    (
        "commands.gamerule.query",
        "Game rule %s is currently set to %s",
    ),
    ("commands.gamerule.set", "Game rule %s is now set to %s"),
    (
        "commands.give.failed.toomanyitems",
        "Can't give more than %s of %s",
    ),
    ("commands.give.success.multiple", "Gave %s %s to %s players"),
    ("commands.give.success.single", "Gave %s %s to %s"),
    ("commands.kick.success", "Kicked %s: %s"),
    ("commands.kill.success.multiple", "Killed %s entities"),
    ("commands.kill.success.single", "Killed %s"),
    ("commands.list.nameAndId", "%s (%s)"),
    (
        "commands.list.players",
        "There are %s of a max of %s players online: %s",
    ),
    (
        "commands.message.display.incoming",
        "%s whispers to you: %s",
    ),
    ("commands.message.display.outgoing", "You whisper to %s: %s"),
    (
        "commands.op.failed",
        "Nothing changed. The player is already an operator",
    ),
    ("commands.op.success", "Made %s a server operator"),
    (
        "commands.pardon.failed",
        "Nothing changed. The player isn't banned",
    ),
    ("commands.pardon.success", "Unbanned %s"),
    (
        "commands.pardonip.failed",
        "Nothing changed. That IP isn't banned",
    ),
    ("commands.pardonip.invalid", "Invalid IP address"),
    ("commands.pardonip.success", "Unbanned IP %s"),
    ("commands.save.alreadyOff", "Saving is already turned off"),
    ("commands.save.alreadyOn", "Saving is already turned on"),
    ("commands.save.disabled", "Automatic saving is now disabled"),
    ("commands.save.enabled", "Automatic saving is now enabled"),
    (
        "commands.save.failed",
        "Unable to save the game (is there enough disk space?)",
    ),
    (
        "commands.save.saving",
        "Saving the game (this may take a moment!)",
    ),
    ("commands.save.success", "Saved the game"),
    ("commands.seed.success", "Seed: %s"),
    (
        "commands.setworldspawn.success",
        "Set the world spawn point to %s, %s, %s [%s, %s] in %s",
    ),
    (
        "commands.spawnpoint.success.multiple",
        "Set spawn point to %s, %s, %s [%s, %s] in %s for %s players",
    ),
    (
        "commands.spawnpoint.success.single",
        "Set spawn point to %s, %s, %s [%s, %s] in %s for %s",
    ),
    ("commands.stop.stopping", "Stopping the server"),
    (
        "commands.teleport.success.entity.multiple",
        "Teleported %s entities to %s",
    ),
    (
        "commands.teleport.success.entity.single",
        "Teleported %s to %s",
    ),
    (
        "commands.teleport.success.location.multiple",
        "Teleported %s entities to %s, %s, %s",
    ),
    (
        "commands.teleport.success.location.single",
        "Teleported %s to %s, %s, %s",
    ),
    ("commands.time.set.absolute", "Set %s to %s tick(s)"),
    (
        "commands.time.set.already_at_time_marker",
        "Clock %s is already at time marker %s",
    ),
    ("commands.time.set.time_marker", "Set %s to time marker %s"),
    ("commands.weather.set.clear", "Set the weather to clear"),
    ("commands.weather.set.rain", "Set the weather to rain"),
    (
        "commands.weather.set.thunder",
        "Set the weather to rain and thunder",
    ),
    (
        "commands.whitelist.add.failed",
        "Player is already whitelisted",
    ),
    (
        "commands.whitelist.add.success",
        "Added %s to the whitelist",
    ),
    (
        "commands.whitelist.alreadyOff",
        "Whitelist is already turned off",
    ),
    (
        "commands.whitelist.alreadyOn",
        "Whitelist is already turned on",
    ),
    ("commands.whitelist.disabled", "Whitelist is now turned off"),
    ("commands.whitelist.enabled", "Whitelist is now turned on"),
    (
        "commands.whitelist.list",
        "There are %s whitelisted player(s): %s",
    ),
    (
        "commands.whitelist.none",
        "There are no whitelisted players",
    ),
    ("commands.whitelist.reloaded", "Reloaded the whitelist"),
    (
        "commands.whitelist.remove.failed",
        "Player is not whitelisted",
    ),
    (
        "commands.whitelist.remove.success",
        "Removed %s from the whitelist",
    ),
    ("gameMode.adventure", "Adventure Mode"),
    ("gameMode.creative", "Creative Mode"),
    ("gameMode.spectator", "Spectator Mode"),
    ("gameMode.survival", "Survival Mode"),
    (
        "multiplayer.disconnect.banned.reason.default",
        "Banned by an operator.",
    ),
    ("multiplayer.disconnect.kicked", "Kicked by an operator"),
    ("options.difficulty.easy", "Easy"),
    ("options.difficulty.hard", "Hard"),
    ("options.difficulty.normal", "Normal"),
    ("options.difficulty.peaceful", "Peaceful"),
    (
        "permissions.requires.entity",
        "An entity is required to run this command here",
    ),
    (
        "permissions.requires.player",
        "A player is required to run this command here",
    ),
    (
        "commands.help.failed",
        "Unknown command or insufficient permissions",
    ),
    (
        "commands.teleport.invalidPosition",
        "Invalid position for teleport",
    ),
    (
        "commands.time.no_default_clock",
        "There is no default clock in dimension %s",
    ),
    (
        "commands.time.no_time_marker_found",
        "Time marker %s does not exist for clock %s",
    ),
    ("commands.time.pause", "Paused clock %s"),
    (
        "commands.time.pause.already_paused",
        "Clock %s is already paused",
    ),
    (
        "commands.time.pause.already_running",
        "Clock %s is already running",
    ),
    ("commands.time.query.absolute", "Clock %s is at %s tick(s)"),
    (
        "commands.time.query.gametime",
        "The game time is %s tick(s)",
    ),
    (
        "commands.time.query.timeline",
        "Timeline %s is at %s tick(s)",
    ),
    (
        "commands.time.query.timeline.repetitions",
        "Timeline %s has passed %s repetition(s)",
    ),
    (
        "commands.time.rate",
        "Clock %s will now advance at %sx normal rate",
    ),
    (
        "commands.time.rate.already_same",
        "Clock %s is already advancing at %sx normal rate",
    ),
    ("commands.time.resume", "Resumed clock %s"),
    (
        "commands.time.set.already_at_time",
        "Clock %s is already set to %s tick(s)",
    ),
    (
        "commands.time.wrong_timeline_for_clock",
        "Timeline %s is not valid for clock %s",
    ),
];

pub(crate) fn plain_text(component: &Component) -> String {
    let mut out = String::new();
    write_component(component, &mut out);
    out
}

fn write_component(component: &Component, out: &mut String) {
    match &component.content {
        Content::Text(value) => out.push_str(value),
        Content::Translatable { key, args } => write_translation(key, args, out),
    }
    for extra in &component.extra {
        write_component(extra, out);
    }
}

fn template(key: &str) -> Option<&'static str> {
    let mut entries = TABLES.iter().copied().flatten();
    entries
        .find(|(known, _)| *known == key)
        .map(|(_, template)| *template)
}

fn fill(template: &str, args: &[Arg], out: &mut String) {
    for (index, part) in template.split("%s").enumerate() {
        if let Some(arg) = index.checked_sub(1).and_then(|index| args.get(index)) {
            write_arg(arg, out);
        }
        out.push_str(part);
    }
}

fn write_translation(key: &str, args: &[Arg], out: &mut String) {
    if let Some(template) = template(key) {
        return fill(template, args, out);
    }
    if let Some(name) = names::name_of(key, args) {
        return out.push_str(&name);
    }
    out.push_str(key);
    if args.is_empty() {
        return;
    }
    out.push('[');
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        write_arg(arg, out);
    }
    out.push(']');
}

fn write_arg(arg: &Arg, out: &mut String) {
    match arg {
        Arg::Str(value) => out.push_str(value),
        Arg::Int(value) => out.push_str(&value.to_string()),
        Arg::Long(value) => out.push_str(&value.to_string()),
        Arg::Float(value) => out.push_str(&float_text(*value)),
        Arg::Double(value) => out.push_str(&double_text(*value)),
        Arg::Comp(component) => write_component(component, out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::commands::Fault;
    use verdigris_protocol::{ItemComponents, item_id_of_name, item_title};

    #[test]
    fn templates_take_their_arguments_in_order() {
        let ban = Component::translate("commands.banlist.entry")
            .with(Arg::Str("10.1.2.3".to_owned()))
            .with(Arg::Str("Rcon".to_owned()))
            .with(Arg::Comp(Box::new(Component::translate(
                "multiplayer.disconnect.banned.reason.default",
            ))));
        assert_eq!(
            plain_text(&ban),
            "10.1.2.3 was banned by Rcon: Banned by an operator."
        );
        let odd = Component::translate("commands.op.success").with(Arg::Str("%s".to_owned()));
        assert_eq!(plain_text(&odd), "Made %s a server operator");
        let short = Component::translate("commands.ban.success");
        assert_eq!(plain_text(&short), "Banned : ");
    }

    #[test]
    fn items_and_unknown_keys_stay_readable() {
        let sword = item_id_of_name("minecraft:diamond_sword").unwrap();
        assert_eq!(
            plain_text(&item_title(sword, &ItemComponents::EMPTY)),
            "[Diamond Sword]"
        );
        let unknown = Component::translate("cle.inconnue")
            .with(Arg::Int(3))
            .with(Arg::Str("x".to_owned()));
        assert_eq!(plain_text(&unknown), "cle.inconnue[3, x]");
        assert_eq!(plain_text(&Component::translate("cle")), "cle");
    }

    #[test]
    fn syntax_errors_read_like_the_reference_server() {
        let fault = Fault::new("command.unknown.command").at(0);
        let lines = fault.lines("stopp");
        let text: String = lines.iter().map(plain_text).collect();
        assert_eq!(
            text,
            "Unknown or incomplete command. See below for errorstopp<--[HERE]"
        );
    }

    #[test]
    fn every_key_appears_once() {
        let mut seen = std::collections::HashSet::new();
        for (key, _) in TABLES.iter().copied().flatten() {
            assert!(seen.insert(key), "{key}");
        }
    }
}
