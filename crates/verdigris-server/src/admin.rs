use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;
use tracing::{error, info};
use verdigris_protocol::{
    Arg, Component, offline_uuid, syntax_error_components, unknown_command_components,
    validate_name,
};

use crate::access::{
    AccessLists, Ban, BanDetails, DISCONNECT_BANNED, DISCONNECT_NOT_WHITELISTED, IpBan, Profile,
};
use crate::english::plain_text;
use crate::registry::{ControlMsg, Outbound, PlayerHandle, PlayerRegistry};
use crate::{broadcast_permission_change, persistence, select_players, system_chat_frame};

const DISCONNECT_IP_BANNED: &str = "multiplayer.disconnect.ip_banned";
const DISCONNECT_KICKED: &str = "multiplayer.disconnect.kicked";
pub(crate) const NO_PLAYER_FOUND: &str = "argument.entity.notfound.player";
const UNKNOWN_PLAYER: &str = "argument.player.unknown";
const WRONG_ARGUMENT: &str = "command.unknown.argument";
pub(crate) const COMMAND_FAILED: &str = "command.failed";

#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub(crate) name: String,
    pub(crate) uuid: Option<u128>,
    pub(crate) announces: bool,
}

pub(crate) enum CoreRequest {
    SaveChunks(oneshot::Sender<bool>),
    Stop,
}

pub(crate) struct CoreLink {
    requests: Mutex<Option<UnboundedSender<CoreRequest>>>,
    autosave: AtomicBool,
}

impl CoreLink {
    pub(crate) fn new() -> Self {
        CoreLink {
            requests: Mutex::new(None),
            autosave: AtomicBool::new(true),
        }
    }

    pub(crate) fn attach(&self) -> UnboundedReceiver<CoreRequest> {
        let (sender, requests) = unbounded_channel();
        *self.requests.lock().unwrap() = Some(sender);
        requests
    }

    pub(crate) fn autosave(&self) -> bool {
        self.autosave.load(Ordering::Relaxed)
    }

    fn switch_autosave(&self, active: bool) -> bool {
        self.autosave.swap(active, Ordering::Relaxed) != active
    }

    fn ask(&self, request: CoreRequest) {
        if let Some(requests) = &*self.requests.lock().unwrap() {
            let _ = requests.send(request);
        }
    }

    async fn save_chunks(&self) -> bool {
        let (done, saved) = oneshot::channel();
        self.ask(CoreRequest::SaveChunks(done));
        saved.await.unwrap_or(false)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Announced(Component),
    Private(Component),
}

pub(crate) type Outcome = Result<Vec<Line>, Vec<Component>>;

struct Words<'a> {
    input: &'a str,
    at: usize,
}

impl<'a> Words<'a> {
    fn new(input: &'a str) -> Self {
        Words { input, at: 0 }
    }

    fn rest(&mut self) -> &'a str {
        let left = &self.input[self.at..];
        self.at = self.input.len() - left.trim_start().len();
        self.input[self.at..].trim_end()
    }

    fn next(&mut self) -> Option<&'a str> {
        let word = self.rest().split_whitespace().next()?;
        self.at += word.len();
        Some(word)
    }

    fn cursor(&self) -> usize {
        self.input[..self.at].chars().count()
    }

    fn required(&mut self) -> Result<&'a str, Vec<Component>> {
        self.next()
            .ok_or_else(|| unknown_command_components(self.input, self.cursor()))
    }

    fn wrong_argument(&self, word: &str) -> Vec<Component> {
        let cursor = self.cursor() - word.chars().count();
        syntax_error_components(WRONG_ARGUMENT, self.input, cursor)
    }

    fn end(&mut self) -> Result<(), Vec<Component>> {
        match self.next() {
            Some(word) => Err(self.wrong_argument(word)),
            None => Ok(()),
        }
    }

    fn last(&mut self) -> Result<&'a str, Vec<Component>> {
        let word = self.required()?;
        self.end()?;
        Ok(word)
    }
}

pub(crate) fn failure(key: &str) -> Vec<Component> {
    vec![Component::translate(key).color("red")]
}

fn announced(component: Component) -> Outcome {
    Ok(vec![Line::Announced(component)])
}

fn text(value: impl Into<String>) -> Arg {
    Arg::Str(value.into())
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        "op" | "deop"
            | "ban"
            | "ban-ip"
            | "pardon"
            | "pardon-ip"
            | "banlist"
            | "whitelist"
            | "kick"
            | "stop"
            | "save-all"
            | "save-on"
            | "save-off"
    )
}

pub(crate) fn waits_for_sessions(name: &str) -> bool {
    name == "save-all"
}

pub(crate) async fn execute(
    registry: &Arc<PlayerRegistry>,
    source: &Source,
    input: &str,
    mut reply: impl FnMut(Component),
) {
    info!(auteur = %source.name, commande = ?input, "commande d'administration");
    let mut report = |outcome| report(registry, source, outcome, &mut reply);
    match input.split_whitespace().next().unwrap_or("") {
        "kick" => {
            report(kick(registry, source, input));
        }
        "save-on" => {
            report(switch_autosave(registry, input, true));
        }
        "save-off" => {
            report(switch_autosave(registry, input, false));
        }
        "save-all" => {
            if report(announce_save(input)) {
                report(save_all(registry).await);
            }
        }
        "stop" => {
            if report(announce_stop(input)) {
                registry.core.ask(CoreRequest::Stop);
            }
        }
        _ => {
            let (registry, source) = (Arc::clone(registry), source.clone());
            let input = input.to_owned();
            let change = spawn_blocking(move || change_lists(&registry, &source, &input));
            report(change.await.unwrap_or_else(|err| {
                error!(erreur = %err, "commande d'administration interrompue");
                Err(failure(COMMAND_FAILED))
            }));
        }
    }
}

pub(crate) fn report(
    registry: &PlayerRegistry,
    source: &Source,
    outcome: Outcome,
    mut reply: impl FnMut(Component),
) -> bool {
    let lines = match outcome {
        Ok(lines) => lines,
        Err(errors) => {
            errors.into_iter().for_each(reply);
            return false;
        }
    };
    for line in lines {
        match line {
            Line::Private(component) => reply(component),
            Line::Announced(component) => {
                announce(registry, source, &component);
                reply(component);
            }
        }
    }
    true
}

fn bare_command(input: &str) -> Result<(), Vec<Component>> {
    let mut words = Words::new(input);
    words.required()?;
    words.end()
}

fn kick(registry: &PlayerRegistry, source: &Source, input: &str) -> Outcome {
    let mut words = Words::new(input);
    words.required()?;
    let selector = words.required()?;
    let targets = if selector.starts_with('@') {
        let players = registry.players();
        let author = source.uuid.unwrap_or_default();
        let place = players
            .iter()
            .find(|handle| handle.uuid == author)
            .map_or((0.0, 0.0, 0.0), |handle| (handle.x, handle.y, handle.z));
        select_players(players, author, place, selector)
    } else {
        connected(registry, selector).into_iter().collect()
    };
    if targets.is_empty() {
        return Err(failure(NO_PLAYER_FOUND));
    }
    let (reason, shown) = match words.rest() {
        "" => {
            let reason = Component::translate(DISCONNECT_KICKED);
            (reason.clone(), Arg::Comp(Box::new(reason)))
        }
        reason => (Component::text(reason), text(reason)),
    };
    let mut lines = Vec::with_capacity(targets.len());
    for handle in targets {
        disconnect(&handle, &reason);
        lines.push(Line::Announced(
            Component::translate("commands.kick.success")
                .with(text(handle.name))
                .with(shown.clone()),
        ));
    }
    Ok(lines)
}

fn switch_autosave(registry: &PlayerRegistry, input: &str, active: bool) -> Outcome {
    bare_command(input)?;
    let (done, already) = if active {
        ("commands.save.enabled", "commands.save.alreadyOn")
    } else {
        ("commands.save.disabled", "commands.save.alreadyOff")
    };
    if !registry.core.switch_autosave(active) {
        return Err(failure(already));
    }
    announced(Component::translate(done))
}

fn announce_save(input: &str) -> Outcome {
    let mut words = Words::new(input);
    words.required()?;
    match words.next() {
        None => {}
        Some("flush") => words.end()?,
        Some(other) => return Err(words.wrong_argument(other)),
    }
    Ok(vec![Line::Private(Component::translate(
        "commands.save.saving",
    ))])
}

async fn save_all(registry: &PlayerRegistry) -> Outcome {
    let players = persistence::request_saves(registry);
    let (chunks, players) = tokio::join!(registry.core.save_chunks(), players.finish());
    if !(chunks && players) {
        return Err(failure("commands.save.failed"));
    }
    announced(Component::translate("commands.save.success"))
}

fn announce_stop(input: &str) -> Outcome {
    bare_command(input)?;
    announced(Component::translate("commands.stop.stopping"))
}

fn announce(registry: &PlayerRegistry, source: &Source, component: &Component) {
    let mut line = Component::translate("chat.type.admin")
        .with(text(source.name.as_str()))
        .with(Arg::Comp(Box::new(component.clone())))
        .color("gray");
    line.style.italic = Some(true);
    info!(retour = ?plain_text(&line), "commande réussie");
    if !source.announces {
        return;
    }
    let Some(frame) = system_chat_frame(&line) else {
        return;
    };
    for handle in registry.players() {
        if Some(handle.uuid) != source.uuid && registry.is_op(handle.uuid, &handle.name) {
            let _ = handle.sender.send(Outbound::Frame(Arc::clone(&frame)));
        }
    }
}

fn disconnect(handle: &PlayerHandle, reason: &Component) {
    let _ = handle
        .sender
        .send(Outbound::Control(ControlMsg::Disconnect {
            reason: Box::new(reason.clone()),
        }));
}

fn connected(registry: &PlayerRegistry, name: &str) -> Option<PlayerHandle> {
    registry
        .players()
        .into_iter()
        .find(|handle| handle.name.eq_ignore_ascii_case(name))
}

fn resolve(
    registry: &PlayerRegistry,
    access: &AccessLists,
    name: &str,
) -> Result<Profile, Vec<Component>> {
    if let Some(handle) = connected(registry, name) {
        return Ok(Profile {
            uuid: handle.uuid,
            name: handle.name,
        });
    }
    if let Some(profile) = access.cached(name) {
        return Ok(profile);
    }
    if validate_name(name).is_err() {
        return Err(failure(UNKNOWN_PLAYER));
    }
    match registry.login.accounts() {
        Some(accounts) => accounts.profile(name).map_err(|_| failure(UNKNOWN_PLAYER)),
        None => Ok(Profile {
            uuid: offline_uuid(name),
            name: name.to_owned(),
        }),
    }
}

fn change_lists(registry: &Arc<PlayerRegistry>, source: &Source, input: &str) -> Outcome {
    let access = registry.access().ok_or_else(|| failure(COMMAND_FAILED))?;
    let mut words = Words::new(input);
    match words.required()? {
        "op" => op(registry, access, words.last()?),
        "deop" => deop(registry, access, words.last()?),
        "ban" => {
            let name = words.required()?;
            ban(registry, access, name, details(source, words.rest()))
        }
        "ban-ip" => {
            let target = words.required()?;
            ban_ip(registry, access, target, details(source, words.rest()))
        }
        "pardon" => pardon(registry, access, words.last()?),
        "pardon-ip" => pardon_ip(access, words.last()?),
        "banlist" => {
            let kind = words.next();
            words.end()?;
            match kind {
                None => Ok(ban_list(access, true, true)),
                Some("players") => Ok(ban_list(access, true, false)),
                Some("ips") => Ok(ban_list(access, false, true)),
                Some(other) => Err(words.wrong_argument(other)),
            }
        }
        "whitelist" => {
            let action = words.required()?;
            match action {
                "add" | "remove" => {
                    let name = words.last()?;
                    change_white_list(registry, access, action == "add", name)
                }
                "on" | "off" | "list" | "reload" => {
                    words.end()?;
                    white_list_state(registry, access, action)
                }
                other => Err(words.wrong_argument(other)),
            }
        }
        _ => Err(unknown_command_components(input, 0)),
    }
}

fn details(source: &Source, reason: &str) -> BanDetails {
    let reason = (!reason.is_empty()).then(|| reason.to_owned());
    BanDetails::new(&source.name, reason)
}

fn op(registry: &Arc<PlayerRegistry>, access: &AccessLists, name: &str) -> Outcome {
    let profile = resolve(registry, access, name)?;
    if !access.add_op(profile.uuid, &profile.name, registry.op_level()) {
        return Err(failure("commands.op.failed"));
    }
    refresh_level(registry, &profile);
    announced(Component::translate("commands.op.success").with(text(profile.name)))
}

fn deop(registry: &Arc<PlayerRegistry>, access: &AccessLists, name: &str) -> Outcome {
    let profile = match access.op_named(name) {
        Some(profile) => profile,
        None => resolve(registry, access, name)?,
    };
    if !access.remove_op(profile.uuid) {
        return Err(failure("commands.deop.failed"));
    }
    refresh_level(registry, &profile);
    expel_unlisted(registry, access);
    announced(Component::translate("commands.deop.success").with(text(profile.name)))
}

fn refresh_level(registry: &Arc<PlayerRegistry>, profile: &Profile) {
    let level = registry.level_of(profile.uuid, &profile.name);
    broadcast_permission_change(registry, profile.uuid, level);
}

fn ban(
    registry: &PlayerRegistry,
    access: &AccessLists,
    name: &str,
    details: BanDetails,
) -> Outcome {
    let profile = resolve(registry, access, name)?;
    let success = Component::translate("commands.ban.success")
        .with(text(profile.name.as_str()))
        .with(details.reason());
    let uuid = profile.uuid;
    if !access.ban(Ban { profile, details }) {
        return Err(failure("commands.ban.failed"));
    }
    let reason = Component::translate(DISCONNECT_BANNED);
    for handle in registry.players() {
        if handle.uuid == uuid {
            disconnect(&handle, &reason);
        }
    }
    announced(success)
}

fn ban_ip(
    registry: &PlayerRegistry,
    access: &AccessLists,
    target: &str,
    details: BanDetails,
) -> Outcome {
    let of_player = || registry.address_of(connected(registry, target)?.uuid);
    let ip = target
        .parse::<IpAddr>()
        .ok()
        .or_else(of_player)
        .ok_or_else(|| failure("commands.banip.invalid"))?
        .to_canonical();
    let mut lines = vec![Line::Announced(
        Component::translate("commands.banip.success")
            .with(text(ip.to_string()))
            .with(details.reason()),
    )];
    if !access.ban_ip(IpBan { ip, details }) {
        return Err(failure("commands.banip.failed"));
    }
    let mut players = registry.players();
    players.retain(|handle| registry.address_of(handle.uuid) == Some(ip));
    players.sort_by(|a, b| a.name.cmp(&b.name));
    if !players.is_empty() {
        let names: Vec<&str> = players.iter().map(|handle| handle.name.as_str()).collect();
        lines.push(Line::Announced(
            Component::translate("commands.banip.info")
                .with(Arg::Int(players.len() as i32))
                .with(text(names.join(", "))),
        ));
        let reason = Component::translate(DISCONNECT_IP_BANNED);
        for handle in &players {
            disconnect(handle, &reason);
        }
    }
    Ok(lines)
}

fn pardon(registry: &PlayerRegistry, access: &AccessLists, name: &str) -> Outcome {
    let profile = match access.ban_named(name) {
        Some(profile) => profile,
        None => resolve(registry, access, name)?,
    };
    if !access.pardon(profile.uuid) {
        return Err(failure("commands.pardon.failed"));
    }
    announced(Component::translate("commands.pardon.success").with(text(profile.name)))
}

fn pardon_ip(access: &AccessLists, target: &str) -> Outcome {
    let ip = target
        .parse::<IpAddr>()
        .map_err(|_| failure("commands.pardonip.invalid"))?
        .to_canonical();
    if !access.pardon_ip(ip) {
        return Err(failure("commands.pardonip.failed"));
    }
    announced(Component::translate("commands.pardonip.success").with(text(ip.to_string())))
}

fn ban_list(access: &AccessLists, players: bool, ips: bool) -> Vec<Line> {
    let mut entries = Vec::new();
    if players {
        for Ban { profile, details } in access.bans() {
            entries.push((profile.name, details));
        }
    }
    if ips {
        for IpBan { ip, details } in access.ip_bans() {
            entries.push((ip.to_string(), details));
        }
    }
    if entries.is_empty() {
        return vec![Line::Private(Component::translate("commands.banlist.none"))];
    }
    let count = Component::translate("commands.banlist.list").with(Arg::Int(entries.len() as i32));
    let mut lines = vec![Line::Private(count)];
    lines.extend(entries.into_iter().map(|(target, details)| {
        Line::Private(
            Component::translate("commands.banlist.entry")
                .with(text(target))
                .with(text(details.source.as_str()))
                .with(details.reason()),
        )
    }));
    lines
}

fn change_white_list(
    registry: &PlayerRegistry,
    access: &AccessLists,
    adding: bool,
    name: &str,
) -> Outcome {
    if adding {
        let profile = resolve(registry, access, name)?;
        let name = text(profile.name.as_str());
        if !access.list(profile) {
            return Err(failure("commands.whitelist.add.failed"));
        }
        return announced(Component::translate("commands.whitelist.add.success").with(name));
    }
    let profile = match access.listed_named(name) {
        Some(profile) => profile,
        None => resolve(registry, access, name)?,
    };
    if !access.unlist(profile.uuid) {
        return Err(failure("commands.whitelist.remove.failed"));
    }
    expel_unlisted(registry, access);
    announced(Component::translate("commands.whitelist.remove.success").with(text(profile.name)))
}

fn white_list_state(registry: &PlayerRegistry, access: &AccessLists, action: &str) -> Outcome {
    let key = match action {
        "list" => {
            let names = access.listed_names();
            return Ok(vec![Line::Private(if names.is_empty() {
                Component::translate("commands.whitelist.none")
            } else {
                Component::translate("commands.whitelist.list")
                    .with(Arg::Int(names.len() as i32))
                    .with(text(names.join(", ")))
            })]);
        }
        "reload" => {
            access.reload_white_list();
            "commands.whitelist.reloaded"
        }
        "on" if access.switch_white_list(true) => "commands.whitelist.enabled",
        "on" => return Err(failure("commands.whitelist.alreadyOn")),
        _ if access.switch_white_list(false) => "commands.whitelist.disabled",
        _ => return Err(failure("commands.whitelist.alreadyOff")),
    };
    expel_unlisted(registry, access);
    announced(Component::translate(key))
}

fn expel_unlisted(registry: &PlayerRegistry, access: &AccessLists) {
    if !access.enforced() {
        return;
    }
    let reason = Component::translate(DISCONNECT_NOT_WHITELISTED);
    for handle in registry.players() {
        if !access.listed(handle.uuid, registry.is_op(handle.uuid, &handle.name)) {
            disconnect(&handle, &reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use crate::access::{BANNED_IPS_FILE, BANNED_PLAYERS_FILE};
    use crate::server_config::{OPS_FILE, PROPERTIES_FILE, WHITELIST_FILE};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct Bench {
        root: PathBuf,
        registry: Arc<PlayerRegistry>,
        source: Source,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    type Inbox = UnboundedReceiver<Outbound>;

    impl Bench {
        fn new(white_list: bool, enforced: bool) -> Bench {
            let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("verdigris-admin-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let access = AccessLists::load(&root)
                .with_white_list(white_list)
                .with_enforcement(enforced);
            let registry = PlayerRegistry::with_permissions("", 5, vec!["Chef".to_owned()], 0)
                .with_op_level(3)
                .with_access(access);
            Bench {
                root,
                registry: Arc::new(registry),
                source: Source {
                    name: "Chef".to_owned(),
                    uuid: Some(offline_uuid("Chef")),
                    announces: true,
                },
            }
        }

        fn connect(&self, name: &str, address: &str) -> Inbox {
            let (sender, inbox) = unbounded_channel();
            let uuid = offline_uuid(name);
            self.registry
                .register(uuid, 7, (0.0, 0.0, 0.0), name.to_owned(), 0, 0, sender);
            self.registry.set_address(uuid, address.parse().unwrap());
            inbox
        }

        async fn run(&self, input: &str) -> Vec<Component> {
            let mut lines = Vec::new();
            execute(&self.registry, &self.source, input, |line| lines.push(line)).await;
            lines
        }

        fn file(&self, name: &str) -> String {
            fs::read_to_string(self.root.join(name)).unwrap()
        }
    }

    fn says(key: &str, args: &[&str]) -> Vec<Component> {
        let args = args.iter().map(|&arg| text(arg));
        vec![args.fold(Component::translate(key), Component::with)]
    }

    fn expelled(inbox: &mut Inbox) -> Option<Component> {
        while let Ok(outbound) = inbox.try_recv() {
            if let Outbound::Control(ControlMsg::Disconnect { reason }) = outbound {
                return Some(*reason);
            }
        }
        None
    }

    fn default_reason() -> Arg {
        Arg::Comp(Box::new(Component::translate(
            "multiplayer.disconnect.banned.reason.default",
        )))
    }

    #[tokio::test]
    async fn names_resolve_to_connected_then_cached_then_offline_players() {
        let bench = Bench::new(true, false);
        let _verdi = bench.connect("Verdi", "10.0.0.1");
        bench.registry.remember(77, "Ancien");
        assert_eq!(
            bench.run("op verdi").await,
            says("commands.op.success", &["Verdi"])
        );
        assert_eq!(bench.run("op Verdi").await, failure("commands.op.failed"));
        assert!(bench.file(OPS_FILE).contains("\"level\": 3"));
        assert_eq!(
            bench.run("whitelist add ANCIEN").await,
            says("commands.whitelist.add.success", &["Ancien"])
        );
        assert_eq!(
            bench.run("whitelist add Absent").await,
            says("commands.whitelist.add.success", &["Absent"])
        );
        let access = bench.registry.access().unwrap();
        assert!(access.listed(77, false));
        assert!(access.listed(offline_uuid("Absent"), false));
        assert!(!access.listed(offline_uuid("absent"), false));
        for name in ["@a", "nom-interdit", "BeaucoupTropLongPourUnNom"] {
            let refused = bench.run(&format!("whitelist add {name}")).await;
            assert_eq!(refused, failure("argument.player.unknown"), "{name}");
        }
        assert_eq!(
            bench.run("whitelist list").await,
            vec![
                Component::translate("commands.whitelist.list")
                    .with(Arg::Int(2))
                    .with(text("Ancien, Absent"))
            ]
        );
        assert_eq!(
            bench.run("whitelist remove absent").await,
            says("commands.whitelist.remove.success", &["Absent"])
        );
        assert_eq!(
            bench.run("whitelist remove absent").await,
            failure("commands.whitelist.remove.failed")
        );
        assert_eq!(
            bench.run("deop VERDI").await,
            says("commands.deop.success", &["Verdi"])
        );
        assert_eq!(
            bench.run("deop Verdi").await,
            failure("commands.deop.failed")
        );
    }

    #[tokio::test]
    async fn an_address_ban_expels_everyone_behind_it() {
        let bench = Bench::new(false, false);
        let mut first = bench.connect("Un", "10.0.0.1");
        let mut second = bench.connect("Deux", "10.0.0.1");
        let mut other = bench.connect("Trois", "10.0.0.3");
        let success = Component::translate("commands.banip.success")
            .with(text("10.0.0.1"))
            .with(text("trop de bruit"));
        let info = Component::translate("commands.banip.info")
            .with(Arg::Int(2))
            .with(text("Deux, Un"));
        assert_eq!(bench.run("ban-ip un trop de bruit").await, [success, info]);
        let reason = Component::translate("multiplayer.disconnect.ip_banned");
        assert_eq!(expelled(&mut first), Some(reason.clone()));
        assert_eq!(expelled(&mut second), Some(reason));
        assert_eq!(expelled(&mut other), None);
        assert!(bench.file(BANNED_IPS_FILE).contains("\"ip\": \"10.0.0.1\""));
        for (input, key) in [
            ("ban-ip ::ffff:10.0.0.1", "commands.banip.failed"),
            ("ban-ip Personne", "commands.banip.invalid"),
            ("pardon-ip Un", "commands.pardonip.invalid"),
            ("pardon-ip 10.0.0.9", "commands.pardonip.failed"),
        ] {
            assert_eq!(bench.run(input).await, failure(key), "{input}");
        }
        assert_eq!(
            bench.run("ban-ip 2001:db8::1").await,
            vec![
                Component::translate("commands.banip.success")
                    .with(text("2001:db8::1"))
                    .with(default_reason())
            ]
        );
        assert_eq!(
            bench.run("pardon-ip 10.0.0.1").await,
            says("commands.pardonip.success", &["10.0.0.1"])
        );
    }

    #[tokio::test]
    async fn the_ban_list_names_target_source_and_reason() {
        let bench = Bench::new(false, false);
        let mut verdi = bench.connect("Verdi", "10.0.0.1");
        let none = says("commands.banlist.none", &[]);
        assert_eq!(bench.run("banlist").await, none);
        let success = Component::translate("commands.ban.success")
            .with(text("Verdi"))
            .with(default_reason());
        assert_eq!(bench.run("ban verdi").await, [success]);
        assert_eq!(
            expelled(&mut verdi),
            Some(Component::translate("multiplayer.disconnect.banned"))
        );
        assert_eq!(bench.run("ban Verdi").await, failure("commands.ban.failed"));
        bench.run("ban-ip 10.0.0.9 Vilain").await;
        let count = |n| Component::translate("commands.banlist.list").with(Arg::Int(n));
        let entry = |target: &str, reason| {
            Component::translate("commands.banlist.entry")
                .with(text(target))
                .with(text("Chef"))
                .with(reason)
        };
        let player = entry("Verdi", default_reason());
        let address = entry("10.0.0.9", text("Vilain"));
        assert_eq!(
            bench.run("banlist").await,
            [count(2), player.clone(), address.clone()]
        );
        assert_eq!(bench.run("banlist players").await, [count(1), player]);
        assert_eq!(bench.run("banlist ips").await, [count(1), address]);
        assert_eq!(
            bench.run("pardon VERDI").await,
            says("commands.pardon.success", &["Verdi"])
        );
        assert_eq!(bench.file(BANNED_PLAYERS_FILE), "[]");
        assert_eq!(
            bench.run("pardon Verdi").await,
            failure("commands.pardon.failed")
        );
    }

    #[tokio::test]
    async fn an_enforced_white_list_expels_those_who_leave_it() {
        let bench = Bench::new(false, true);
        let mut chief = bench.connect("Chef", "10.0.0.1");
        let mut verdi = bench.connect("Verdi", "10.0.0.2");
        let mut autre = bench.connect("Autre", "10.0.0.3");
        bench.run("whitelist add Verdi").await;
        assert_eq!(expelled(&mut autre), None, "liste encore inactive");
        assert_eq!(
            bench.run("whitelist on").await,
            says("commands.whitelist.enabled", &[])
        );
        let reason = Component::translate("multiplayer.disconnect.not_whitelisted");
        assert_eq!(expelled(&mut autre), Some(reason.clone()));
        assert_eq!(expelled(&mut verdi), None);
        assert!(bench.file(PROPERTIES_FILE).contains("white-list=true"));
        assert_eq!(
            bench.run("whitelist on").await,
            failure("commands.whitelist.alreadyOn")
        );
        fs::write(bench.root.join(WHITELIST_FILE), "[]").unwrap();
        assert_eq!(
            bench.run("whitelist reload").await,
            says("commands.whitelist.reloaded", &[])
        );
        assert_eq!(expelled(&mut verdi), Some(reason));
        assert_eq!(expelled(&mut chief), None, "un opérateur reste");
        assert_eq!(
            bench.run("whitelist off").await,
            says("commands.whitelist.disabled", &[])
        );
        assert_eq!(
            bench.run("whitelist off").await,
            failure("commands.whitelist.alreadyOff")
        );
        assert_eq!(
            bench.run("whitelist list").await,
            says("commands.whitelist.none", &[])
        );
    }

    #[tokio::test]
    async fn other_operators_hear_about_successes_only() {
        let bench = Bench::new(false, false);
        let mut chief = bench.connect("Chef", "10.0.0.1");
        let mut player = bench.connect("Verdi", "10.0.0.2");
        let mut deputy = bench.connect("Adjoint", "10.0.0.3");
        bench.run("op Adjoint").await;
        while deputy.try_recv().is_ok() {}
        let frames = |inbox: &mut Inbox| {
            let mut frames = Vec::new();
            while let Ok(Outbound::Frame(frame)) = inbox.try_recv() {
                frames.push(frame);
            }
            frames
        };
        bench.run("banlist").await;
        bench.run("pardon Absent").await;
        assert!(frames(&mut deputy).is_empty());
        let success = bench.run("whitelist add Absent").await.remove(0);
        let mut line = Component::translate("chat.type.admin")
            .with(text("Chef"))
            .with(Arg::Comp(Box::new(success)))
            .color("gray");
        line.style.italic = Some(true);
        assert_eq!(frames(&mut deputy), [system_chat_frame(&line).unwrap()]);
        assert!(frames(&mut chief).is_empty() && frames(&mut player).is_empty());
    }

    #[tokio::test]
    async fn kick_reaches_one_player_or_all_of_them() {
        let bench = Bench::new(false, false);
        let mut chief = bench.connect("Chef", "10.0.0.1");
        let mut verdi = bench.connect("Verdi", "10.0.0.2");
        assert_eq!(
            bench.run("kick verdi  Dehors  vite").await,
            says("commands.kick.success", &["Verdi", "Dehors  vite"])
        );
        assert_eq!(expelled(&mut verdi), Some(Component::text("Dehors  vite")));
        for target in ["Absent", "@inconnu"] {
            let refused = bench.run(&format!("kick {target}")).await;
            assert_eq!(refused, failure("argument.entity.notfound.player"));
        }
        assert_eq!(expelled(&mut chief), None);
        assert_eq!(bench.run("kick @a").await.len(), 2);
        let reason = Component::translate("multiplayer.disconnect.kicked");
        assert_eq!(expelled(&mut chief), Some(reason.clone()));
        assert_eq!(expelled(&mut verdi), Some(reason));
    }

    #[tokio::test]
    async fn saving_and_stopping_go_through_the_world_loop() {
        let bench = Bench::new(false, false);
        let saving = Component::translate("commands.save.saving");
        let failed = failure("commands.save.failed").remove(0);
        assert_eq!(
            bench.run("save-all").await,
            [saving.clone(), failed.clone()]
        );

        let mut requests = bench.registry.core.attach();
        let world = tokio::spawn(async move {
            for healthy in [true, false] {
                match requests.recv().await {
                    Some(CoreRequest::SaveChunks(done)) => done.send(healthy).unwrap(),
                    _ => panic!("sauvegarde attendue"),
                }
            }
            matches!(requests.recv().await, Some(CoreRequest::Stop))
        });
        let success = Component::translate("commands.save.success");
        assert_eq!(bench.run("save-all flush").await, [saving.clone(), success]);
        assert_eq!(bench.run("save-all").await, [saving, failed]);
        assert_eq!(bench.run("stop").await, says("commands.stop.stopping", &[]));
        assert!(world.await.unwrap());

        for (input, key, active) in [
            ("save-on", "commands.save.alreadyOn", true),
            ("save-off", "commands.save.disabled", false),
            ("save-off", "commands.save.alreadyOff", false),
            ("save-on", "commands.save.enabled", true),
        ] {
            let expected = match key.contains("already") {
                true => failure(key),
                false => says(key, &[]),
            };
            assert_eq!(bench.run(input).await, expected, "{input}");
            assert_eq!(bench.registry.core.autosave(), active, "{input}");
        }
    }

    #[tokio::test]
    async fn malformed_commands_point_at_the_mistake() {
        let bench = Bench::new(false, false);
        let unknown = |input: &str| {
            let end = input.trim_end().chars().count();
            unknown_command_components(input, end)
        };
        for input in ["op", "ban-ip", "whitelist", "whitelist add", "kick"] {
            assert_eq!(bench.run(input).await, unknown(input), "{input}");
        }
        for (input, cursor) in [
            ("op a b", 5),
            ("banlist x", 8),
            ("banlist ips x", 12),
            ("whitelist on x", 13),
            ("stop tout", 5),
            ("save-all vite", 9),
            ("whitelist xé", 10),
        ] {
            let expected = syntax_error_components("command.unknown.argument", input, cursor);
            assert_eq!(bench.run(input).await, expected, "{input}");
        }
        assert!(!bench.root.join(OPS_FILE).exists());
        let bare = Arc::new(PlayerRegistry::with_permissions("", 5, Vec::new(), 0));
        let mut lines = Vec::new();
        execute(&bare, &bench.source, "op Verdi", |line| lines.push(line)).await;
        assert_eq!(lines, failure("command.failed"));
    }
}
