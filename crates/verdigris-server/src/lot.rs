use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tracing::{error, warn};
use verdigris_protocol::{ChunkColumn, decode_chunk, encode_chunk};

use crate::storage::{ChunkStore, replace_file, set_aside};

const MAGIC: [u8; 5] = *b"VRDL\x01";
const LOT_FILE: &str = "chunks.lot";

struct Entry {
    x: i32,
    z: i32,
    bytes: Vec<u8>,
}

fn encode(entries: &[Entry]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for Entry { x, z, bytes } in entries {
        out.extend_from_slice(&x.to_be_bytes());
        out.extend_from_slice(&z.to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

fn decode(stored: &[u8]) -> Option<Vec<Entry>> {
    let mut rest = stored.strip_prefix(&MAGIC)?;
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let mut word = || {
            let (word, after) = rest.split_first_chunk::<4>()?;
            rest = after;
            Some(*word)
        };
        let (x, z) = (i32::from_be_bytes(word()?), i32::from_be_bytes(word()?));
        let len = u32::from_be_bytes(word()?) as usize;
        let (bytes, after) = rest.split_at_checked(len)?;
        rest = after;
        decode_chunk(bytes).ok()?;
        let bytes = bytes.to_vec();
        entries.push(Entry { x, z, bytes });
    }
    Some(entries)
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

impl ChunkStore {
    fn lot_path(&self) -> PathBuf {
        self.base().join(LOT_FILE)
    }

    pub(crate) fn save_lot(&self, columns: &[(i32, i32, ChunkColumn)]) -> io::Result<()> {
        let entries: Vec<Entry> = columns
            .iter()
            .map(|(x, z, column)| Entry {
                x: *x,
                z: *z,
                bytes: encode_chunk(column),
            })
            .collect();
        self.commit(&entries)?;
        if let Err(err) = self.spread(&entries) {
            warn!(erreur = %err, "lot de chunks gardé, repris à la prochaine écriture");
        }
        Ok(())
    }

    fn commit(&self, entries: &[Entry]) -> io::Result<()> {
        fs::create_dir_all(self.chunks_dir())?;
        replace_file(&self.lot_path(), &encode(entries))?;
        sync_dir(self.base())
    }

    fn spread(&self, entries: &[Entry]) -> io::Result<()> {
        for Entry { x, z, bytes } in entries {
            replace_file(&self.chunk_path(*x, *z), bytes)?;
        }
        sync_dir(&self.chunks_dir())?;
        fs::remove_file(self.lot_path())
    }

    pub(crate) fn finish_lot(&self) -> io::Result<()> {
        let path = self.lot_path();
        let stored = match fs::read(&path) {
            Ok(stored) => stored,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let Some(entries) = decode(&stored) else {
            error!(chemin = %path.display(), "lot de chunks illisible, mis de côté");
            return set_aside(&path).map(|_| ());
        };
        warn!(chunks = entries.len(), "lot de chunks interrompu, repris");
        fs::create_dir_all(self.chunks_dir())?;
        self.spread(&entries)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::creatures::Creatures;
    use crate::storage::{LoadOutcome, stage_file};

    const LEFT: (i32, i32) = (-1, 4);
    const RIGHT: (i32, i32) = (0, 4);

    fn folder() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "verdigris-lot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn crossing(store: &ChunkStore) -> Vec<Entry> {
        let world = verdigris_protocol::World::flat().unwrap();
        let creatures = Creatures::new();
        let pos = [0.5, -60.0, 70.5];
        creatures.spawn("minecraft:sheep", pos).unwrap();
        let full = creatures.muster(&world, true).columns.remove(0).2;
        assert_eq!(full.creatures.len(), 1);
        let mut empty = full.clone();
        empty.creatures.clear();
        store.save_chunk(LEFT.0, LEFT.1, &full).unwrap();
        store.save_chunk(RIGHT.0, RIGHT.1, &empty).unwrap();
        [(LEFT, empty), (RIGHT, full)]
            .into_iter()
            .map(|((x, z), column)| Entry {
                x,
                z,
                bytes: encode_chunk(&column),
            })
            .collect()
    }

    fn housed(dir: &Path) -> [usize; 2] {
        let store = ChunkStore::new(dir);
        store.finish_lot().unwrap();
        assert!(!store.lot_path().exists());
        [LEFT, RIGHT].map(|(x, z)| match store.load_chunk(x, z) {
            LoadOutcome::Loaded(column) => column.creatures.len(),
            _ => panic!("chunk ({x},{z}) perdu"),
        })
    }

    #[test]
    fn une_coupure_a_chaque_etape_laisse_la_creature_a_un_seul_endroit() {
        for step in 0..=4 {
            let dir = folder();
            let store = ChunkStore::new(&dir);
            let entries = crossing(&store);
            if step == 0 {
                stage_file(&store.lot_path(), &encode(&entries)[..40]).unwrap();
            } else {
                store.commit(&entries).unwrap();
            }
            for Entry { x, z, bytes } in entries.iter().take((step - 1).max(0) as usize) {
                replace_file(&store.chunk_path(*x, *z), bytes).unwrap();
            }
            if step == 4 {
                fs::remove_file(store.lot_path()).unwrap();
            }
            let expected = if step == 0 { [1, 0] } else { [0, 1] };
            assert_eq!(housed(&dir), expected, "étape {step}");
            assert_eq!(housed(&dir), expected, "étape {step}, second départ");
        }
    }

    #[test]
    fn un_lot_illisible_est_mis_de_cote_sans_toucher_aux_chunks() {
        let dir = folder();
        let store = ChunkStore::new(&dir);
        let entries = crossing(&store);
        let whole = encode(&entries);
        for damaged in [
            &whole[1..],
            &whole[..whole.len() - 3],
            &whole[..20],
            b"VRDL",
        ] {
            fs::write(store.lot_path(), damaged).unwrap();
            assert_eq!(housed(&dir), [1, 0]);
        }
        let aside = fs::read_dir(&dir)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().contains(".rejete")
            })
            .count();
        assert_eq!(aside, 4);
    }
}
