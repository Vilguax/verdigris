use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use tracing::{error, info, warn};
use verdigris_protocol::{Arg, Component, MAX_PERMISSION_LEVEL, offline_uuid};

use crate::dates::Date;
use crate::listfile::{Layout, ListEntry, ListFile, read_text, read_uuid, uuid_value};
use crate::server_config::{OPS_FILE, PROPERTIES_FILE, WHITELIST_FILE, store_white_list};

pub const USERCACHE_FILE: &str = "usercache.json";
pub const BANNED_PLAYERS_FILE: &str = "banned-players.json";
pub const BANNED_IPS_FILE: &str = "banned-ips.json";
const FOREVER: &str = "forever";
const UNKNOWN_SOURCE: &str = "(Unknown)";
pub(crate) const DISCONNECT_NOT_WHITELISTED: &str = "multiplayer.disconnect.not_whitelisted";
pub(crate) const DISCONNECT_BANNED: &str = "multiplayer.disconnect.banned";
const DISCONNECT_BANNED_IP: &str = "multiplayer.disconnect.banned_ip";
const DEFAULT_REASON: &str = "multiplayer.disconnect.banned.reason.default";
const MAX_CACHED_USERS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Profile {
    pub(crate) uuid: u128,
    pub(crate) name: String,
}

fn read_profile(object: &Map<String, Value>) -> Option<Profile> {
    Some(Profile {
        uuid: read_uuid(object)?,
        name: read_text(object, "name")?,
    })
}

impl Profile {
    fn is_named(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    fn is_offline(&self) -> bool {
        self.uuid == offline_uuid(&self.name)
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("uuid", uuid_value(self.uuid)),
            ("name", Value::from(self.name.as_str())),
        ]
    }
}

impl ListEntry for Profile {
    fn read(object: &Map<String, Value>, _now: Date) -> Option<Self> {
        read_profile(object)
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        Profile::fields(self)
    }

    fn same_key(&self, other: &Self) -> bool {
        self.uuid == other.uuid
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BanDetails {
    pub(crate) created: Date,
    pub(crate) source: String,
    pub(crate) expires: Option<Date>,
    pub(crate) reason: Option<String>,
}

impl BanDetails {
    pub(crate) fn new(source: &str, reason: Option<String>) -> Self {
        BanDetails {
            created: Date::now(),
            source: source.to_owned(),
            expires: None,
            reason,
        }
    }

    pub(crate) fn reason(&self) -> Arg {
        match &self.reason {
            Some(reason) => Arg::Str(reason.clone()),
            None => Arg::Comp(Box::new(Component::translate(DEFAULT_REASON))),
        }
    }

    fn read(object: &Map<String, Value>, now: Date) -> Self {
        let date = |name| object.get(name)?.as_str().and_then(Date::parse);
        BanDetails {
            created: date("created").unwrap_or(now),
            source: read_text(object, "source").unwrap_or_else(|| UNKNOWN_SOURCE.to_owned()),
            expires: date("expires"),
            reason: read_text(object, "reason"),
        }
    }

    fn fields(&self, fields: &mut Vec<(&'static str, Value)>) {
        let expires = self
            .expires
            .map_or_else(|| FOREVER.to_owned(), |date| date.to_string());
        fields.push(("created", Value::from(self.created.to_string())));
        fields.push(("source", Value::from(self.source.as_str())));
        fields.push(("expires", Value::from(expires)));
        if let Some(reason) = &self.reason {
            fields.push(("reason", Value::from(reason.as_str())));
        }
    }

    fn refusal(&self, key: &str) -> Component {
        let mut refusal = Component::translate(format!("{key}.reason")).with(self.reason());
        if let Some(expires) = &self.expires {
            refusal.extra.push(
                Component::translate(format!("{key}.expiration"))
                    .with(Arg::Str(expires.sentence())),
            );
        }
        refusal
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ban {
    pub(crate) profile: Profile,
    pub(crate) details: BanDetails,
}

impl ListEntry for Ban {
    fn read(object: &Map<String, Value>, now: Date) -> Option<Self> {
        Some(Ban {
            profile: read_profile(object)?,
            details: BanDetails::read(object, now),
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        let mut fields = self.profile.fields();
        self.details.fields(&mut fields);
        fields
    }

    fn same_key(&self, other: &Self) -> bool {
        self.profile.uuid == other.profile.uuid
    }

    fn expires(&self) -> Option<Date> {
        self.details.expires
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IpBan {
    pub(crate) ip: IpAddr,
    pub(crate) details: BanDetails,
}

impl ListEntry for IpBan {
    fn read(object: &Map<String, Value>, now: Date) -> Option<Self> {
        let ip: IpAddr = object.get("ip")?.as_str()?.trim().parse().ok()?;
        Some(IpBan {
            ip: ip.to_canonical(),
            details: BanDetails::read(object, now),
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        let mut fields = vec![("ip", Value::from(self.ip.to_string()))];
        self.details.fields(&mut fields);
        fields
    }

    fn same_key(&self, other: &Self) -> bool {
        self.ip == other.ip
    }

    fn expires(&self) -> Option<Date> {
        self.details.expires
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpEntry {
    pub(crate) profile: Profile,
    pub(crate) level: u8,
    pub(crate) bypasses_player_limit: bool,
}

impl ListEntry for OpEntry {
    fn read(object: &Map<String, Value>, _now: Date) -> Option<Self> {
        let level = match object.get("level") {
            None => 0,
            Some(level) => level.as_f64()? as i64,
        };
        Some(OpEntry {
            profile: read_profile(object)?,
            level: level.clamp(0, i64::from(MAX_PERMISSION_LEVEL)) as u8,
            bypasses_player_limit: object
                .get("bypassesPlayerLimit")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        let mut fields = self.profile.fields();
        fields.push(("level", Value::from(self.level)));
        fields.push((
            "bypassesPlayerLimit",
            Value::from(self.bypasses_player_limit),
        ));
        fields
    }

    fn same_key(&self, other: &Self) -> bool {
        self.profile.uuid == other.profile.uuid
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedUser {
    profile: Profile,
    expires_on: Date,
}

impl ListEntry for CachedUser {
    fn read(object: &Map<String, Value>, _now: Date) -> Option<Self> {
        Some(CachedUser {
            profile: read_profile(object)?,
            expires_on: Date::parse(object.get("expiresOn")?.as_str()?)?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        let mut fields = self.profile.fields();
        fields.push(("expiresOn", Value::from(self.expires_on.to_string())));
        fields
    }

    fn same_key(&self, other: &Self) -> bool {
        self.profile.uuid == other.profile.uuid
            || self.profile.name.eq_ignore_ascii_case(&other.profile.name)
    }

    fn expires(&self) -> Option<Date> {
        Some(self.expires_on)
    }
}

fn offline_count<'a>(profiles: impl Iterator<Item = &'a Profile>) -> usize {
    profiles.filter(|profile| profile.is_offline()).count()
}

struct Lists {
    ops: ListFile<OpEntry>,
    listed: ListFile<Profile>,
    bans: ListFile<Ban>,
    ip_bans: ListFile<IpBan>,
    users: ListFile<CachedUser>,
}

pub struct AccessLists {
    writer: Mutex<()>,
    lists: Mutex<Lists>,
    users_queued: AtomicBool,
    white_list: AtomicBool,
    enforced: bool,
    verified: bool,
    root: PathBuf,
}

impl AccessLists {
    pub fn load(root: &Path) -> Self {
        let lists = Lists {
            ops: ListFile::load(root.join(OPS_FILE), Layout::Pretty),
            listed: ListFile::load(root.join(WHITELIST_FILE), Layout::Pretty),
            bans: ListFile::load(root.join(BANNED_PLAYERS_FILE), Layout::Pretty),
            ip_bans: ListFile::load(root.join(BANNED_IPS_FILE), Layout::Pretty),
            users: ListFile::load(root.join(USERCACHE_FILE), Layout::Compact),
        };
        info!(
            operateurs = lists.ops.live().count(),
            liste_blanche = lists.listed.live().count(),
            bannis = lists.bans.live().count(),
            adresses_bannies = lists.ip_bans.live().count(),
            "listes d'accès lues"
        );
        AccessLists {
            writer: Mutex::new(()),
            lists: Mutex::new(lists),
            users_queued: AtomicBool::new(false),
            white_list: AtomicBool::new(true),
            enforced: false,
            verified: false,
            root: root.to_owned(),
        }
    }

    pub fn with_white_list(self, active: bool) -> Self {
        self.white_list.store(active, Ordering::Relaxed);
        self
    }

    pub fn with_enforcement(mut self, enforced: bool) -> Self {
        self.enforced = enforced;
        self
    }

    pub fn with_verified_accounts(mut self, verified: bool) -> Self {
        self.verified = verified;
        if verified {
            let lists = self.lists.lock().unwrap();
            let bans = lists.bans.live().map(|ban| &ban.profile);
            for (fichier, entrees) in [
                (
                    OPS_FILE,
                    offline_count(lists.ops.live().map(|op| &op.profile)),
                ),
                (WHITELIST_FILE, offline_count(lists.listed.live())),
                (BANNED_PLAYERS_FILE, offline_count(bans)),
            ] {
                if entrees > 0 {
                    warn!(
                        fichier,
                        entrees,
                        "entrées à UUID hors ligne: sans effet en mode en ligne, à refaire par commande"
                    );
                }
            }
        }
        self
    }

    fn named<'a>(
        &self,
        profiles: impl Iterator<Item = &'a Profile>,
        name: &str,
    ) -> Option<Profile> {
        let mut found: Vec<&Profile> = profiles.filter(|entry| entry.is_named(name)).collect();
        if self.verified {
            found.sort_by_key(|entry| entry.is_offline());
        }
        found.first().map(|&profile| profile.clone())
    }

    pub(crate) fn enforced(&self) -> bool {
        self.enforced
    }

    pub(crate) fn listed_count(&self) -> usize {
        self.lists.lock().unwrap().listed.live().count()
    }

    pub(crate) fn refusal(&self, uuid: u128, op: bool, address: IpAddr) -> Option<Component> {
        let lists = self.lists.lock().unwrap();
        if let Some(ban) = lists.bans.find(|ban| ban.profile.uuid == uuid) {
            return Some(ban.details.refusal(DISCONNECT_BANNED));
        }
        if !self.white_list_allows(&lists, uuid, op) {
            return Some(Component::translate(DISCONNECT_NOT_WHITELISTED));
        }
        let address = address.to_canonical();
        lists
            .ip_bans
            .find(|ban| ban.ip == address)
            .map(|ban| ban.details.refusal(DISCONNECT_BANNED_IP))
    }

    fn white_list_allows(&self, lists: &Lists, uuid: u128, op: bool) -> bool {
        !self.white_list.load(Ordering::Relaxed)
            || op
            || lists.listed.find(|profile| profile.uuid == uuid).is_some()
    }

    pub(crate) fn listed(&self, uuid: u128, op: bool) -> bool {
        self.white_list_allows(&self.lists.lock().unwrap(), uuid, op)
    }

    pub(crate) fn op(&self, uuid: u128) -> Option<OpEntry> {
        let lists = self.lists.lock().unwrap();
        lists.ops.find(|op| op.profile.uuid == uuid).cloned()
    }

    pub(crate) fn op_count(&self) -> usize {
        self.lists.lock().unwrap().ops.live().count()
    }

    pub(crate) fn cached(&self, name: &str) -> Option<Profile> {
        let lists = self.lists.lock().unwrap();
        let user = lists.users.find(|user| {
            user.profile.is_named(name) && !(self.verified && user.profile.is_offline())
        })?;
        Some(user.profile.clone())
    }

    pub(crate) fn op_named(&self, name: &str) -> Option<Profile> {
        let lists = self.lists.lock().unwrap();
        self.named(lists.ops.live().map(|op| &op.profile), name)
    }

    pub(crate) fn ban_named(&self, name: &str) -> Option<Profile> {
        let lists = self.lists.lock().unwrap();
        self.named(lists.bans.live().map(|ban| &ban.profile), name)
    }

    pub(crate) fn listed_named(&self, name: &str) -> Option<Profile> {
        let lists = self.lists.lock().unwrap();
        self.named(lists.listed.live(), name)
    }

    pub(crate) fn listed_profiles(&self) -> Vec<Profile> {
        self.lists.lock().unwrap().listed.live().cloned().collect()
    }

    pub(crate) fn op_profiles(&self) -> Vec<Profile> {
        let lists = self.lists.lock().unwrap();
        lists.ops.live().map(|op| op.profile.clone()).collect()
    }

    pub(crate) fn bans(&self) -> Vec<Ban> {
        self.lists.lock().unwrap().bans.live().cloned().collect()
    }

    pub(crate) fn ip_bans(&self) -> Vec<IpBan> {
        self.lists.lock().unwrap().ip_bans.live().cloned().collect()
    }

    pub(crate) fn ban(&self, ban: Ban) -> bool {
        self.update(|lists| &mut lists.bans, |bans| bans.add(ban))
    }

    pub(crate) fn pardon(&self, uuid: u128) -> bool {
        self.update(
            |lists| &mut lists.bans,
            |bans| bans.remove(|ban| ban.profile.uuid == uuid),
        )
    }

    pub(crate) fn ban_ip(&self, ban: IpBan) -> bool {
        self.update(|lists| &mut lists.ip_bans, |bans| bans.add(ban))
    }

    pub(crate) fn pardon_ip(&self, ip: IpAddr) -> bool {
        self.update(
            |lists| &mut lists.ip_bans,
            |bans| bans.remove(|ban| ban.ip == ip),
        )
    }

    pub(crate) fn list(&self, profile: Profile) -> bool {
        self.update(|lists| &mut lists.listed, |listed| listed.add(profile))
    }

    pub(crate) fn unlist(&self, uuid: u128) -> bool {
        self.update(
            |lists| &mut lists.listed,
            |listed| listed.remove(|profile| profile.uuid == uuid),
        )
    }

    pub(crate) fn reload_white_list(&self) {
        let _writing = self.writer.lock().unwrap();
        self.lists.lock().unwrap().listed.reload();
    }

    pub(crate) fn switch_white_list(&self, active: bool) -> bool {
        let _writing = self.writer.lock().unwrap();
        if self.white_list.swap(active, Ordering::Relaxed) == active {
            return false;
        }
        if let Err(err) = store_white_list(&self.root, active) {
            error!(
                active,
                erreur = %err,
                "white-list non écrit dans {PROPERTIES_FILE}, le changement ne vaut que jusqu'à l'arrêt"
            );
        }
        true
    }

    pub fn add_op(&self, uuid: u128, name: &str, level: u8) -> bool {
        let entry = OpEntry {
            profile: Profile {
                uuid,
                name: name.to_owned(),
            },
            level: level.min(MAX_PERMISSION_LEVEL),
            bypasses_player_limit: false,
        };
        self.update(|lists| &mut lists.ops, |ops| ops.add(entry))
    }

    pub fn remove_op(&self, uuid: u128) -> bool {
        self.update(
            |lists| &mut lists.ops,
            |ops| ops.remove(|op| op.profile.uuid == uuid),
        )
    }

    fn update<E: ListEntry>(
        &self,
        select: fn(&mut Lists) -> &mut ListFile<E>,
        change: impl FnOnce(&mut ListFile<E>) -> bool,
    ) -> bool {
        let _writing = self.writer.lock().unwrap();
        let pending = {
            let mut lists = self.lists.lock().unwrap();
            let list = select(&mut lists);
            if !change(list) {
                return false;
            }
            list.pending_write()
        };
        match pending.write() {
            Ok(()) => select(&mut self.lists.lock().unwrap()).written(),
            Err(err) => error!(
                fichier = %pending.path().display(),
                erreur = %err,
                "liste non écrite, le changement ne vaut que jusqu'à l'arrêt"
            ),
        }
        true
    }

    pub(crate) fn remember(self: &Arc<Self>, uuid: u128, name: &str) {
        let user = CachedUser {
            profile: Profile {
                uuid,
                name: name.to_owned(),
            },
            expires_on: Date::now().next_month(),
        };
        self.lists
            .lock()
            .unwrap()
            .users
            .add_first(user, MAX_CACHED_USERS);
        if self.users_queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let lists = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            lists.update(
                |lists| &mut lists.users,
                |_| {
                    lists.users_queued.store(false, Ordering::Release);
                    true
                },
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    const TESTEUR: u128 = 0xd23bae5a_87b5_33af_b008_ff3dacc1166f;
    const OPS: &str = "[\n  {\n    \"uuid\": \"d23bae5a-87b5-33af-b008-ff3dacc1166f\",\n    \
                       \"name\": \"Testeur\",\n    \"level\": 4,\n    \
                       \"bypassesPlayerLimit\": false\n  }\n]";

    struct Root(PathBuf);

    impl Root {
        fn new() -> Root {
            let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("verdigris-acces-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Root(dir)
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name)).unwrap()
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn op(uuid: u128, name: &str) -> OpEntry {
        OpEntry {
            profile: Profile {
                uuid,
                name: name.to_owned(),
            },
            level: 4,
            bypasses_player_limit: false,
        }
    }

    #[test]
    fn the_operator_file_keeps_the_vanilla_form() {
        let root = Root::new();
        let lists = AccessLists::load(&root.0);
        assert_eq!(lists.op_count(), 0);
        assert!(!root.0.join(OPS_FILE).exists());
        assert!(lists.add_op(TESTEUR, "Testeur", 4));
        assert_eq!(root.read(OPS_FILE), OPS);
        assert!(!lists.add_op(TESTEUR, "Testeur", 4), "déjà opérateur");
        let again = AccessLists::load(&root.0);
        assert_eq!(again.op(TESTEUR), Some(op(TESTEUR, "Testeur")));
        assert!(lists.remove_op(TESTEUR));
        assert!(!lists.remove_op(TESTEUR));
        assert_eq!(root.read(OPS_FILE), "[]");
    }

    #[test]
    fn verified_accounts_come_before_offline_entries() {
        let root = Root::new();
        let lists = AccessLists::load(&root.0);
        let offline = offline_uuid("Testeur");
        for uuid in [offline, 7] {
            lists.add_op(uuid, "Testeur", 4);
            lists.list(op(uuid, "Testeur").profile);
            lists.ban(Ban {
                profile: op(uuid, "Testeur").profile,
                details: BanDetails::new("Server", None),
            });
        }
        let named = |lists: &AccessLists| {
            [
                lists.op_named("testeur"),
                lists.listed_named("testeur"),
                lists.ban_named("testeur"),
            ]
            .map(|found| found.unwrap().uuid)
        };
        let lists = lists.with_verified_accounts(true);
        assert_eq!(named(&lists), [7; 3]);
        lists.remove_op(7);
        assert_eq!(lists.op_named("Testeur").unwrap().uuid, offline);
    }

    #[test]
    fn an_offline_cache_entry_does_not_answer_for_a_verified_account() {
        let root = Root::new();
        let cache = |uuid| {
            format!(
                "[{{\"uuid\": \"{}\", \"name\": \"Testeur\", \"expiresOn\": \
                 \"2999-01-01 00:00:00 +0000\"}}]",
                uuid_value(uuid).as_str().unwrap()
            )
        };
        let found = |verified| {
            let lists = AccessLists::load(&root.0).with_verified_accounts(verified);
            lists.cached("testeur").map(|profile| profile.uuid)
        };
        let offline = offline_uuid("Testeur");
        root.write(USERCACHE_FILE, &cache(offline));
        assert_eq!((found(false), found(true)), (Some(offline), None));
        root.write(USERCACHE_FILE, &cache(7));
        assert_eq!((found(false), found(true)), (Some(7), Some(7)));
    }

    #[test]
    fn odd_operator_entries_are_ignored_or_bounded() {
        let root = Root::new();
        let mut entries = String::new();
        for (index, rest) in [
            "\"name\": \"A\", \"level\": 9, \"bypassesPlayerLimit\": true",
            "\"name\": \"B\"",
            "\"name\": \"C\", \"level\": -3",
            "\"name\": \"D\", \"level\": \"4\"",
            "\"name\": \"\", \"level\": 4",
        ]
        .iter()
        .enumerate()
        {
            entries += &format!(
                "{{\"uuid\": \"{}\", {rest}}},",
                uuid_value(index as u128).as_str().unwrap()
            );
        }
        let text = format!(
            "\u{feff}[{entries}{{\"name\": \"X\"}}, 3, {{\"uuid\": \"zz\", \"name\": \"Y\"}}]"
        );
        root.write(OPS_FILE, &text);
        let lists = AccessLists::load(&root.0);
        let level = |uuid| lists.op(uuid).map(|op| op.level);
        assert_eq!(
            [0, 1, 2, 3, 4].map(level),
            [Some(4), Some(0), Some(0), None, None]
        );
        assert!(lists.op(0).unwrap().bypasses_player_limit);
        assert_eq!(lists.op_count(), 3);

        assert!(lists.add_op(TESTEUR, "Testeur", 4));
        assert_eq!(root.read("ops.json.rejete"), text, "original conservé");
        assert!(lists.add_op(7, "Autre", 4));
        assert!(!root.0.join("ops.json.rejete.1").exists(), "copié une fois");
    }

    #[test]
    fn an_unreadable_file_is_kept_until_and_after_the_first_change() {
        for text in ["{", "{\"uuid\": 1}", "pas du json"] {
            let root = Root::new();
            root.write(OPS_FILE, text);
            let lists = AccessLists::load(&root.0);
            assert_eq!(lists.op_count(), 0);
            assert_eq!(root.read(OPS_FILE), text);
            assert!(lists.add_op(TESTEUR, "Testeur", 4));
            assert_eq!(root.read(OPS_FILE), OPS);
            assert_eq!(root.read("ops.json.rejete"), text);
        }
    }

    #[test]
    fn switching_the_white_list_rewrites_only_its_key() {
        let root = Root::new();
        root.write(
            PROPERTIES_FILE,
            "# note\nmotd=Bonjour\nwhite-list=false\ninconnue=1\n",
        );
        let lists = AccessLists::load(&root.0).with_white_list(false);
        assert!(!lists.switch_white_list(false), "déjà inactive");
        assert!(lists.listed(TESTEUR, false));
        assert!(lists.switch_white_list(true));
        assert!(!lists.listed(TESTEUR, false) && lists.listed(TESTEUR, true));
        assert_eq!(
            root.read(PROPERTIES_FILE),
            "# note\nmotd=Bonjour\nwhite-list=true\ninconnue=1\n"
        );
        fs::remove_file(root.0.join(PROPERTIES_FILE)).unwrap();
        fs::create_dir_all(root.0.join(PROPERTIES_FILE)).unwrap();
        assert!(lists.switch_white_list(false));
        assert!(lists.listed(TESTEUR, false), "vaut en mémoire");
    }

    #[test]
    fn a_file_that_cannot_be_written_keeps_the_change_in_memory() {
        let root = Root::new();
        fs::create_dir_all(root.0.join(OPS_FILE)).unwrap();
        let lists = AccessLists::load(&root.0);
        assert!(lists.add_op(TESTEUR, "Testeur", 4));
        assert_eq!(lists.op_count(), 1);
        assert!(root.0.join(OPS_FILE).is_dir());
    }

    #[tokio::test]
    async fn the_user_cache_is_compact_recent_first_and_forgets_after_a_month() {
        let root = Root::new();
        root.write(
            USERCACHE_FILE,
            "[{\"uuid\":\"00000000-0000-0000-0000-000000000001\",\"name\":\"Vieux\",\
             \"expiresOn\":\"2020-01-01 00:00:00 +0100\"},\
             {\"uuid\":\"00000000-0000-0000-0000-000000000002\",\"name\":\"Garde\",\
             \"expiresOn\":\"2999-01-01 00:00:00 +0100\"}]",
        );
        let lists = Arc::new(AccessLists::load(&root.0));
        lists.remember(TESTEUR, "Testeur");
        lists.remember(5, "Verdi");
        let expected = |text: &str| {
            text.starts_with(
                "[{\"uuid\":\"00000000-0000-0000-0000-000000000005\",\"name\":\"Verdi\"",
            ) && text.contains("},{\"uuid\":\"d23bae5a-87b5-33af-b008-ff3dacc1166f\"")
                && text
                    .ends_with("\"name\":\"Garde\",\"expiresOn\":\"2999-01-01 00:00:00 +0100\"}]")
                && !text.contains("Vieux")
        };
        for _ in 0..200 {
            if expected(&root.read(USERCACHE_FILE)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let text = root.read(USERCACHE_FILE);
        assert!(expected(&text), "{text}");
        let first: Value = serde_json::from_str(&text).unwrap();
        let expires = Date::parse(first[0]["expiresOn"].as_str().unwrap()).unwrap();
        let days = (expires.epoch - Date::now().epoch) / 86_400;
        assert!((27..=31).contains(&days), "{days} jours");
    }
}
