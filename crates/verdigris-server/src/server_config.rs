use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tracing::{info, warn};
use verdigris_protocol::GameMode;

use crate::chunk_view::{
    DEFAULT_SIMULATION_DISTANCE, DEFAULT_VIEW_DISTANCE, simulation_within_bounds,
    view_within_bounds,
};
use crate::difficulty::{DIFFICULTY_ENV, Difficulty};
use crate::gate::PENDING_PER_ADDRESS;
use crate::generator::{
    DEFAULT_SEED, GENERATOR_ENV, GeneratorKind, SEED_ENV, parse_generator_kind, parse_seed,
};
use crate::login::LOGIN_BUDGET;
use crate::player::{GAMEMODE_ENV, OPS_ENV};
use crate::properties::Properties;
use crate::storage::{DEFAULT_WORLD_DIR, WORLD_ENV, replace_file};

pub const PROPERTIES_FILE: &str = "server.properties";
pub const WHITELIST_FILE: &str = "whitelist.json";
pub const OPS_FILE: &str = "ops.json";
pub const VANILLA_MOTD: &str = "A Minecraft Server";
pub const SESSION_SERVER_URL: &str = "https://sessionserver.mojang.com";
pub const PROFILE_SERVER_URL: &str = "https://api.mojang.com";

const KEY_WHITE_LIST: &str = "white-list";
const KEY_RCON_PASSWORD: &str = "rcon.password";
const LEVEL_TYPE_NORMAL: &str = "minecraft:normal";
const LEVEL_TYPE_FLAT: &str = "minecraft:flat";
const ALL_INTERFACES: &str = "0.0.0.0";
const MAX_OP_LEVEL: i32 = 4;

const DEFAULTS: [(&str, &str); 27] = [
    ("broadcast-rcon-to-ops", "true"),
    ("difficulty", "normal"),
    ("enable-rcon", "false"),
    ("enforce-secure-profile", "true"),
    ("enforce-whitelist", "false"),
    ("force-gamemode", "false"),
    ("gamemode", "survival"),
    ("level-name", DEFAULT_WORLD_DIR),
    ("level-seed", ""),
    ("level-type", LEVEL_TYPE_NORMAL),
    ("max-players", "20"),
    ("motd", VANILLA_MOTD),
    ("network-compression-threshold", "256"),
    ("online-mode", "true"),
    ("op-permission-level", "4"),
    ("prevent-proxy-connections", "false"),
    ("profile-server-url", ""),
    (KEY_RCON_PASSWORD, ""),
    ("rcon.port", "25575"),
    ("server-ip", ""),
    ("server-port", "25565"),
    ("session-server-url", ""),
    ("simulation-distance", "10"),
    ("verdigris-encrypt-offline", "false"),
    ("verdigris-pending-per-address", "32"),
    ("view-distance", "10"),
    (KEY_WHITE_LIST, "true"),
];

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(mask(&self.0))
    }
}

fn mask(value: &str) -> &'static str {
    if value.is_empty() {
        "(vide)"
    } else {
        "(masqué)"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Environment,
    File,
    Default,
}

impl Origin {
    fn label(self) -> &'static str {
        match self {
            Origin::Environment => "environnement",
            Origin::File => "fichier",
            Origin::Default => "défaut",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Effective {
    key: &'static str,
    value: String,
    origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub root: PathBuf,
    pub server_ip: String,
    pub server_port: u16,
    pub motd: String,
    pub max_players: i32,
    pub online_mode: bool,
    pub prevent_proxy_connections: bool,
    pub enforce_secure_profile: bool,
    pub white_list: bool,
    pub enforce_whitelist: bool,
    pub op_permission_level: u8,
    pub network_compression_threshold: i32,
    pub world_dir: PathBuf,
    pub seed: i64,
    pub generator: GeneratorKind,
    pub gamemode: GameMode,
    pub force_gamemode: bool,
    pub difficulty: Difficulty,
    pub enable_rcon: bool,
    pub rcon_port: u16,
    pub rcon_password: Secret,
    pub broadcast_rcon_to_ops: bool,
    pub session_server_url: String,
    pub profile_server_url: String,
    pub encrypt_offline: bool,
    pub login_budget: Duration,
    pub pending_per_address: usize,
    pub view_distance: i32,
    pub simulation_distance: i32,
}

struct Resolved {
    config: ServerConfig,
    properties: Properties,
    effective: Vec<Effective>,
    warnings: Vec<String>,
}

type Environment<'a> = &'a dyn Fn(&str) -> Option<OsString>;

struct Resolver<'a> {
    properties: Properties,
    env: Environment<'a>,
    effective: Vec<Effective>,
    warnings: Vec<String>,
}

fn default_of(key: &str) -> &'static str {
    DEFAULTS
        .iter()
        .find(|(name, _)| *name == key)
        .map_or("", |&(_, value)| value)
}

fn parse_switch(value: &str) -> Option<bool> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn parse_mode(value: &str) -> Option<GameMode> {
    let value = value.trim();
    GameMode::parse(value).or_else(|| value.parse::<i32>().ok().and_then(GameMode::from_game_type))
}

fn parse_difficulty(value: &str) -> Option<Difficulty> {
    let value = value.trim();
    Difficulty::parse(value).or_else(|| value.parse::<i32>().ok().and_then(Difficulty::from_id))
}

fn seed_of_text(value: &str) -> i64 {
    let value = value.trim();
    if value.is_empty() {
        return DEFAULT_SEED;
    }
    value.parse::<i64>().unwrap_or_else(|_| {
        let hash = value.encode_utf16().fold(0i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        });
        i64::from(hash)
    })
}

fn generator_of_level_type(value: &str) -> Option<GeneratorKind> {
    match value.trim() {
        LEVEL_TYPE_NORMAL | "normal" => Some(GeneratorKind::Noise),
        LEVEL_TYPE_FLAT | "flat" => Some(GeneratorKind::Flat),
        _ => None,
    }
}

fn level_type_of(generator: GeneratorKind) -> &'static str {
    match generator {
        GeneratorKind::Noise => LEVEL_TYPE_NORMAL,
        GeneratorKind::Flat => LEVEL_TYPE_FLAT,
    }
}

impl Resolver<'_> {
    fn raw(&self, key: &str) -> (String, Origin) {
        match self.properties.get(key) {
            Some(value) => (value.to_owned(), Origin::File),
            None => (default_of(key).to_owned(), Origin::Default),
        }
    }

    fn record(&mut self, key: &'static str, value: impl Into<String>, origin: Origin) {
        self.effective.push(Effective {
            key,
            value: value.into(),
            origin,
        });
    }

    fn text(&mut self, key: &'static str) -> String {
        let (value, origin) = self.raw(key);
        self.record(key, value.clone(), origin);
        value
    }

    fn parsed<T: ToString>(
        &mut self,
        key: &'static str,
        parse: impl Fn(&str) -> Option<T>,
        fallback: T,
    ) -> T {
        let (raw, origin) = self.raw(key);
        let (value, origin) = match parse(&raw) {
            Some(value) => (value, origin),
            None => {
                self.warnings.push(format!(
                    "{key}={raw:?} illisible, repli sur {}",
                    fallback.to_string()
                ));
                (fallback, Origin::Default)
            }
        };
        self.record(key, value.to_string(), origin);
        value
    }

    fn switch(&mut self, key: &'static str) -> bool {
        let fallback = default_of(key) == "true";
        self.parsed(key, parse_switch, fallback)
    }

    fn port(&mut self, key: &'static str, fallback: u16) -> u16 {
        self.parsed(key, |raw| raw.trim().parse::<u16>().ok(), fallback)
    }

    fn url(&mut self, key: &'static str, fallback: &str) -> String {
        let (raw, origin) = self.raw(key);
        let trimmed = raw.trim().trim_end_matches('/');
        let (value, origin) = if trimmed.is_empty() {
            (fallback.to_owned(), Origin::Default)
        } else {
            (trimmed.to_owned(), origin)
        };
        let shown = if value.contains('@') {
            "(masqué)"
        } else {
            &value
        };
        self.record(key, shown, origin);
        value
    }

    fn unicode_env(&self, name: &str) -> Result<Option<String>, String> {
        match (self.env)(name) {
            None => Ok(None),
            Some(value) => value
                .into_string()
                .map(Some)
                .map_err(|_| format!("{name} contient une valeur non UTF-8")),
        }
    }

    fn overridable<T: ToString>(
        &mut self,
        key: &'static str,
        env: &str,
        parse: impl Fn(&str) -> Option<T>,
        fallback: T,
    ) -> T {
        if let Some(raw) = (self.env)(env) {
            let raw = raw.to_string_lossy().into_owned();
            if let Some(value) = parse(&raw) {
                self.record(key, value.to_string(), Origin::Environment);
                return value;
            }
            self.warnings.push(format!(
                "{env}={raw:?} inconnu, repli sur {PROPERTIES_FILE}"
            ));
        }
        self.parsed(key, parse, fallback)
    }

    fn world_dir(&mut self, root: &Path) -> PathBuf {
        if let Some(dir) = (self.env)(WORLD_ENV) {
            let dir = PathBuf::from(dir);
            self.record("level-name", dir.display().to_string(), Origin::Environment);
            return root.join(dir);
        }
        let name = self.parsed(
            "level-name",
            |raw| {
                let name = raw.trim();
                (!name.is_empty()).then(|| name.to_owned())
            },
            DEFAULT_WORLD_DIR.to_owned(),
        );
        root.join(name)
    }

    fn seed(&mut self) -> Result<i64, String> {
        if let Some(raw) = self.unicode_env(SEED_ENV)? {
            let seed = parse_seed(&raw)?;
            self.record("level-seed", seed.to_string(), Origin::Environment);
            return Ok(seed);
        }
        let (raw, origin) = self.raw("level-seed");
        let seed = seed_of_text(&raw);
        let origin = if raw.trim().is_empty() {
            Origin::Default
        } else {
            origin
        };
        self.record("level-seed", seed.to_string(), origin);
        Ok(seed)
    }

    fn generator(&mut self) -> Result<GeneratorKind, String> {
        if let Some(raw) = self.unicode_env(GENERATOR_ENV)? {
            let kind = parse_generator_kind(&raw)?;
            self.record("level-type", level_type_of(kind), Origin::Environment);
            return Ok(kind);
        }
        let (raw, origin) = self.raw("level-type");
        let kind = generator_of_level_type(&raw).ok_or_else(|| {
            format!(
                "level-type invalide: {raw:?} (attendu {LEVEL_TYPE_NORMAL:?} ou {LEVEL_TYPE_FLAT:?})"
            )
        })?;
        self.record("level-type", level_type_of(kind), origin);
        Ok(kind)
    }
}

fn resolve(root: &Path, text: Option<&str>, env: Environment<'_>) -> Result<Resolved, String> {
    let mut resolver = Resolver {
        properties: text.map(Properties::parse).unwrap_or_default(),
        env,
        effective: Vec::with_capacity(DEFAULTS.len()),
        warnings: Vec::new(),
    };
    let config = ServerConfig {
        root: root.to_owned(),
        server_ip: resolver.text("server-ip").trim().to_owned(),
        server_port: resolver.port("server-port", 25565),
        motd: resolver.text("motd"),
        max_players: resolver.parsed(
            "max-players",
            |raw| raw.trim().parse::<i32>().ok().filter(|&count| count >= 0),
            20,
        ),
        online_mode: resolver.switch("online-mode"),
        prevent_proxy_connections: resolver.switch("prevent-proxy-connections"),
        enforce_secure_profile: resolver.switch("enforce-secure-profile"),
        white_list: resolver.switch(KEY_WHITE_LIST),
        enforce_whitelist: resolver.switch("enforce-whitelist"),
        op_permission_level: resolver.parsed(
            "op-permission-level",
            |raw| {
                let level = raw.trim().parse::<i32>().ok()?;
                u8::try_from(level.clamp(0, MAX_OP_LEVEL)).ok()
            },
            4,
        ),
        network_compression_threshold: resolver.parsed(
            "network-compression-threshold",
            |raw| raw.trim().parse::<i32>().ok(),
            256,
        ),
        world_dir: resolver.world_dir(root),
        seed: resolver.seed()?,
        generator: resolver.generator()?,
        force_gamemode: resolver.switch("force-gamemode"),
        gamemode: resolver.overridable("gamemode", GAMEMODE_ENV, parse_mode, GameMode::Survival),
        difficulty: resolver.overridable(
            "difficulty",
            DIFFICULTY_ENV,
            parse_difficulty,
            Difficulty::default(),
        ),
        enable_rcon: resolver.switch("enable-rcon"),
        rcon_port: resolver.port("rcon.port", 25575),
        rcon_password: {
            let (password, origin) = resolver.raw(KEY_RCON_PASSWORD);
            resolver.record(KEY_RCON_PASSWORD, mask(&password), origin);
            Secret(password)
        },
        broadcast_rcon_to_ops: resolver.switch("broadcast-rcon-to-ops"),
        session_server_url: resolver.url("session-server-url", SESSION_SERVER_URL),
        profile_server_url: resolver.url("profile-server-url", PROFILE_SERVER_URL),
        encrypt_offline: resolver.switch("verdigris-encrypt-offline"),
        login_budget: LOGIN_BUDGET,
        pending_per_address: resolver.parsed(
            "verdigris-pending-per-address",
            |raw| raw.trim().parse::<usize>().ok(),
            PENDING_PER_ADDRESS,
        ),
        view_distance: resolver.parsed(
            "view-distance",
            |raw| raw.trim().parse::<i32>().ok().map(view_within_bounds),
            DEFAULT_VIEW_DISTANCE,
        ),
        simulation_distance: resolver.parsed(
            "simulation-distance",
            |raw| raw.trim().parse::<i32>().ok().map(simulation_within_bounds),
            DEFAULT_SIMULATION_DISTANCE,
        ),
    };
    Ok(Resolved {
        config,
        properties: resolver.properties,
        effective: resolver.effective,
        warnings: resolver.warnings,
    })
}

fn complete(properties: &mut Properties) -> bool {
    let mut added = false;
    for (key, value) in DEFAULTS {
        if properties.get(key).is_none() {
            properties.set(key, value);
            added = true;
        }
    }
    added
}

fn decode_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|err| err.into_bytes().iter().copied().map(char::from).collect())
}

pub(crate) fn read_properties(path: &Path) -> io::Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(decode_text(bytes))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(io::Error::new(
            err.kind(),
            format!("{} illisible: {err}", path.display()),
        )),
    }
}

pub(crate) fn store_white_list(root: &Path, active: bool) -> io::Result<()> {
    let path = root.join(PROPERTIES_FILE);
    let mut properties = Properties::parse(&read_properties(&path)?.unwrap_or_default());
    properties.set(KEY_WHITE_LIST, if active { "true" } else { "false" });
    replace_file(&path, properties.render().as_bytes())
}

impl ServerConfig {
    pub fn load(root: &Path) -> io::Result<Self> {
        ServerConfig::load_with(root, &|name| std::env::var_os(name))
    }

    fn load_with(root: &Path, env: Environment<'_>) -> io::Result<Self> {
        let path = root.join(PROPERTIES_FILE);
        let text = read_properties(&path)?;
        let Resolved {
            config,
            mut properties,
            effective,
            warnings,
        } = resolve(root, text.as_deref(), env).map_err(io::Error::other)?;

        if text.is_none() {
            properties.push_comment("Minecraft server properties");
        }
        if complete(&mut properties) {
            match replace_file(&path, properties.render().as_bytes()) {
                Ok(()) if text.is_none() => info!(chemin = %path.display(), "configuration créée"),
                Ok(()) => info!(chemin = %path.display(), "configuration complétée"),
                Err(err) => {
                    warn!(chemin = %path.display(), erreur = %err, "configuration non écrite")
                }
            }
        }
        for warning in &warnings {
            warn!("{PROPERTIES_FILE}: {warning}");
        }
        for entry in &effective {
            info!(
                cle = entry.key,
                valeur = %entry.value,
                source = entry.origin.label(),
                "configuration"
            );
        }
        for warning in config.identity_warnings() {
            warn!("{warning}");
        }
        Ok(config)
    }

    fn identity_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.online_mode {
            if self.encrypt_offline {
                warnings.push(
                    "verdigris-encrypt-offline est sans effet: online-mode=true chiffre déjà"
                        .to_owned(),
                );
            }
        } else {
            warnings.push(
                "ATTENTION, online-mode=false: aucun compte n'est vérifié, n'importe qui peut \
                 entrer sous le pseudo d'un joueur autorisé ou d'un opérateur. Mettez \
                 online-mode=true avant d'ouvrir ce serveur au-delà d'un réseau de confiance"
                    .to_owned(),
            );
        }
        if self.enforce_secure_profile {
            warnings.push(
                "enforce-secure-profile=true n'est pas pris en charge, traité comme false"
                    .to_owned(),
            );
        }
        warnings
    }

    pub fn bind_address(&self) -> String {
        self.address(self.server_port)
    }

    pub(crate) fn rcon_address(&self) -> String {
        self.address(self.rcon_port)
    }

    fn address(&self, port: u16) -> String {
        let host = if self.server_ip.is_empty() {
            ALL_INTERFACES
        } else {
            &self.server_ip
        };
        if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        }
    }
}

pub(crate) fn announce_whitelist(config: &ServerConfig, entries: usize, ops: usize) {
    if !config.white_list {
        info!("liste blanche inactive");
        return;
    }
    info!(entrees = entries, "liste blanche active");
    let known_op = std::env::var(OPS_ENV).is_ok_and(|raw| !raw.trim().is_empty()) || ops > 0;
    if entries == 0 && !known_op {
        warn!(
            "liste blanche active et vide, aucun opérateur connu: aucun joueur ne pourra entrer \
             ({OPS_ENV}, {OPS_FILE} ou {WHITELIST_FILE} donnent l'accès, white-list=false l'ouvre à tous)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "verdigris-config-{}-{tag}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn resolved(text: &str) -> Resolved {
        resolve(Path::new("base"), Some(text), &no_env).unwrap()
    }

    fn origin_of(resolved: &Resolved, key: &str) -> Origin {
        resolved
            .effective
            .iter()
            .find(|entry| entry.key == key)
            .unwrap()
            .origin
    }

    #[test]
    fn missing_file_is_created_with_the_documented_defaults() {
        let root = temp_root("neuf");
        let config = ServerConfig::load_with(&root, &no_env).unwrap();
        let text = fs::read_to_string(root.join(PROPERTIES_FILE)).unwrap();
        for line in [
            "server-port=25565",
            "max-players=20",
            "online-mode=true",
            "white-list=true",
            "gamemode=survival",
            "difficulty=normal",
            "level-name=world",
            "level-type=minecraft\\:normal",
            "enable-rcon=false",
            "view-distance=10",
            "simulation-distance=10",
        ] {
            assert!(text.lines().any(|found| found == line), "{line} attendu");
        }
        assert!(config.white_list);
        assert_eq!(config.gamemode, GameMode::Survival);
        assert_eq!(config.difficulty, Difficulty::Normal);
        assert_eq!(config.world_dir, root.join("world"));
        assert_eq!(config.seed, DEFAULT_SEED);
        assert_eq!(config.generator, GeneratorKind::Noise);
        assert_eq!(config.bind_address(), "0.0.0.0:25565");
        assert!(!config.enable_rcon);
        assert_eq!((config.view_distance, config.simulation_distance), (10, 10));
        assert_eq!(config.session_server_url, SESSION_SERVER_URL);
    }

    #[test]
    fn existing_file_keeps_unknown_keys_and_comments() {
        let root = temp_root("inconnues");
        let path = root.join(PROPERTIES_FILE);
        fs::write(&path, "# mon serveur\nfoo=bar\nmax-players=3\n").unwrap();
        let config = ServerConfig::load_with(&root, &no_env).unwrap();
        assert_eq!(config.max_players, 3);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mon serveur\nfoo=bar\nmax-players=3\n"));
        assert!(text.contains("\nwhite-list=true\n"));

        ServerConfig::load_with(&root, &no_env).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn whitelist_stays_active_unless_explicitly_disabled() {
        assert!(resolved("").config.white_list);
        assert!(!resolved("white-list=false").config.white_list);
        assert!(!resolved("white-list=FALSE").config.white_list);
        let typo = resolved("white-list=flase");
        assert!(typo.config.white_list);
        assert_eq!(typo.warnings.len(), 1);
    }

    #[test]
    fn accounts_are_verified_unless_explicitly_disabled() {
        for text in ["", "online-mode=", "online-mode=flase", "online-mode=0"] {
            assert!(resolved(text).config.online_mode, "{text}");
        }
        let open = resolved("online-mode=false\nenforce-secure-profile=false").config;
        assert!(!open.online_mode);
        let warnings = open.identity_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("online-mode=false: aucun compte n'est vérifié"));
        let closed = resolved("enforce-secure-profile=false").config;
        assert!(closed.identity_warnings().is_empty());
    }

    #[test]
    fn unreadable_values_fall_back_with_a_warning() {
        let out = resolved("max-players=abc\nserver-port=99999\ngamemode=dieu\nenable-rcon=oui");
        assert_eq!(out.config.max_players, 20);
        assert_eq!(out.config.server_port, 25565);
        assert_eq!(out.config.gamemode, GameMode::Survival);
        assert!(!out.config.enable_rcon);
        assert_eq!(out.warnings.len(), 4);
        assert_eq!(origin_of(&out, "max-players"), Origin::Default);
    }

    #[test]
    fn values_are_read_from_the_file() {
        let out = resolved(
            "motd=Bonjour\nlevel-type=minecraft\\:flat\nlevel-name=monde2\nserver-port=25570\n\
             gamemode=creative\nop-permission-level=9\nserver-ip=\\:\\:1\nlevel-seed=42\n",
        );
        assert_eq!(out.config.motd, "Bonjour");
        assert_eq!(out.config.generator, GeneratorKind::Flat);
        assert_eq!(out.config.world_dir, Path::new("base").join("monde2"));
        assert_eq!(out.config.gamemode, GameMode::Creative);
        assert!(!out.config.force_gamemode);
        assert!(resolved("force-gamemode=true").config.force_gamemode);
        assert_eq!(out.config.op_permission_level, 4);
        assert_eq!(out.config.bind_address(), "[::1]:25570");
        assert_eq!(out.config.seed, 42);
        assert_eq!(origin_of(&out, "motd"), Origin::File);
        assert_eq!(origin_of(&out, "online-mode"), Origin::Default);
        assert!(out.warnings.is_empty());
    }

    #[test]
    fn distances_stay_within_the_official_bounds() {
        for (text, view, simulation) in [
            ("7", 7, 7),
            ("2", 2, 2),
            ("1", 2, 1),
            ("0", 2, 0),
            ("-5", 2, -2),
            ("32", 32, 32),
            ("33", 32, 32),
            ("1000", 32, 32),
            ("abc", 10, 10),
            ("", 10, 10),
        ] {
            let out = resolved(&format!(
                "view-distance={text}\nsimulation-distance={text}\n"
            ));
            let found = (out.config.view_distance, out.config.simulation_distance);
            assert_eq!(found, (view, simulation), "distances {text:?}");
        }
    }

    #[test]
    fn unknown_level_type_refuses_to_start() {
        let refused = resolve(Path::new(""), Some("level-type=amplified"), &no_env);
        assert!(refused.is_err());
    }

    #[test]
    fn environment_wins_over_the_file() {
        let vars: HashMap<&str, &str> = HashMap::from([
            (GAMEMODE_ENV, "adventure"),
            (WORLD_ENV, "ailleurs"),
            (SEED_ENV, "7"),
            (GENERATOR_ENV, "flat"),
        ]);
        let env = |name: &str| vars.get(name).map(OsString::from);
        let text = "gamemode=creative\nlevel-name=monde2\nlevel-seed=9\nlevel-type=normal\n";
        let out = resolve(Path::new("base"), Some(text), &env).unwrap();
        assert_eq!(out.config.gamemode, GameMode::Adventure);
        assert_eq!(out.config.world_dir, Path::new("base").join("ailleurs"));
        assert_eq!(out.config.seed, 7);
        assert_eq!(out.config.generator, GeneratorKind::Flat);
        assert_eq!(origin_of(&out, "gamemode"), Origin::Environment);

        let broken = |name: &str| (name == SEED_ENV).then(|| OsString::from("abc"));
        assert!(resolve(Path::new(""), Some(""), &broken).is_err());
        let unknown = |name: &str| (name == GAMEMODE_ENV).then(|| OsString::from("xxx"));
        let out = resolve(Path::new(""), Some("gamemode=creative"), &unknown).unwrap();
        assert_eq!(out.config.gamemode, GameMode::Creative);
        assert_eq!(out.warnings.len(), 1);
    }

    #[test]
    fn difficulty_comes_from_the_file_unless_the_environment_says_otherwise() {
        for (text, expected) in [
            ("difficulty=hard", Difficulty::Hard),
            ("difficulty=0", Difficulty::Peaceful),
        ] {
            let out = resolved(text);
            assert_eq!(out.config.difficulty, expected);
            assert_eq!(origin_of(&out, "difficulty"), Origin::File);
        }
        let out = resolved("difficulty=extreme");
        assert_eq!(out.config.difficulty, Difficulty::Normal);
        assert_eq!(out.warnings.len(), 1);

        let env = |name: &str| (name == DIFFICULTY_ENV).then(|| OsString::from("easy"));
        let out = resolve(Path::new(""), Some("difficulty=hard"), &env).unwrap();
        assert_eq!(out.config.difficulty, Difficulty::Easy);
        assert_eq!(origin_of(&out, "difficulty"), Origin::Environment);
    }

    #[test]
    fn credentials_of_a_service_address_are_not_displayed() {
        let out = resolved("session-server-url=https://nom:tres-secret@exemple.test\n");
        assert!(
            out.effective
                .iter()
                .all(|entry| !entry.value.contains("tres-secret"))
        );
    }

    #[test]
    fn textual_seed_uses_the_java_string_hash() {
        assert_eq!(seed_of_text(""), DEFAULT_SEED);
        assert_eq!(seed_of_text("-12"), -12);
        assert_eq!(seed_of_text("hello"), 99_162_322);
        assert_eq!(seed_of_text("Verdigris 26.3"), 622_388_908);
    }

    #[test]
    fn password_never_reaches_the_journal() {
        let out = resolved("rcon.password=tres-secret\n");
        assert_eq!(out.config.rcon_password.expose(), "tres-secret");
        assert!(!format!("{:?}", out.config).contains("tres-secret"));
        assert!(
            out.effective
                .iter()
                .all(|entry| !entry.value.contains("tres-secret"))
        );
    }

    #[test]
    fn latin_one_file_is_still_read() {
        let root = temp_root("latin");
        fs::write(root.join(PROPERTIES_FILE), b"motd=caf\xE9\n").unwrap();
        let config = ServerConfig::load_with(&root, &no_env).unwrap();
        assert_eq!(config.motd, "café");
    }
}
