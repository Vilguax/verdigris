use std::sync::Arc;

use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::change_difficulty_payload;
use verdigris_protocol::survival::packet_ids::clientbound::CHANGE_DIFFICULTY;
use verdigris_protocol::{
    Arg, Component, Content, MAX_PERMISSION_LEVEL, Style, argument_error_component, command_usage,
    command_usages, command_visible, game_event_payload, max_stack_size, parse_gamemode,
    parse_time, set_time_overworld_only, time_already_at_marker_message, time_set_absolute_message,
    time_set_marker_message, unknown_command_components, weather_set_message,
};

use crate::admin::{self, COMMAND_FAILED, Line, NO_PLAYER_FOUND, Outcome, Source, failure};
use crate::english::plain_text;
use crate::experience::parse_order;
use crate::registry::{ControlMsg, Outbound, PlayerHandle, PlayerRegistry};
use crate::weather::{Weather, weather_transition};
use crate::{
    broadcast_to_all, death, difficulty, gamemode_changed_for, give, mode_component, remainder,
    select_players, selector_error, switch_gamemode, system_chat_frame, teleport, time,
};

const NEEDS_PLAYER: &str = "permissions.requires.player";
const NEEDS_ENTITY: &str = "permissions.requires.entity";
const ORIGIN: (f64, f64, f64) = (0.0, 0.0, 0.0);
const NOBODY: u128 = 0;

pub(crate) type Lines = Result<Vec<Component>, Vec<Component>>;

pub(crate) struct Gift {
    pub(crate) selector: String,
    pub(crate) item: give::ParsedItem,
    pub(crate) count: i32,
    pub(crate) max_stack: u8,
}

pub(crate) async fn execute(
    registry: &Arc<PlayerRegistry>,
    source: &Source,
    input: &str,
) -> String {
    let input = input.strip_prefix('/').unwrap_or(input);
    let name = input.split(char::is_whitespace).next().unwrap_or("");
    let mut answer = String::new();
    let reply = |line: Component| answer.push_str(&plain_text(&line));
    if name.is_empty() || !command_visible(MAX_PERMISSION_LEVEL, name) {
        let errors = unknown_command_components(input, 0);
        errors.into_iter().for_each(reply);
    } else if admin::handles(name) {
        admin::execute(registry, source, input, reply).await;
    } else {
        admin::report(registry, source, run(registry, source, name, input), reply);
    }
    answer
}

fn run(registry: &Arc<PlayerRegistry>, source: &Source, name: &str, input: &str) -> Outcome {
    let args = remainder(input, name);
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match name {
        "help" => private(help(MAX_PERMISSION_LEVEL, tokens.first().copied())?),
        "list" => private(vec![list(registry, tokens.first() == Some(&"uuids"))]),
        "say" if !args.is_empty() => {
            let line = Component::translate("chat.type.announcement")
                .with(text(&source.name))
                .with(text(args));
            tell(&registry.players(), &line);
            Ok(Vec::new())
        }
        "msg" | "tell" | "w" if tokens.len() > 1 => whisper(registry, source, args),
        "gamemode" => gamemode(registry, &tokens),
        "give" => give_to(registry, args),
        "teleport" | "tp" => teleport_to(registry, &tokens),
        "time" if tokens.first() == Some(&"set") => announced(set_time(registry, args)?),
        "weather" => announced(set_weather(registry, args)?),
        "experience" | "xp" => experience(registry, input),
        "kill" => kill(registry, &tokens),
        "difficulty" => change_difficulty(registry, args),
        "time" => Err(failure(COMMAND_FAILED)),
        _ => Err(incomplete(input)),
    }
}

fn text(value: &str) -> Arg {
    Arg::Str(value.to_owned())
}

fn private(lines: Vec<Component>) -> Outcome {
    Ok(lines.into_iter().map(Line::Private).collect())
}

fn announced(lines: Vec<Component>) -> Outcome {
    Ok(lines.into_iter().map(Line::Announced).collect())
}

fn incomplete(input: &str) -> Vec<Component> {
    unknown_command_components(input, input.chars().count())
}

fn tell(targets: &[PlayerHandle], line: &Component) {
    if let Some(frame) = system_chat_frame(line) {
        for target in targets {
            let _ = target.sender.send(Outbound::Frame(Arc::clone(&frame)));
        }
    }
}

fn targets(registry: &PlayerRegistry, selector: &str) -> Result<Vec<PlayerHandle>, Vec<Component>> {
    let found = select_players(registry.players(), NOBODY, ORIGIN, selector);
    if found.is_empty() {
        return Err(failure(NO_PLAYER_FOUND));
    }
    Ok(found)
}

pub(crate) fn help(level: u8, argument: Option<&str>) -> Lines {
    let usages = match argument {
        Some(name) => {
            vec![command_usage(level, name).ok_or_else(|| unknown_command_components(name, 0))?]
        }
        None => command_usages(level),
    };
    Ok(usages.into_iter().map(Component::text).collect())
}

pub(crate) fn list(registry: &PlayerRegistry, with_ids: bool) -> Component {
    let mut players = registry.players();
    players.sort_by(|a, b| a.name.cmp(&b.name));
    let mut list = Component {
        content: Content::Text(String::new()),
        style: Style::default(),
        extra: Vec::new(),
    };
    for (index, handle) in players.iter().enumerate() {
        if index > 0 {
            list.extra.push(Component::text(", ").color("gray"));
        }
        if with_ids {
            list.extra.push(
                Component::translate("commands.list.nameAndId")
                    .with(Arg::Str(handle.name.clone()))
                    .with(Arg::Str(format!("{:032x}", handle.uuid))),
            );
        } else {
            list.extra.push(Component::text(handle.name.clone()));
        }
    }
    Component::translate("commands.list.players")
        .with(Arg::Int(players.len() as i32))
        .with(Arg::Int(registry.max_players()))
        .with(Arg::Comp(Box::new(list)))
}

pub(crate) fn set_time(registry: &PlayerRegistry, args: &str) -> Lines {
    let mut parts = args.split_whitespace();
    if parts.next() != Some("set") {
        return Ok(Vec::new());
    }
    let value = parts
        .next()
        .ok_or_else(|| unknown_command_components(&format!("time {args}"), 0))?;
    if let Ok(absolute) = parse_time(value) {
        let game_time = registry.set_overworld_time(absolute as i64);
        broadcast_to_all(
            registry,
            play_cb::SET_TIME,
            &set_time_overworld_only(game_time, absolute as i64),
        );
        return Ok(vec![time_set_absolute_message(absolute)]);
    }
    let marker = time::parse_marker(value)
        .ok_or_else(|| vec![argument_error_component("argument.id.invalid", value)])?;
    let canonical = time::canonical_marker(value).unwrap_or(value);
    let Some((game_time, target)) = registry.advance_overworld_to_marker(marker) else {
        return Err(vec![time_already_at_marker_message(canonical)]);
    };
    broadcast_to_all(
        registry,
        play_cb::SET_TIME,
        &set_time_overworld_only(game_time, target),
    );
    Ok(vec![time_set_marker_message(canonical)])
}

pub(crate) fn set_weather(registry: &PlayerRegistry, args: &str) -> Lines {
    let kind = args.split_whitespace().next().unwrap_or("");
    let to = match kind {
        "clear" => Weather::Clear,
        "rain" => Weather::Rain,
        "thunder" => Weather::Thunder,
        _ => return Err(unknown_command_components(&format!("weather {args}"), 0)),
    };
    let previous = registry.swap_weather(to);
    for (event, param) in weather_transition(previous, to) {
        broadcast_to_all(
            registry,
            play_cb::GAME_EVENT,
            &game_event_payload(event, param),
        );
    }
    Ok(vec![weather_set_message(kind)])
}

pub(crate) fn parse_gift(args: &str) -> Result<Gift, Vec<Component>> {
    let malformed = || unknown_command_components(&format!("give {args}"), 0);
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let [selector, item, ..] = tokens[..] else {
        return Err(malformed());
    };
    let item = give::parse_item_token(item).map_err(|err| match err {
        give::ItemError::Unknown(id) => {
            vec![argument_error_component("argument.item.id.invalid", &id)]
        }
        give::ItemError::Syntax => malformed(),
    })?;
    let count = give::parse_count(tokens.get(2).copied()).map_err(|_| malformed())?;
    let max_stack = max_stack_size(item.id);
    let cap = i32::from(max_stack) * 100;
    if count > cap {
        return Err(vec![give::too_many_items_component(cap, &item.name)]);
    }
    Ok(Gift {
        selector: selector.to_owned(),
        item,
        count,
        max_stack,
    })
}

pub(crate) fn gift_feedback(gift: &Gift, targets: &[PlayerHandle]) -> Component {
    match targets {
        [target] => give::success_single(gift.count, &gift.item.name, &target.name, target.uuid),
        _ => give::success_multiple(gift.count, &gift.item.name, targets.len() as i32),
    }
}

fn whisper(registry: &PlayerRegistry, source: &Source, args: &str) -> Outcome {
    let (selector, message) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let message = message.trim_start();
    let mut lines = Vec::new();
    for target in targets(registry, selector)? {
        let mut incoming = Component::translate("commands.message.display.incoming")
            .with(text(&source.name))
            .with(text(message))
            .color("gray");
        incoming.style.italic = Some(true);
        tell(std::slice::from_ref(&target), &incoming);
        lines.push(
            Component::translate("commands.message.display.outgoing")
                .with(text(&target.name))
                .with(text(message)),
        );
    }
    private(lines)
}

fn gamemode(registry: &PlayerRegistry, tokens: &[&str]) -> Outcome {
    let token = tokens.first().copied().unwrap_or("");
    let mode = parse_gamemode(token)
        .map_err(|_| vec![argument_error_component("argument.gamemode.invalid", token)])?;
    let selector = tokens.get(1).ok_or_else(|| failure(NEEDS_PLAYER))?;
    let mut lines = Vec::new();
    for target in targets(registry, selector)? {
        if let Some(frame) = switch_gamemode(registry, target.uuid, mode) {
            gamemode_changed_for(&target, mode, frame);
            lines.push(
                Component::translate("commands.gamemode.success.other")
                    .with(text(&target.name))
                    .with(Arg::Comp(Box::new(mode_component(mode)))),
            );
        }
    }
    announced(lines)
}

fn give_to(registry: &PlayerRegistry, args: &str) -> Outcome {
    let gift = parse_gift(args)?;
    let targets = targets(registry, &gift.selector)?;
    for target in &targets {
        let _ = target.sender.send(Outbound::Control(ControlMsg::Give {
            item: gift.item.id,
            count: gift.count,
        }));
    }
    announced(vec![gift_feedback(&gift, &targets)])
}

fn kill(registry: &PlayerRegistry, tokens: &[&str]) -> Outcome {
    let token = tokens.first().ok_or_else(|| failure(NEEDS_ENTITY))?;
    let mut rng = teleport::seed_rng();
    let victims = death::find_victims(registry, NOBODY, ORIGIN, token, &mut rng)
        .map_err(|err| vec![selector_error(err, token)])?;
    for victim in &victims {
        death::strike_down(registry, victim);
    }
    announced(vec![death::kill_feedback(&victims)])
}

fn change_difficulty(registry: &PlayerRegistry, args: &str) -> Outcome {
    let ruling = difficulty::rule(registry, args)?;
    let Some(state) = ruling.changed else {
        return private(vec![ruling.answer]);
    };
    broadcast_to_all(
        registry,
        CHANGE_DIFFICULTY,
        &change_difficulty_payload(state.value.id(), state.locked),
    );
    announced(vec![ruling.answer])
}

fn experience(registry: &PlayerRegistry, input: &str) -> Outcome {
    let order = parse_order(input).ok_or_else(|| incomplete(input))?;
    let targets = targets(registry, order.selector())?;
    let lines = order.run(registry, &targets)?;
    if order.is_query() {
        private(lines)
    } else {
        announced(lines)
    }
}

fn teleport_to(registry: &PlayerRegistry, tokens: &[&str]) -> Outcome {
    let (selector, place) = match tokens {
        [_] | [_, _, _] => return Err(failure(NEEDS_ENTITY)),
        [selector, place @ ..] if place.len() == 1 || place.len() == 3 => (*selector, place),
        _ => {
            let input = format!("tp {}", tokens.join(" "));
            return Err(incomplete(&input));
        }
    };
    let mut rng = teleport::seed_rng();
    let mut find = |token: &str| {
        teleport::resolve_targets(registry.players(), NOBODY, ORIGIN, token, &mut rng)
            .map_err(|err| vec![selector_error(err, token)])
    };
    let targets = find(selector)?;
    let first = targets[0].name.clone();
    let (position, feedback) = if let [x, y, z] = place {
        let position = teleport::eval_vec3([x, y, z], ORIGIN)
            .map_err(|_| failure("argument.pos.missing.double"))?;
        let feedback = teleport::location_feedback(&first, targets.len(), position);
        (position, feedback)
    } else {
        let destinations = find(place[0])?;
        let [destination] = &destinations[..] else {
            let err = teleport::SelectError::TooMany;
            return Err(vec![selector_error(err, place[0])]);
        };
        let position = [destination.x, destination.y, destination.z];
        let feedback = teleport::entity_feedback(&first, targets.len(), &destination.name);
        (position, feedback)
    };
    let [x, y, z] = position;
    for target in &targets {
        let teleport = ControlMsg::Teleport { x, y, z };
        let _ = target.sender.send(Outbound::Control(teleport));
    }
    announced(vec![feedback])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use verdigris_protocol::damage::GENERIC_KILL;

    use crate::access::AccessLists;
    use crate::frame_arc;
    use crate::registry::PublicVitals;

    struct Bench {
        registry: Arc<PlayerRegistry>,
        source: Source,
    }

    impl Bench {
        fn new(announces: bool) -> Bench {
            let nowhere = std::env::temp_dir().join("verdigris-console-absent");
            let access = AccessLists::load(&nowhere).with_white_list(false);
            let registry = PlayerRegistry::with_permissions("", 5, vec!["Chef".to_owned()], 0);
            Bench {
                registry: Arc::new(registry.with_access(access)),
                source: Source {
                    name: "Rcon".to_owned(),
                    uuid: None,
                    announces,
                },
            }
        }

        fn connect(&self, uuid: u128, name: &str) -> UnboundedReceiver<Outbound> {
            let (sender, inbox) = unbounded_channel();
            let place = (uuid as f64, 64.0, 0.0);
            self.registry
                .register(uuid, uuid as i32, place, name.to_owned(), 0, 0, sender);
            inbox
        }

        async fn run(&self, input: &str) -> String {
            execute(&self.registry, &self.source, input).await
        }
    }

    fn frames(inbox: &mut UnboundedReceiver<Outbound>) -> Vec<Arc<[u8]>> {
        let mut frames = Vec::new();
        while let Ok(outbound) = inbox.try_recv() {
            if let Outbound::Frame(frame) = outbound {
                frames.push(frame);
            }
        }
        frames
    }

    #[tokio::test]
    async fn answers_match_the_reference_server_without_players() {
        let bench = Bench::new(true);
        let unknown = "Unknown or incomplete command. See below for error";
        for (input, expected) in [
            (
                "list",
                "There are 0 of a max of 5 players online: ".to_owned(),
            ),
            (
                "/list",
                "There are 0 of a max of 5 players online: ".to_owned(),
            ),
            ("banlist", "There are no bans".to_owned()),
            ("stopp", format!("{unknown}stopp<--[HERE]")),
            ("", format!("{unknown}<--[HERE]")),
            ("  list", format!("{unknown}  list<--[HERE]")),
            ("kick", format!("{unknown}kick<--[HERE]")),
            (
                "op a b",
                "Incorrect argument for commandop a b<--[HERE]".to_owned(),
            ),
            ("kick Personne", "No player was found".to_owned()),
            (
                "ban-ip pasuneip",
                "Invalid IP address or unknown player".to_owned(),
            ),
            ("pardon-ip abc", "Invalid IP address".to_owned()),
            (
                "gamemode creative",
                "A player is required to run this command here".to_owned(),
            ),
            (
                "tp 1 2 3",
                "An entity is required to run this command here".to_owned(),
            ),
            (
                "kill",
                "An entity is required to run this command here".to_owned(),
            ),
            (
                "time set day",
                "Set minecraft:overworld to time marker minecraft:day".to_owned(),
            ),
            ("weather rain", "Set the weather to rain".to_owned()),
            ("say salut", String::new()),
            ("help op", "/op <targets>".to_owned()),
            ("save-on", "Saving is already turned on".to_owned()),
            ("save-off", "Automatic saving is now disabled".to_owned()),
        ] {
            assert_eq!(bench.run(input).await, expected, "{input:?}");
        }
        assert!(bench.run("help").await.contains("/list [uuids]"));
    }

    #[tokio::test]
    async fn commands_reach_the_players_they_name() {
        let bench = Bench::new(true);
        let mut alice = bench.connect(1, "Alice");
        let mut bob = bench.connect(2, "Bob");
        assert_eq!(
            bench.run("list").await,
            "There are 2 of a max of 5 players online: Alice, Bob"
        );
        assert_eq!(
            bench.run("gamemode creative Alice").await,
            "Set Alice's game mode to Creative Mode"
        );
        assert!(matches!(
            alice.try_recv(),
            Ok(Outbound::Control(ControlMsg::SetGamemode { mode: 1, .. }))
        ));
        assert_eq!(
            bench.run("give @a diamond_sword 2").await,
            "Gave 2 [Diamond Sword] to 2 players"
        );
        assert!(matches!(
            alice.try_recv(),
            Ok(Outbound::Control(ControlMsg::Give { count: 2, .. }))
        ));
        frames(&mut bob);
        assert_eq!(bench.run("tp Bob Alice").await, "Teleported Bob to Alice");
        assert!(matches!(
            bob.try_recv(),
            Ok(Outbound::Control(ControlMsg::Teleport {
                x: 1.0,
                y: 64.0,
                z: 0.0
            }))
        ));
        assert_eq!(
            bench.run("tp Bob 1.5 70 -2.25").await,
            "Teleported Bob to 1.500000, 70.000000, -2.250000"
        );
        assert_eq!(
            bench.run("tp Bob @a").await,
            "Only one entity is allowed, but the provided selector allows more than one"
        );
        frames(&mut bob);
        assert_eq!(
            bench.run("msg Bob deux mots").await,
            "You whisper to Bob: deux mots"
        );
        bench.run("say bonjour").await;
        let said = Component::translate("chat.type.announcement")
            .with(text("Rcon"))
            .with(text("bonjour"));
        let received = frames(&mut bob);
        assert_eq!(received.len(), 2);
        assert_eq!(received[1], system_chat_frame(&said).unwrap());
    }

    #[tokio::test]
    async fn kill_strikes_the_living_players_it_names() {
        let bench = Bench::new(true);
        let mut alice = bench.connect(1, "Alice");
        let mut bob = bench.connect(2, "Bob");
        let nobody = "No entity was found";
        assert_eq!(bench.run("kill Personne").await, nobody);
        assert_eq!(bench.run("kill Alice").await, "Killed Alice");
        assert_eq!(bench.run("/kill @a").await, "Killed 2 entities");
        for (inbox, blows) in [(&mut alice, 2), (&mut bob, 1)] {
            for _ in 0..blows {
                let Ok(Outbound::Control(ControlMsg::Hurt { source, amount, .. })) =
                    inbox.try_recv()
                else {
                    panic!("coup attendu");
                };
                assert_eq!((source.kind, amount), (GENERIC_KILL, f32::MAX));
            }
            assert!(inbox.try_recv().is_err());
        }
        let dead = PublicVitals {
            health: 0.0,
            ..PublicVitals::healthy()
        };
        bench.registry.publish_vitals(1, dead);
        assert_eq!(bench.run("kill Alice").await, nobody);
        assert_eq!(bench.run("kill @a").await, "Killed Bob");
    }

    #[tokio::test]
    async fn difficulty_is_read_then_changed_for_everyone() {
        let bench = Bench::new(true);
        let mut alice = bench.connect(1, "Alice");
        for (input, expected) in [
            ("difficulty", "The difficulty is Normal"),
            (
                "difficulty normal",
                "The difficulty did not change; it is already set to Normal",
            ),
            ("difficulty hard", "The difficulty has been set to Hard"),
            ("difficulty", "The difficulty is Hard"),
        ] {
            assert_eq!(bench.run(input).await, expected, "{input:?}");
        }
        let refused = bench.run("difficulty extreme").await;
        assert!(refused.starts_with("Unknown or incomplete command"));
        assert_eq!(
            frames(&mut alice),
            [frame_arc(CHANGE_DIFFICULTY, &[3, 0]).unwrap()]
        );
    }

    #[tokio::test]
    async fn experience_is_given_and_read_from_the_console() {
        let bench = Bench::new(true);
        let mut chief = bench.connect(1, "Chef");
        let _bob = bench.connect(2, "Bob");
        for (input, expected) in [
            ("xp add Bob 7", "Gave 7 experience points to Bob"),
            (
                "xp set @a 20 levels",
                "Set 20 experience levels on 2 players",
            ),
            (
                "experience query Bob levels",
                "Bob has 20 experience levels",
            ),
            (
                "xp set Bob 1000",
                "Cannot set experience points above the maximum points for the player's current level",
            ),
            (
                "xp query @a points",
                "Only one player is allowed, but the provided selector allows more than one",
            ),
            ("xp add Personne 1", "No player was found"),
            (
                "xp set Bob",
                "Unknown or incomplete command. See below for errorxp set Bob<--[HERE]",
            ),
        ] {
            assert_eq!(bench.run(input).await, expected, "{input:?}");
        }
        assert_eq!(frames(&mut chief).len(), 2);
    }

    #[tokio::test]
    async fn operators_hear_the_console_unless_told_not_to() {
        for announces in [true, false] {
            let bench = Bench::new(announces);
            let mut chief = bench.connect(1, "Chef");
            bench.run("save-off").await;
            bench.run("list").await;
            bench.run("save-off").await;
            assert_eq!(frames(&mut chief).len(), usize::from(announces));
        }
    }
}
