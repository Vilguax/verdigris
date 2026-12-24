use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

use tracing::warn;
use verdigris_protocol::nbtfile::{Compound, Tag};

use crate::ledger::Ledger;

const FILE: &str = "data/minecraft/game_rules.dat";
const NAMESPACE: &str = "minecraft:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Flag,
    Whole { least: i32, most: i32 },
}

struct Entry {
    name: &'static str,
    kind: Kind,
    start: i32,
}

const fn flag(name: &'static str, start: bool) -> Entry {
    Entry {
        name,
        kind: Kind::Flag,
        start: start as i32,
    }
}

const fn whole(name: &'static str, start: i32, least: i32, most: i32) -> Entry {
    Entry {
        name,
        kind: Kind::Whole { least, most },
        start,
    }
}

macro_rules! rules {
    ($($rule:ident: $entry:expr;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Rule {
            $($rule,)+
        }

        const RULES: &[Rule] = &[$(Rule::$rule,)+];
        const ENTRIES: &[Entry] = &[$($entry,)+];
    };
}

rules! {
    AdvanceTime: flag("advance_time", true);
    AdvanceWeather: flag("advance_weather", true);
    AllowEnteringNetherUsingPortals: flag("allow_entering_nether_using_portals", true);
    BlockDrops: flag("block_drops", true);
    BlockExplosionDropDecay: flag("block_explosion_drop_decay", true);
    CommandBlockOutput: flag("command_block_output", true);
    CommandBlocksWork: flag("command_blocks_work", true);
    DrowningDamage: flag("drowning_damage", true);
    ElytraMovementCheck: flag("elytra_movement_check", true);
    EnderPearlsVanishOnDeath: flag("ender_pearls_vanish_on_death", true);
    EntityDrops: flag("entity_drops", true);
    FallDamage: flag("fall_damage", true);
    FireDamage: flag("fire_damage", true);
    FireSpreadRadiusAroundPlayer: whole("fire_spread_radius_around_player", 128, -1, i32::MAX);
    ForgiveDeadPlayers: flag("forgive_dead_players", true);
    FreezeDamage: flag("freeze_damage", true);
    GlobalSoundEvents: flag("global_sound_events", true);
    ImmediateRespawn: flag("immediate_respawn", false);
    KeepInventory: flag("keep_inventory", false);
    LavaSourceConversion: flag("lava_source_conversion", false);
    LimitedCrafting: flag("limited_crafting", false);
    LocatorBar: flag("locator_bar", true);
    LogAdminCommands: flag("log_admin_commands", true);
    MaxBlockModifications: whole("max_block_modifications", 32_768, 1, i32::MAX);
    MaxCommandForks: whole("max_command_forks", 65_536, 0, i32::MAX);
    MaxCommandSequenceLength: whole("max_command_sequence_length", 65_536, 0, i32::MAX);
    MaxEntityCramming: whole("max_entity_cramming", 24, 0, i32::MAX);
    MaxSnowAccumulationHeight: whole("max_snow_accumulation_height", 1, 0, 8);
    MobDrops: flag("mob_drops", true);
    MobExplosionDropDecay: flag("mob_explosion_drop_decay", true);
    MobGriefing: flag("mob_griefing", true);
    NaturalHealthRegeneration: flag("natural_health_regeneration", true);
    PlayerMovementCheck: flag("player_movement_check", true);
    PlayersNetherPortalCreativeDelay: whole("players_nether_portal_creative_delay", 0, 0, i32::MAX);
    PlayersNetherPortalDefaultDelay: whole("players_nether_portal_default_delay", 80, 0, i32::MAX);
    PlayersSleepingPercentage: whole("players_sleeping_percentage", 100, 0, i32::MAX);
    ProjectilesCanBreakBlocks: flag("projectiles_can_break_blocks", true);
    Pvp: flag("pvp", true);
    Raids: flag("raids", true);
    RandomTickSpeed: whole("random_tick_speed", 3, 0, i32::MAX);
    ReducedDebugInfo: flag("reduced_debug_info", false);
    RespawnRadius: whole("respawn_radius", 0, 0, i32::MAX);
    SendCommandFeedback: flag("send_command_feedback", true);
    ShowAdvancementMessages: flag("show_advancement_messages", true);
    ShowDeathMessages: flag("show_death_messages", true);
    SpawnMobs: flag("spawn_mobs", true);
    SpawnMonsters: flag("spawn_monsters", true);
    SpawnPatrols: flag("spawn_patrols", true);
    SpawnPhantoms: flag("spawn_phantoms", true);
    SpawnWanderingTraders: flag("spawn_wandering_traders", true);
    SpawnWardens: flag("spawn_wardens", true);
    SpawnerBlocksWork: flag("spawner_blocks_work", true);
    SpectatorsGenerateChunks: flag("spectators_generate_chunks", true);
    SpreadVines: flag("spread_vines", true);
    TntExplodes: flag("tnt_explodes", true);
    TntExplosionDropDecay: flag("tnt_explosion_drop_decay", false);
    UniversalAnger: flag("universal_anger", false);
    WaterSourceConversion: flag("water_source_conversion", true);
}

impl Rule {
    pub(crate) fn named(name: &str) -> Option<Rule> {
        let name = name.strip_prefix(NAMESPACE).unwrap_or(name);
        let mut rules = RULES.iter().copied();
        rules.find(|rule| rule.name() == name)
    }

    fn entry(self) -> &'static Entry {
        &ENTRIES[self as usize]
    }

    pub(crate) fn name(self) -> &'static str {
        self.entry().name
    }

    pub(crate) fn told(self, value: i32) -> String {
        match self.entry().kind {
            Kind::Flag => (value != 0).to_string(),
            Kind::Whole { .. } => value.to_string(),
        }
    }

    fn written(self, value: i32) -> Tag {
        match self.entry().kind {
            Kind::Flag => Tag::Byte(i8::from(value != 0)),
            Kind::Whole { .. } => Tag::Int(value),
        }
    }

    fn read(self, tag: &Tag) -> Option<i32> {
        let value = tag.as_i32()?;
        match self.entry().kind {
            Kind::Flag => Some(i32::from(value != 0)),
            Kind::Whole { least, most } => (least..=most).contains(&value).then_some(value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuleSet([i32; ENTRIES.len()]);

impl Default for RuleSet {
    fn default() -> Self {
        RuleSet(std::array::from_fn(|index| ENTRIES[index].start))
    }
}

impl RuleSet {
    pub(crate) fn number(&self, rule: Rule) -> i32 {
        self.0[rule as usize]
    }

    pub(crate) fn allows(&self, rule: Rule) -> bool {
        self.number(rule) != 0
    }

    pub(crate) fn spawns_monsters(&self) -> bool {
        self.allows(Rule::SpawnMobs) && self.allows(Rule::SpawnMonsters)
    }

    #[cfg(test)]
    pub(crate) fn with(mut self, rule: Rule, value: i32) -> Self {
        self.0[rule as usize] = value;
        self
    }
}

#[derive(Debug)]
pub(crate) struct GameRules {
    values: [AtomicI32; ENTRIES.len()],
    ledger: Ledger,
}

impl Default for GameRules {
    fn default() -> Self {
        GameRules {
            values: std::array::from_fn(|index| AtomicI32::new(ENTRIES[index].start)),
            ledger: Ledger::default(),
        }
    }
}

impl GameRules {
    pub(crate) fn number(&self, rule: Rule) -> i32 {
        self.values[rule as usize].load(Ordering::Relaxed)
    }

    pub(crate) fn allows(&self, rule: Rule) -> bool {
        self.number(rule) != 0
    }

    pub(crate) fn all(&self) -> RuleSet {
        RuleSet(std::array::from_fn(|index| {
            self.values[index].load(Ordering::Relaxed)
        }))
    }

    pub(crate) fn set(&self, rule: Rule, value: i32) -> bool {
        self.values[rule as usize].swap(value, Ordering::Relaxed) != value
    }

    pub(crate) fn open(&self, world: &Path) -> io::Result<()> {
        let stored = self.ledger.open(world, FILE)?.unwrap_or_default();
        for &rule in RULES {
            let Some(tag) = stored.get(&format!("{NAMESPACE}{}", rule.name())) else {
                continue;
            };
            match rule.read(tag) {
                Some(value) => {
                    self.set(rule, value);
                }
                None => warn!(
                    regle = rule.name(),
                    "règle illisible, valeur de départ gardée"
                ),
            }
        }
        Ok(())
    }

    pub(crate) fn save(&self) -> io::Result<()> {
        self.ledger.save(|data: &mut Compound| {
            for &rule in RULES {
                let value = rule.written(self.number(rule));
                data.set(&format!("{NAMESPACE}{}", rule.name()), value);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::tests::{Folder, stored};

    #[test]
    fn un_monde_neuf_porte_les_58_regles_et_leurs_valeurs_de_depart() {
        assert_eq!(RULES.len(), 58);
        assert!(ENTRIES.is_sorted_by(|one, next| one.name < next.name));
        let folder = Folder::new();
        let rules = GameRules::default();
        rules.open(&folder.0).unwrap();
        rules.save().unwrap();
        let data = folder.data(FILE);
        assert_eq!(data.len(), 58);
        assert_eq!(data.get("minecraft:pvp"), Some(&Tag::Byte(1)));
        assert_eq!(data.get("minecraft:keep_inventory"), Some(&Tag::Byte(0)));
        assert_eq!(data.get("minecraft:respawn_radius"), Some(&Tag::Int(0)));
        assert_eq!(
            data.get("minecraft:fire_spread_radius_around_player"),
            Some(&Tag::Int(128))
        );
    }

    #[test]
    fn une_regle_changee_survit_et_les_inconnues_restent() {
        let folder = Folder::new();
        let fields = [
            ("minecraft:max_minecart_speed", Tag::Int(12)),
            ("minecraft:random_tick_speed", Tag::Int(7)),
        ];
        folder.put(FILE, &stored(&fields));
        let rules = GameRules::default();
        rules.open(&folder.0).unwrap();
        assert_eq!(rules.number(Rule::RandomTickSpeed), 7);
        assert!(rules.set(Rule::KeepInventory, 1));
        assert!(!rules.set(Rule::KeepInventory, 1));
        rules.save().unwrap();
        let again = GameRules::default();
        again.open(&folder.0).unwrap();
        assert!(again.allows(Rule::KeepInventory));
        assert_eq!(again.number(Rule::RandomTickSpeed), 7);
        let data = folder.data(FILE);
        assert_eq!(
            data.get("minecraft:max_minecart_speed"),
            Some(&Tag::Int(12))
        );
    }

    #[test]
    fn une_valeur_hors_bornes_ou_d_un_autre_genre_est_ignoree() {
        let folder = Folder::new();
        let fields = [
            ("minecraft:max_snow_accumulation_height", Tag::Int(9)),
            ("minecraft:random_tick_speed", Tag::text("trois")),
            ("minecraft:fire_spread_radius_around_player", Tag::Int(-1)),
        ];
        folder.put(FILE, &stored(&fields));
        let rules = GameRules::default();
        rules.open(&folder.0).unwrap();
        assert_eq!(rules.number(Rule::MaxSnowAccumulationHeight), 1);
        assert_eq!(rules.number(Rule::RandomTickSpeed), 3);
        assert_eq!(rules.number(Rule::FireSpreadRadiusAroundPlayer), -1);
    }

    #[test]
    fn un_nom_se_lit_avec_ou_sans_espace_de_noms() {
        assert_eq!(Rule::named("pvp"), Some(Rule::Pvp));
        assert_eq!(Rule::named("minecraft:pvp"), Some(Rule::Pvp));
        assert_eq!(Rule::named("max_minecart_speed"), None);
        assert_eq!(Rule::Pvp.told(1), "true");
        assert_eq!(Rule::RandomTickSpeed.told(1), "1");
    }
}
