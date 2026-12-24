use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::warn;
use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::{GAME_VERSION, World};

use super::PlayerRegistry;
use crate::landing::SpawnPoint;
use crate::ledger::Ledger;
use crate::playerdata::DATA_VERSION;
use crate::time::stored_ticks;

const FILE: &str = "level.dat";
const KEY: &str = "Data";
const FORMAT: i32 = 19_133;
const DIFFICULTY: &str = "difficulty_settings";
const SPAWN: &str = "spawn";

#[derive(Debug, Default)]
pub(crate) struct LevelData {
    file: Ledger,
    spawn: Mutex<Spawn>,
}

#[derive(Debug, Default)]
struct Spawn {
    point: Option<SpawnPoint>,
    foreign: bool,
}

fn part(data: &Compound, name: &str) -> Compound {
    let known = data.get(name).and_then(Tag::as_compound);
    known.cloned().unwrap_or_default()
}

fn stamp(data: &mut Compound) {
    let mut version = part(data, "Version");
    version.set("Id", Tag::Int(DATA_VERSION));
    version.set("Name", Tag::text(GAME_VERSION));
    version.set("Series", Tag::text("main"));
    version.set("Snapshot", Tag::Byte(0));
    data.set("Version", Tag::Compound(version));
    data.set("DataVersion", Tag::Int(DATA_VERSION));
    data.set("version", Tag::Int(FORMAT));
    data.set("initialized", Tag::Byte(1));
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = since.map_or(0, |since| since.as_millis() as i64);
    data.set("LastPlayed", Tag::Long(now));
}

impl PlayerRegistry {
    pub(crate) fn open_level(&self, world: &Path) -> io::Result<()> {
        if let Some(stored) = self.level.file.open_under(world, FILE, KEY)? {
            if let Some(kept) = stored.get(SPAWN) {
                let point = kept.as_compound().and_then(SpawnPoint::read);
                let foreign = point.is_none();
                if foreign {
                    warn!("point d'apparition du monde hors de portée, gardé sans être suivi");
                }
                *self.level.spawn.lock().unwrap() = Spawn { point, foreign };
            }
            self.clock.lock().unwrap().game_time = stored_ticks(stored.get("Time"));
            let locked = part(&stored, DIFFICULTY)
                .get("locked")
                .and_then(Tag::as_i32);
            self.difficulty.lock().unwrap().locked |= locked.is_some_and(|locked| locked != 0);
            return Ok(());
        }
        let name = world.file_name().unwrap_or_default().to_string_lossy();
        self.level.file.save(|data| {
            stamp(data);
            data.set("LevelName", Tag::text(&name));
            data.set("allowCommands", Tag::Byte(0));
            let mut chosen = Compound::new();
            chosen.set("hardcore", Tag::Byte(0));
            data.set(DIFFICULTY, Tag::Compound(chosen));
        })
    }

    pub(crate) fn known_spawn(&self) -> Option<SpawnPoint> {
        self.level.spawn.lock().unwrap().point
    }

    pub(crate) fn world_spawn(&self, world: &World) -> SpawnPoint {
        self.known_spawn().unwrap_or_else(|| {
            let found = SpawnPoint::natural(world);
            *self.level.spawn.lock().unwrap().point.get_or_insert(found)
        })
    }

    pub(crate) fn move_world_spawn(&self, point: SpawnPoint) -> bool {
        let spawn = &mut *self.level.spawn.lock().unwrap();
        spawn.foreign = false;
        spawn.point.replace(point) != Some(point)
    }

    pub(crate) fn save_level(&self) -> io::Result<()> {
        let (time, difficulty) = (self.time_snapshot().0, self.difficulty());
        let mode = self.default_gamemode();
        let spawn = {
            let spawn = self.level.spawn.lock().unwrap();
            spawn.point.filter(|_| !spawn.foreign)
        };
        self.level.file.save(|data| {
            stamp(data);
            if let Some(point) = spawn {
                let mut stored = part(data, SPAWN);
                point.write(&mut stored);
                data.set(SPAWN, Tag::Compound(stored));
            }
            data.set("Time", Tag::Long(time));
            data.set("GameType", Tag::Int(mode.game_type()));
            let mut chosen = part(data, DIFFICULTY);
            chosen.set("difficulty", Tag::text(difficulty.value.name()));
            chosen.set("locked", Tag::Byte(difficulty.locked.into()));
            data.set(DIFFICULTY, Tag::Compound(chosen));
        })
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::GameMode;
    use verdigris_protocol::nbtfile::encode_nbt_gzip;

    use super::*;
    use crate::difficulty::Difficulty;
    use crate::ledger::tests::Folder;

    fn registry(folder: &Folder) -> PlayerRegistry {
        let registry = PlayerRegistry::new("motd", 20).with_gamemode(GameMode::Survival);
        registry.open_level(&folder.0).unwrap();
        registry
    }

    fn saved(folder: &Folder) -> Compound {
        part(&folder.root(FILE), KEY)
    }

    #[test]
    fn a_new_world_gets_a_level_file_and_keeps_its_time() {
        let folder = Folder::new();
        let first = registry(&folder);
        let created = saved(&folder);
        let folder_name = folder.0.file_name().unwrap().to_str().unwrap();
        assert_eq!(created.get("LevelName"), Some(&Tag::text(folder_name)));
        assert_eq!(created.get("DataVersion"), Some(&Tag::Int(DATA_VERSION)));
        assert_eq!(created.get("initialized"), Some(&Tag::Byte(1)));
        for _ in 0..41 {
            first.tick_time();
        }
        first.save_level().unwrap();
        assert_eq!(saved(&folder).get("GameType"), Some(&Tag::Int(0)));
        first.set_default_gamemode(GameMode::Spectator);
        first.save_level().unwrap();
        assert_eq!(saved(&folder).get("Time"), Some(&Tag::Long(41)));
        assert_eq!(saved(&folder).get("GameType"), Some(&Tag::Int(3)));
        assert_eq!(registry(&folder).time_snapshot(), (41, 0, 0));
    }

    #[test]
    fn a_level_of_the_game_keeps_what_the_server_does_not_know() {
        let folder = Folder::new();
        let mut chosen = Compound::new();
        chosen.set("hardcore", Tag::Byte(1));
        chosen.set("locked", Tag::Byte(1));
        chosen.set("difficulty", Tag::text("hard"));
        let mut data = Compound::new();
        data.set("Time", Tag::Long(6_000_000_000));
        data.set("LevelName", Tag::text("Chez nous"));
        data.set("WasModded", Tag::Byte(1));
        data.set(DIFFICULTY, Tag::Compound(chosen));
        let mut root = Compound::new();
        root.set(KEY, Tag::Compound(data));
        folder.put(FILE, &encode_nbt_gzip(&root).unwrap());

        let registry = registry(&folder);
        assert_eq!(registry.time_snapshot().0, 6_000_000_000);
        assert!(registry.difficulty().locked);
        registry.update_difficulty(|state| {
            state.value = Difficulty::Easy;
            true
        });
        registry.save_level().unwrap();
        let written = saved(&folder);
        assert_eq!(written.get("LevelName"), Some(&Tag::text("Chez nous")));
        assert_eq!(written.get("WasModded"), Some(&Tag::Byte(1)));
        assert_eq!(folder.root(FILE).len(), 1, "rien à côté de Data");
        let chosen = part(&written, DIFFICULTY);
        assert_eq!(chosen.get("hardcore"), Some(&Tag::Byte(1)));
        assert_eq!(chosen.get("locked"), Some(&Tag::Byte(1)));
        assert_eq!(chosen.get("difficulty"), Some(&Tag::text("easy")));
    }

    #[test]
    fn the_spawn_of_the_world_is_read_moved_and_kept() {
        let folder = Folder::new();
        let world = World::flat().unwrap();
        let first = registry(&folder);
        first.save_level().unwrap();
        assert_eq!(saved(&folder).get(SPAWN), None);
        assert_eq!(first.world_spawn(&world).pos, [0, -60, 0]);
        let moved = SpawnPoint::new([20, -55, 20], 45.0, 10.0);
        assert!(first.move_world_spawn(moved));
        assert!(!first.move_world_spawn(moved));
        first.save_level().unwrap();
        let stored = part(&saved(&folder), SPAWN);
        assert_eq!(stored.get("pos"), Some(&Tag::IntArray(vec![20, -55, 20])));
        assert_eq!(
            stored.get("dimension"),
            Some(&Tag::text("minecraft:overworld"))
        );
        assert_eq!(registry(&folder).world_spawn(&world), moved);
    }

    #[test]
    fn a_spawn_in_another_dimension_is_kept_until_it_is_moved() {
        let folder = Folder::new();
        let mut spawn = Compound::new();
        SpawnPoint::new([1, 100, 1], 0.0, 0.0).write(&mut spawn);
        spawn.set("dimension", Tag::text("minecraft:the_nether"));
        let mut data = Compound::new();
        data.set(SPAWN, Tag::Compound(spawn.clone()));
        let mut root = Compound::new();
        root.set(KEY, Tag::Compound(data));
        folder.put(FILE, &encode_nbt_gzip(&root).unwrap());
        let registry = registry(&folder);
        let point = registry.world_spawn(&World::flat().unwrap());
        assert_eq!(point.pos, [0, -60, 0]);
        registry.save_level().unwrap();
        assert_eq!(part(&saved(&folder), SPAWN), spawn);
        registry.move_world_spawn(point);
        registry.save_level().unwrap();
        assert_ne!(part(&saved(&folder), SPAWN), spawn);
    }

    #[test]
    fn an_unreadable_level_file_is_set_aside() {
        let folder = Folder::new();
        folder.put(FILE, b"abime");
        let registry = registry(&folder);
        assert_eq!(registry.time_snapshot().0, 0);
        let aside = folder.0.join("level.dat.rejete");
        assert_eq!(std::fs::read(aside).unwrap(), b"abime");
        assert!(saved(&folder).get("LevelName").is_some());
    }
}
