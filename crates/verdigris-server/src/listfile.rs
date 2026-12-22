use std::fmt::Write;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tracing::{error, warn};

use crate::dates::Date;
use crate::playerdata::dashed_uuid;
use crate::storage::{copy_aside, replace_file};

pub(crate) trait ListEntry: Clone {
    fn read(object: &Map<String, Value>, now: Date) -> Option<Self>;
    fn fields(&self) -> Vec<(&'static str, Value)>;
    fn same_key(&self, other: &Self) -> bool;
    fn expires(&self) -> Option<Date> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Pretty,
    Compact,
}

pub(crate) struct ListFile<E> {
    path: PathBuf,
    layout: Layout,
    entries: Vec<E>,
    keep_original: bool,
}

pub(crate) struct PendingWrite {
    path: PathBuf,
    text: String,
    keep_original: bool,
}

impl<E: ListEntry> ListFile<E> {
    pub(crate) fn load(path: PathBuf, layout: Layout) -> Self {
        let mut list = ListFile {
            path,
            layout,
            entries: Vec::new(),
            keep_original: false,
        };
        list.reload();
        list
    }

    pub(crate) fn reload(&mut self) {
        match read_objects(&self.path) {
            Ok(None) => {
                self.entries.clear();
                self.keep_original = false;
            }
            Ok(Some(values)) => {
                self.entries.clear();
                let now = Date::now();
                let mut ignored = 0;
                for value in &values {
                    match value.as_object().and_then(|object| E::read(object, now)) {
                        Some(entry) => self.replace(entry),
                        None => ignored += 1,
                    }
                }
                self.keep_original = ignored > 0;
                if ignored > 0 {
                    warn!(
                        fichier = %self.path.display(),
                        entrees = ignored,
                        "entrées invalides ignorées"
                    );
                }
            }
            Err(err) => {
                self.entries.clear();
                self.keep_original = true;
                error!(
                    fichier = %self.path.display(),
                    cause = %err,
                    "liste illisible, considérée comme vide, le fichier est conservé"
                );
            }
        }
    }

    pub(crate) fn live(&self) -> impl Iterator<Item = &E> {
        let now = Date::now();
        self.entries
            .iter()
            .filter(move |entry| entry.expires().is_none_or(|date| date.epoch > now.epoch))
    }

    pub(crate) fn find(&self, wanted: impl Fn(&E) -> bool) -> Option<&E> {
        self.live().find(|entry| wanted(entry))
    }

    fn replace(&mut self, entry: E) {
        match self.entries.iter_mut().find(|kept| kept.same_key(&entry)) {
            Some(kept) => *kept = entry,
            None => self.entries.push(entry),
        }
    }

    pub(crate) fn add(&mut self, entry: E) -> bool {
        if self.find(|kept| kept.same_key(&entry)).is_some() {
            return false;
        }
        self.replace(entry);
        true
    }

    pub(crate) fn add_first(&mut self, entry: E, limit: usize) {
        self.entries.retain(|kept| !kept.same_key(&entry));
        self.entries.insert(0, entry);
        self.entries.truncate(limit);
    }

    pub(crate) fn remove(&mut self, unwanted: impl Fn(&E) -> bool) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| !unwanted(entry));
        self.entries.len() != before
    }

    pub(crate) fn pending_write(&self) -> PendingWrite {
        PendingWrite {
            path: self.path.clone(),
            text: render(self.live(), self.layout),
            keep_original: self.keep_original,
        }
    }

    pub(crate) fn written(&mut self) {
        self.keep_original = false;
    }
}

impl PendingWrite {
    pub(crate) fn write(&self) -> io::Result<()> {
        if self.keep_original {
            let copy = copy_aside(&self.path)?;
            warn!(
                fichier = %self.path.display(),
                copie = %copy.display(),
                "liste réécrite, original copié"
            );
        }
        replace_file(&self.path, self.text.as_bytes())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

fn read_objects(path: &Path) -> io::Result<Option<Vec<Value>>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    match serde_json::from_slice(text).map_err(io::Error::other)? {
        Value::Array(values) => Ok(Some(values)),
        _ => Err(io::Error::other("tableau JSON attendu")),
    }
}

fn render<'a, E: ListEntry + 'a>(entries: impl Iterator<Item = &'a E>, layout: Layout) -> String {
    let (open, field, close, colon) = match layout {
        Layout::Pretty => ("\n  {", "\n    ", "\n  }", ": "),
        Layout::Compact => ("{", "", "}", ":"),
    };
    let mut out = String::from("[");
    for (index, entry) in entries.enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(open);
        for (position, (name, value)) in entry.fields().into_iter().enumerate() {
            if position > 0 {
                out.push(',');
            }
            let _ = write!(out, "{field}\"{name}\"{colon}{value}");
        }
        out.push_str(close);
    }
    if out.len() > 1 && layout == Layout::Pretty {
        out.push('\n');
    }
    out.push(']');
    out
}

pub(crate) fn uuid_value(uuid: u128) -> Value {
    Value::from(dashed_uuid(uuid))
}

pub(crate) fn read_uuid(object: &Map<String, Value>) -> Option<u128> {
    let text = object.get("uuid")?.as_str()?;
    let groups: Vec<&str> = text.split('-').collect();
    let dashed = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12]);
    let plain = groups.len() == 1 && text.len() == 32;
    let hex: String = groups.concat();
    if !(dashed || plain) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok()
}

pub(crate) fn read_text(object: &Map<String, Value>, name: &str) -> Option<String> {
    let text = object.get(name)?.as_str()?;
    (!text.is_empty()).then(|| text.to_owned())
}
