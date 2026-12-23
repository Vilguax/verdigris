use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tracing::{error, warn};
use verdigris_protocol::nbtfile::{Compound, Tag, decode_nbt_gzip, encode_nbt_gzip};
use verdigris_worldgen::xoroshiro::{Xoroshiro, md5_words, mix13};

use crate::playerdata::{DATA_VERSION, read_bounded};
use crate::storage::{replace_file, set_aside};

const FILE: &str = "data/minecraft/random_sequences.dat";
const SEED_MASK: u64 = 7_640_891_576_956_012_809;
const HALF_STEP: u64 = -7_046_029_254_386_353_131_i64 as u64;
const VERSION: &str = "DataVersion";
const DATA: &str = "data";
const SEQUENCES: &str = "sequences";
const SOURCE: &str = "source";
const SALT: &str = "salt";

#[derive(Debug, Default)]
struct State {
    seed: i64,
    path: Option<PathBuf>,
    dice: BTreeMap<String, Xoroshiro>,
    rest: Compound,
    stale: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Sequences {
    state: Mutex<State>,
}

pub(crate) fn sequence(name: &str, seed: i64) -> Xoroshiro {
    let low = seed as u64 ^ SEED_MASK;
    let high = low.wrapping_add(HALF_STEP);
    let (first, second) = md5_words(name);
    Xoroshiro::from_words(mix13(low ^ first), mix13(high ^ second))
}

fn resumed(entry: &Tag) -> Option<Xoroshiro> {
    match entry.as_compound()?.get(SOURCE)? {
        Tag::LongArray(words) => match words[..] {
            [low, high] => Some(Xoroshiro::from_words(low as u64, high as u64)),
            _ => None,
        },
        _ => None,
    }
}

fn read(bytes: &[u8]) -> Option<(BTreeMap<String, Xoroshiro>, Compound)> {
    let mut root = decode_nbt_gzip(bytes).ok()?;
    let Some(Tag::Compound(mut data)) = root.remove(DATA) else {
        return None;
    };
    let Some(Tag::Compound(stored)) = data.remove(SEQUENCES) else {
        return None;
    };
    let mut dice = BTreeMap::new();
    for (name, entry) in stored.iter() {
        let name = name.to_text()?;
        match resumed(entry) {
            Some(source) => {
                dice.insert(name, source);
            }
            None => warn!(name, "séquence aléatoire illisible, reprise au début"),
        }
    }
    Some((dice, data))
}

impl State {
    fn written(&self) -> io::Result<Vec<u8>> {
        let mut stored = Compound::new();
        for (name, source) in &self.dice {
            let (low, high) = source.state();
            let mut entry = Compound::new();
            entry.set(SOURCE, Tag::LongArray(vec![low as i64, high as i64]));
            stored.set(name, Tag::Compound(entry));
        }
        let mut data = Compound::new();
        data.set(SEQUENCES, Tag::Compound(stored));
        data.fill_from(self.rest.clone());
        let mut root = Compound::new();
        root.set(VERSION, Tag::Int(DATA_VERSION));
        root.set(DATA, Tag::Compound(data));
        encode_nbt_gzip(&root).map_err(io::Error::other)
    }
}

impl Sequences {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn open(&self, world: &Path, seed: i64) -> io::Result<()> {
        let path = world.join(FILE);
        let mut rest = Compound::new();
        rest.set(SALT, Tag::Int(0));
        let mut dice = BTreeMap::new();
        if let Some(bytes) = read_bounded(&path)? {
            match read(&bytes) {
                Some(found) => (dice, rest) = found,
                None => {
                    let moved = set_aside(&path)?;
                    error!(fichier = %moved.display(), "séquences aléatoires illisibles, écartées");
                }
            }
        }
        *self.lock() = State {
            seed,
            path: Some(path),
            dice,
            rest,
            stale: false,
        };
        Ok(())
    }

    pub(crate) fn with<R>(&self, name: &str, draw: impl FnOnce(&mut Xoroshiro) -> R) -> R {
        let state = &mut *self.lock();
        state.stale = true;
        let start = || sequence(name, state.seed);
        draw(state.dice.entry(name.to_owned()).or_insert_with(start))
    }

    pub(crate) fn save(&self) -> io::Result<()> {
        let (path, bytes) = {
            let mut state = self.lock();
            let Some(path) = state.path.clone().filter(|_| state.stale) else {
                return Ok(());
            };
            let bytes = state.written()?;
            state.stale = false;
            (path, bytes)
        };
        let folder = path.parent().map_or(Ok(()), fs::create_dir_all);
        let saved = folder.and_then(|()| replace_file(&path, &bytes));
        if saved.is_err() {
            self.lock().stale = true;
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const COW: &str = "minecraft:entities/cow";
    const SHEARING: &str = "minecraft:shearing/sheep";

    struct World(PathBuf);

    impl World {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let rank = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("verdigris-sequences-{}-{rank}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            World(dir)
        }

        fn open(&self) -> Sequences {
            let sequences = Sequences::default();
            sequences.open(&self.0, 1).unwrap();
            sequences
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn draws(sequences: &Sequences, name: &str) -> [i32; 6] {
        sequences.with(name, |dice| [0; 6].map(|_| dice.next_int_bounded(1000)))
    }

    #[test]
    fn une_sequence_part_du_meme_etat_que_le_jeu() {
        let (low, high) = sequence("minecraft:entities/pig", 7).state();
        assert_eq!(
            [low as i64, high as i64],
            [3_469_877_330_412_137_022, -3_666_453_890_603_441_693]
        );
    }

    #[test]
    fn chaque_nom_a_sa_suite_partagee() {
        let world = World::new();
        let sequences = world.open();
        let mut alone = sequence(COW, 1);
        let wanted = [0; 12].map(|_| alone.next_int_bounded(1000));
        let first = draws(&sequences, COW);
        let mut other = sequence(SHEARING, 1);
        assert_eq!(draws(&sequences, SHEARING)[0], other.next_int_bounded(1000));
        assert_eq!([first, draws(&sequences, COW)].concat(), wanted);
    }

    #[test]
    fn une_suite_reprend_ou_elle_en_etait() {
        let world = World::new();
        let sequences = world.open();
        sequences.save().unwrap();
        assert!(!world.0.join(FILE).exists());
        draws(&sequences, COW);
        sequences.save().unwrap();
        let resumed = world.open();
        assert_eq!(draws(&resumed, COW), draws(&sequences, COW));
        fs::remove_file(world.0.join(FILE)).unwrap();
        resumed.save().unwrap();
        resumed.save().unwrap();
        assert_eq!(draws(&world.open(), COW), draws(&sequences, COW));
    }

    #[test]
    fn le_fichier_garde_la_forme_et_les_champs_du_jeu() {
        let world = World::new();
        let path = world.0.join(FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut entry = Compound::new();
        entry.set(SOURCE, Tag::LongArray(vec![5, -6]));
        let mut stored = Compound::new();
        stored.set(COW, Tag::Compound(entry));
        stored.set(SHEARING, Tag::Compound(Compound::new()));
        let mut data = Compound::new();
        data.set(SALT, Tag::Int(3));
        data.set(SEQUENCES, Tag::Compound(stored));
        let mut root = Compound::new();
        root.set(VERSION, Tag::Int(DATA_VERSION));
        root.set(DATA, Tag::Compound(data));
        fs::write(&path, encode_nbt_gzip(&root).unwrap()).unwrap();
        let sequences = world.open();
        sequences.with(COW, |dice| assert_eq!(dice.state(), (5, -6_i64 as u64)));
        sequences.save().unwrap();
        let root = decode_nbt_gzip(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(root.get(VERSION), Some(&Tag::Int(DATA_VERSION)));
        let data = root.get(DATA).unwrap().as_compound().unwrap();
        assert_eq!(data.get(SALT), Some(&Tag::Int(3)));
        let stored = data.get(SEQUENCES).unwrap().as_compound().unwrap();
        assert_eq!(stored.len(), 1);
        let cow = stored.get(COW).unwrap().as_compound().unwrap();
        assert_eq!(cow.get(SOURCE), Some(&Tag::LongArray(vec![5, -6])));
    }

    #[test]
    fn un_fichier_illisible_est_ecarte_sans_etre_perdu() {
        let world = World::new();
        let path = world.0.join(FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"abime").unwrap();
        let sequences = world.open();
        assert!(!path.exists());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        draws(&sequences, COW);
        sequences.save().unwrap();
        assert!(path.exists());
    }
}
