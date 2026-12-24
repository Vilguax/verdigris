use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tracing::error;
use verdigris_protocol::nbtfile::{Compound, Tag, decode_nbt_gzip, encode_nbt_gzip};

use crate::playerdata::{DATA_VERSION, read_bounded};
use crate::storage::{replace_file, set_aside};

const DATA: &str = "data";
const VERSION: &str = "DataVersion";

#[derive(Debug)]
struct Kept {
    path: PathBuf,
    key: &'static str,
    root: Compound,
}

#[derive(Debug, Default)]
pub(crate) struct Ledger(Mutex<Option<Kept>>);

fn content<'a>(root: &'a Compound, key: &str) -> Option<&'a Compound> {
    root.get(key)?.as_compound()
}

impl Ledger {
    fn lock(&self) -> MutexGuard<'_, Option<Kept>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn open(&self, world: &Path, file: &str) -> io::Result<Option<Compound>> {
        self.open_under(world, file, DATA)
    }

    pub(crate) fn open_under(
        &self,
        world: &Path,
        file: &str,
        key: &'static str,
    ) -> io::Result<Option<Compound>> {
        let path = world.join(file);
        let mut root = Compound::new();
        if let Some(bytes) = read_bounded(&path)? {
            let read = decode_nbt_gzip(&bytes).ok();
            match read.filter(|root| content(root, key).is_some()) {
                Some(read) => root = read,
                None => {
                    let moved = set_aside(&path)?;
                    error!(fichier = %moved.display(), "données du monde illisibles, écartées");
                }
            }
        }
        let found = content(&root, key).cloned();
        *self.lock() = Some(Kept { path, key, root });
        Ok(found)
    }

    pub(crate) fn save(&self, fill: impl FnOnce(&mut Compound)) -> io::Result<()> {
        let mut kept = self.lock();
        let Some(Kept { path, key, root }) = kept.as_mut() else {
            return Ok(());
        };
        let mut data = content(root, key).cloned().unwrap_or_default();
        fill(&mut data);
        let mut next = root.clone();
        next.set(key, Tag::Compound(data));
        if *key == DATA {
            next.set(VERSION, Tag::Int(DATA_VERSION));
        }
        if next == *root && path.exists() {
            return Ok(());
        }
        let bytes = encode_nbt_gzip(&next).map_err(io::Error::other)?;
        path.parent().map_or(Ok(()), fs::create_dir_all)?;
        replace_file(path, &bytes)?;
        *root = next;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const FILE: &str = "data/minecraft/essai.dat";

    pub(crate) struct Folder(pub(crate) PathBuf);

    impl Folder {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let rank = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("verdigris-donnees-{}-{rank}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            Folder(dir)
        }

        pub(crate) fn put(&self, file: &str, bytes: &[u8]) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }

        pub(crate) fn root(&self, file: &str) -> Compound {
            decode_nbt_gzip(&fs::read(self.0.join(file)).unwrap()).unwrap()
        }

        pub(crate) fn data(&self, file: &str) -> Compound {
            content(&self.root(file), DATA).unwrap().clone()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn stored(fields: &[(&str, Tag)]) -> Vec<u8> {
        let mut data = Compound::new();
        for (name, tag) in fields {
            data.set(name, tag.clone());
        }
        let mut root = Compound::new();
        root.set(DATA, Tag::Compound(data));
        root.set("autre", Tag::Byte(1));
        encode_nbt_gzip(&root).unwrap()
    }

    #[test]
    fn les_champs_inconnus_restent_et_la_version_est_posee() {
        let folder = Folder::new();
        folder.put(FILE, &stored(&[("a", Tag::Int(1)), ("b", Tag::Long(2))]));
        let ledger = Ledger::default();
        let found = ledger.open(&folder.0, FILE).unwrap().unwrap();
        assert_eq!(found.get("a"), Some(&Tag::Int(1)));
        ledger.save(|data| data.set("a", Tag::Int(5))).unwrap();
        let data = folder.data(FILE);
        assert_eq!(data.get("a"), Some(&Tag::Int(5)));
        assert_eq!(data.get("b"), Some(&Tag::Long(2)));
        let root = folder.root(FILE);
        assert_eq!(root.get("autre"), Some(&Tag::Byte(1)));
        assert_eq!(root.get(VERSION), Some(&Tag::Int(DATA_VERSION)));
    }

    #[test]
    fn rien_n_est_ecrit_sans_changement_ni_sans_dossier() {
        let folder = Folder::new();
        let ledger = Ledger::default();
        ledger.save(|data| data.set("a", Tag::Int(1))).unwrap();
        assert!(!folder.0.exists());
        ledger.open(&folder.0, FILE).unwrap();
        ledger.save(|data| data.set("a", Tag::Int(1))).unwrap();
        let path = folder.0.join(FILE);
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        ledger.save(|data| data.set("a", Tag::Int(1))).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        fs::remove_file(&path).unwrap();
        ledger.save(|data| data.set("a", Tag::Int(1))).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn un_fichier_illisible_est_ecarte_sans_etre_perdu() {
        let folder = Folder::new();
        for bytes in [
            b"abime".to_vec(),
            encode_nbt_gzip(&Compound::new()).unwrap(),
        ] {
            folder.put(FILE, &bytes);
            let ledger = Ledger::default();
            assert!(ledger.open(&folder.0, FILE).unwrap().is_none());
            assert!(!folder.0.join(FILE).exists());
        }
        let kept = fs::read_dir(folder.0.join(FILE).parent().unwrap()).unwrap();
        assert_eq!(kept.count(), 2);
    }
}
