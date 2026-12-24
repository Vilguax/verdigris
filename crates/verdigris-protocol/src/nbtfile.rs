use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

pub const MAX_NBT_FILE_LEN: usize = 16 * 1024 * 1024;
pub const MAX_NBT_DEPTH: usize = 512;

const END: u8 = 0;
const BYTE: u8 = 1;
const SHORT: u8 = 2;
const INT: u8 = 3;
const LONG: u8 = 4;
const FLOAT: u8 = 5;
const DOUBLE: u8 = 6;
const BYTE_ARRAY: u8 = 7;
const TEXT: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const INT_ARRAY: u8 = 11;
const LONG_ARRAY: u8 = 12;
const WRAPPED: &str = "";

#[derive(Debug)]
pub enum NbtError {
    Truncated,
    UnknownTag(u8),
    RootNotCompound(u8),
    UntypedList,
    MixedList,
    NegativeLength(i32),
    TextTooLong(usize),
    TooDeep,
    TooLarge,
    Gzip(std::io::Error),
}

impl fmt::Display for NbtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NbtError::Truncated => write!(f, "données NBT tronquées"),
            NbtError::UnknownTag(id) => write!(f, "type de balise NBT inconnu : {id}"),
            NbtError::RootNotCompound(id) => {
                write!(f, "la racine NBT n'est pas un objet (type {id})")
            }
            NbtError::UntypedList => write!(f, "liste NBT non vide sans type"),
            NbtError::MixedList => write!(f, "liste NBT de types mélangés"),
            NbtError::NegativeLength(len) => write!(f, "longueur NBT négative : {len}"),
            NbtError::TextTooLong(len) => write!(f, "texte NBT trop long : {len} octets"),
            NbtError::TooDeep => write!(f, "NBT imbriqué au-delà de {MAX_NBT_DEPTH} niveaux"),
            NbtError::TooLarge => write!(f, "NBT au-delà de {MAX_NBT_FILE_LEN} octets"),
            NbtError::Gzip(err) => write!(f, "compression gzip illisible : {err}"),
        }
    }
}

impl std::error::Error for NbtError {}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NbtText(Vec<u8>);

impl NbtText {
    pub fn to_text(&self) -> Option<String> {
        let mut units = Vec::with_capacity(self.0.len());
        let mut rest = self.0.as_slice();
        while let Some((&first, tail)) = rest.split_first() {
            let (unit, tail) = match first {
                0x00..=0x7F => (u16::from(first), tail),
                0xC0..=0xDF => {
                    let (&second, tail) = tail.split_first()?;
                    ((u16::from(first & 0x1F) << 6) | continuation(second)?, tail)
                }
                0xE0..=0xEF => {
                    let (&second, tail) = tail.split_first()?;
                    let (&third, tail) = tail.split_first()?;
                    (
                        (u16::from(first & 0x0F) << 12)
                            | (continuation(second)? << 6)
                            | continuation(third)?,
                        tail,
                    )
                }
                _ => return None,
            };
            units.push(unit);
            rest = tail;
        }
        String::from_utf16(&units).ok()
    }
}

fn continuation(byte: u8) -> Option<u16> {
    (byte & 0xC0 == 0x80).then_some(u16::from(byte & 0x3F))
}

impl From<&str> for NbtText {
    fn from(value: &str) -> Self {
        let mut bytes = Vec::with_capacity(value.len());
        for unit in value.encode_utf16() {
            match unit {
                0x0001..=0x007F => bytes.push(unit as u8),
                0x0000 | 0x0080..=0x07FF => {
                    bytes.push(0xC0 | (unit >> 6) as u8);
                    bytes.push(0x80 | (unit & 0x3F) as u8);
                }
                _ => {
                    bytes.push(0xE0 | (unit >> 12) as u8);
                    bytes.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                    bytes.push(0x80 | (unit & 0x3F) as u8);
                }
            }
        }
        NbtText(bytes)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    Text(NbtText),
    List(TagList),
    Compound(Compound),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    pub fn text(value: &str) -> Tag {
        Tag::Text(NbtText::from(value))
    }

    fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => BYTE,
            Tag::Short(_) => SHORT,
            Tag::Int(_) => INT,
            Tag::Long(_) => LONG,
            Tag::Float(_) => FLOAT,
            Tag::Double(_) => DOUBLE,
            Tag::ByteArray(_) => BYTE_ARRAY,
            Tag::Text(_) => TEXT,
            Tag::List(_) => LIST,
            Tag::Compound(_) => COMPOUND,
            Tag::IntArray(_) => INT_ARRAY,
            Tag::LongArray(_) => LONG_ARRAY,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Tag::Byte(v) => Some(i32::from(*v)),
            Tag::Short(v) => Some(i32::from(*v)),
            Tag::Int(v) => Some(*v),
            Tag::Long(v) => i32::try_from(*v).ok(),
            Tag::Float(v) => Some(v.floor() as i32),
            Tag::Double(v) => Some(v.floor() as i32),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Tag::Long(v) => Some(*v),
            other => other.as_i32().map(i64::from),
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Tag::Byte(v) => Some(f64::from(*v)),
            Tag::Short(v) => Some(f64::from(*v)),
            Tag::Int(v) => Some(f64::from(*v)),
            Tag::Long(v) => Some(*v as f64),
            Tag::Float(v) => Some(f64::from(*v)),
            Tag::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<String> {
        match self {
            Tag::Text(text) => text.to_text(),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Tag]> {
        match self {
            Tag::List(list) => Some(&list.items),
            _ => None,
        }
    }

    pub fn unwrapped(&self) -> &Tag {
        self.as_compound()
            .filter(|wrapper| wrapper.len() == 1)
            .and_then(|wrapper| wrapper.get(WRAPPED))
            .unwrap_or(self)
    }

    pub fn as_compound(&self) -> Option<&Compound> {
        match self {
            Tag::Compound(compound) => Some(compound),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TagList {
    kind: u8,
    items: Vec<Tag>,
}

impl TagList {
    pub fn new(items: Vec<Tag>) -> Result<TagList, NbtError> {
        let kind = items.first().map_or(END, Tag::id);
        if items.iter().any(|item| item.id() != kind) {
            return Err(NbtError::MixedList);
        }
        Ok(TagList { kind, items })
    }

    pub fn wrapping(items: Vec<Tag>) -> TagList {
        let kind = items.first().map_or(END, Tag::id);
        let mixed = items.iter().any(|item| item.id() != kind);
        if !mixed && kind != COMPOUND {
            return TagList { kind, items };
        }
        let wrap = |item: Tag| match &item {
            Tag::Compound(compound) if compound.len() != 1 || compound.get(WRAPPED).is_none() => {
                item
            }
            _ => Tag::Compound(Compound {
                entries: vec![(NbtText::from(WRAPPED), item)],
            }),
        };
        TagList {
            kind: COMPOUND,
            items: items.into_iter().map(wrap).collect(),
        }
    }

    pub fn map(&self, change: impl FnMut(&Tag) -> Tag) -> TagList {
        TagList::wrapping(self.items.iter().map(Tag::unwrapped).map(change).collect())
    }

    pub fn doubles(values: &[f64]) -> TagList {
        TagList {
            kind: DOUBLE,
            items: values.iter().copied().map(Tag::Double).collect(),
        }
    }

    pub fn floats(values: &[f32]) -> TagList {
        TagList {
            kind: FLOAT,
            items: values.iter().copied().map(Tag::Float).collect(),
        }
    }

    pub fn texts<'a>(values: impl IntoIterator<Item = &'a str>) -> TagList {
        let items: Vec<Tag> = values.into_iter().map(Tag::text).collect();
        TagList {
            kind: items.first().map_or(END, Tag::id),
            items,
        }
    }

    pub fn compounds(values: Vec<Compound>) -> TagList {
        TagList {
            kind: if values.is_empty() { END } else { COMPOUND },
            items: values.into_iter().map(Tag::Compound).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compound {
    entries: Vec<(NbtText, Tag)>,
}

impl Compound {
    pub fn new() -> Compound {
        Compound::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Tag> {
        let name = NbtText::from(name);
        self.entries
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, tag)| tag)
    }

    pub fn set(&mut self, name: &str, tag: Tag) {
        let name = NbtText::from(name);
        match self.entries.iter_mut().find(|(key, _)| *key == name) {
            Some((_, slot)) => *slot = tag,
            None => self.entries.push((name, tag)),
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<Tag> {
        let name = NbtText::from(name);
        let index = self.entries.iter().position(|(key, _)| *key == name)?;
        Some(self.entries.remove(index).1)
    }

    pub fn fill_from(&mut self, other: Compound) {
        for (name, tag) in other.entries {
            if !self.entries.iter().any(|(key, _)| *key == name) {
                self.entries.push((name, tag));
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&NbtText, &Tag)> {
        self.entries.iter().map(|(name, tag)| (name, tag))
    }
}

impl FromIterator<(NbtText, Tag)> for Compound {
    fn from_iter<I: IntoIterator<Item = (NbtText, Tag)>>(entries: I) -> Self {
        Compound {
            entries: entries.into_iter().collect(),
        }
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], NbtError> {
        let (head, tail) = self.rest.split_at_checked(len).ok_or(NbtError::Truncated)?;
        self.rest = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], NbtError> {
        let (head, tail) = self
            .rest
            .split_first_chunk::<N>()
            .ok_or(NbtError::Truncated)?;
        self.rest = tail;
        Ok(*head)
    }

    fn byte(&mut self) -> Result<u8, NbtError> {
        Ok(self.array::<1>()?[0])
    }

    fn length(&mut self) -> Result<usize, NbtError> {
        let len = i32::from_be_bytes(self.array()?);
        usize::try_from(len).map_err(|_| NbtError::NegativeLength(len))
    }

    fn text(&mut self) -> Result<NbtText, NbtError> {
        let len = u16::from_be_bytes(self.array()?);
        Ok(NbtText(self.take(usize::from(len))?.to_vec()))
    }

    fn elements<const N: usize>(&mut self) -> Result<impl Iterator<Item = [u8; N]>, NbtError> {
        let len = self.length()?;
        let bytes = self.take(len.checked_mul(N).ok_or(NbtError::Truncated)?)?;
        let (chunks, _) = bytes.as_chunks::<N>();
        Ok(chunks.iter().copied())
    }

    fn compound(&mut self, depth: usize) -> Result<Compound, NbtError> {
        if depth > MAX_NBT_DEPTH {
            return Err(NbtError::TooDeep);
        }
        let mut entries: Vec<(NbtText, Tag)> = Vec::new();
        let mut positions: HashMap<NbtText, usize> = HashMap::new();
        loop {
            let id = self.byte()?;
            if id == END {
                return Ok(Compound { entries });
            }
            let name = self.text()?;
            let tag = self.tag(id, depth)?;
            match positions.get(&name) {
                Some(&index) => entries[index].1 = tag,
                None => {
                    positions.insert(name.clone(), entries.len());
                    entries.push((name, tag));
                }
            }
        }
    }

    fn list(&mut self, depth: usize) -> Result<TagList, NbtError> {
        if depth > MAX_NBT_DEPTH {
            return Err(NbtError::TooDeep);
        }
        let kind = self.byte()?;
        if kind > LONG_ARRAY {
            return Err(NbtError::UnknownTag(kind));
        }
        let len = self.length()?;
        if kind == END && len > 0 {
            return Err(NbtError::UntypedList);
        }
        let mut items = Vec::new();
        for _ in 0..len {
            items.push(self.tag(kind, depth)?);
        }
        Ok(TagList { kind, items })
    }

    fn tag(&mut self, id: u8, depth: usize) -> Result<Tag, NbtError> {
        Ok(match id {
            BYTE => Tag::Byte(i8::from_be_bytes(self.array()?)),
            SHORT => Tag::Short(i16::from_be_bytes(self.array()?)),
            INT => Tag::Int(i32::from_be_bytes(self.array()?)),
            LONG => Tag::Long(i64::from_be_bytes(self.array()?)),
            FLOAT => Tag::Float(f32::from_be_bytes(self.array()?)),
            DOUBLE => Tag::Double(f64::from_be_bytes(self.array()?)),
            BYTE_ARRAY => {
                let len = self.length()?;
                Tag::ByteArray(self.take(len)?.to_vec())
            }
            TEXT => Tag::Text(self.text()?),
            LIST => Tag::List(self.list(depth + 1)?),
            COMPOUND => Tag::Compound(self.compound(depth + 1)?),
            INT_ARRAY => Tag::IntArray(self.elements()?.map(i32::from_be_bytes).collect()),
            LONG_ARRAY => Tag::LongArray(self.elements()?.map(i64::from_be_bytes).collect()),
            other => return Err(NbtError::UnknownTag(other)),
        })
    }
}

fn write_text(out: &mut Vec<u8>, text: &NbtText) -> Result<(), NbtError> {
    let len = u16::try_from(text.0.len()).map_err(|_| NbtError::TextTooLong(text.0.len()))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&text.0);
    Ok(())
}

fn write_length(out: &mut Vec<u8>, len: usize) -> Result<(), NbtError> {
    let len = i32::try_from(len).map_err(|_| NbtError::TooLarge)?;
    out.extend_from_slice(&len.to_be_bytes());
    Ok(())
}

fn write_compound(out: &mut Vec<u8>, compound: &Compound, depth: usize) -> Result<(), NbtError> {
    if depth > MAX_NBT_DEPTH {
        return Err(NbtError::TooDeep);
    }
    for (name, tag) in &compound.entries {
        out.push(tag.id());
        write_text(out, name)?;
        write_tag(out, tag, depth)?;
    }
    out.push(END);
    Ok(())
}

fn write_tag(out: &mut Vec<u8>, tag: &Tag, depth: usize) -> Result<(), NbtError> {
    match tag {
        Tag::Byte(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(bytes) => {
            write_length(out, bytes.len())?;
            out.extend_from_slice(bytes);
        }
        Tag::Text(text) => write_text(out, text)?,
        Tag::List(list) => {
            if depth >= MAX_NBT_DEPTH {
                return Err(NbtError::TooDeep);
            }
            out.push(list.kind);
            write_length(out, list.items.len())?;
            for item in &list.items {
                write_tag(out, item, depth + 1)?;
            }
        }
        Tag::Compound(compound) => write_compound(out, compound, depth + 1)?,
        Tag::IntArray(values) => {
            write_length(out, values.len())?;
            for value in values {
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        Tag::LongArray(values) => {
            write_length(out, values.len())?;
            for value in values {
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
    }
    Ok(())
}

pub fn decode_nbt(bytes: &[u8]) -> Result<Compound, NbtError> {
    let mut reader = Reader { rest: bytes };
    let id = reader.byte()?;
    if id != COMPOUND {
        return Err(NbtError::RootNotCompound(id));
    }
    reader.text()?;
    reader.compound(1)
}

pub fn encode_nbt(root: &Compound) -> Result<Vec<u8>, NbtError> {
    let mut out = vec![COMPOUND, 0, 0];
    write_compound(&mut out, root, 1)?;
    if out.len() > MAX_NBT_FILE_LEN {
        return Err(NbtError::TooLarge);
    }
    Ok(out)
}

pub fn decode_network_nbt(cursor: &mut &[u8]) -> Result<Tag, NbtError> {
    let mut reader = Reader { rest: cursor };
    let id = reader.byte()?;
    let tag = reader.tag(id, 0)?;
    *cursor = reader.rest;
    Ok(tag)
}

pub fn encode_network_nbt(tag: &Tag, depth: usize, out: &mut Vec<u8>) -> Result<(), NbtError> {
    out.push(tag.id());
    write_tag(out, tag, depth)
}

pub fn decode_nbt_gzip(bytes: &[u8]) -> Result<Compound, NbtError> {
    let mut plain = Vec::new();
    GzDecoder::new(bytes)
        .take(MAX_NBT_FILE_LEN as u64 + 1)
        .read_to_end(&mut plain)
        .map_err(NbtError::Gzip)?;
    if plain.len() > MAX_NBT_FILE_LEN {
        return Err(NbtError::TooLarge);
    }
    decode_nbt(&plain)
}

pub fn encode_nbt_gzip(root: &Compound) -> Result<Vec<u8>, NbtError> {
    let plain = encode_nbt(root)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&plain).map_err(NbtError::Gzip)?;
    encoder.finish().map_err(NbtError::Gzip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Compound {
        let mut inner = Compound::new();
        inner.set("id", Tag::text("minecraft:stone"));
        inner.set("count", Tag::Int(3));
        let mut root = Compound::new();
        root.set("octet", Tag::Byte(-1));
        root.set("court", Tag::Short(-300));
        root.set("entier", Tag::Int(5023));
        root.set("long", Tag::Long(i64::MIN));
        root.set("reel", Tag::Float(0.05));
        root.set("double", Tag::Double(-62.5));
        root.set("octets", Tag::ByteArray(vec![1, 2, 255]));
        root.set("texte", Tag::text("caf\u{e9} \u{0} \u{1F600}"));
        root.set("liste", Tag::List(TagList::compounds(vec![inner])));
        root.set("entiers", Tag::IntArray(vec![1, -2, 3, -4]));
        root.set("longs", Tag::LongArray(vec![i64::MAX, 0]));
        root
    }

    #[test]
    fn bytes_match_the_documented_layout() {
        let mut root = Compound::new();
        root.set("a", Tag::Int(1));
        root.set("b", Tag::List(TagList::floats(&[1.0])));
        assert_eq!(
            encode_nbt(&root).unwrap(),
            [
                10, 0, 0, 3, 0, 1, b'a', 0, 0, 0, 1, 9, 0, 1, b'b', 5, 0, 0, 0, 1, 0x3F, 0x80, 0,
                0, 0
            ]
        );
    }

    #[test]
    fn every_type_survives_a_round_trip() {
        let root = sample();
        let plain = encode_nbt(&root).unwrap();
        assert_eq!(decode_nbt(&plain).unwrap(), root);
        assert_eq!(encode_nbt(&decode_nbt(&plain).unwrap()).unwrap(), plain);
        let packed = encode_nbt_gzip(&root).unwrap();
        assert_eq!(&packed[..2], &[0x1F, 0x8B]);
        assert_eq!(decode_nbt_gzip(&packed).unwrap(), root);
    }

    #[test]
    fn text_uses_the_modified_encoding() {
        let text = NbtText::from("\u{0}\u{1F600}");
        assert_eq!(
            text.0,
            [0xC0, 0x80, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80],
            "nul sur deux octets, paire de substitution sur six"
        );
        assert_eq!(text.to_text().as_deref(), Some("\u{0}\u{1F600}"));
        let lone = NbtText(vec![0xED, 0xA0, 0xBD]);
        assert_eq!(lone.to_text(), None);
        let mut root = Compound::new();
        root.entries.push((lone.clone(), Tag::Text(lone)));
        assert_eq!(decode_nbt(&encode_nbt(&root).unwrap()).unwrap(), root);
    }

    #[test]
    fn every_truncation_is_an_error() {
        let plain = encode_nbt(&sample()).unwrap();
        for len in 0..plain.len() {
            assert!(decode_nbt(&plain[..len]).is_err(), "coupé à {len}");
        }
        let packed = encode_nbt_gzip(&sample()).unwrap();
        for len in 0..packed.len() {
            assert!(decode_nbt_gzip(&packed[..len]).is_err(), "coupé à {len}");
        }
    }

    #[test]
    fn corrupted_bytes_never_panic() {
        let plain = encode_nbt(&sample()).unwrap();
        for index in 0..plain.len() {
            for value in [0x00, 0x0C, 0x0D, 0x7F, 0x80, 0xFF] {
                let mut broken = plain.clone();
                broken[index] = value;
                let _ = decode_nbt(&broken);
            }
        }
    }

    #[test]
    fn announced_lengths_do_not_reserve_memory() {
        let list = [10, 0, 0, 9, 0, 0, 3, 0x7F, 0xFF, 0xFF, 0xFF];
        assert!(matches!(decode_nbt(&list), Err(NbtError::Truncated)));
        let array = [10, 0, 0, 12, 0, 0, 0x7F, 0xFF, 0xFF, 0xFF];
        assert!(matches!(decode_nbt(&array), Err(NbtError::Truncated)));
        let negative = [10, 0, 0, 11, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF];
        assert!(matches!(
            decode_nbt(&negative),
            Err(NbtError::NegativeLength(-1))
        ));
        let untyped = [10, 0, 0, 9, 0, 0, 0, 0, 0, 0, 1, 0];
        assert!(matches!(decode_nbt(&untyped), Err(NbtError::UntypedList)));
    }

    #[test]
    fn nesting_is_bounded_on_both_sides() {
        let mut deepest = Compound::new();
        for _ in 1..MAX_NBT_DEPTH {
            let mut outer = Compound::new();
            outer.set("a", Tag::Compound(deepest));
            deepest = outer;
        }
        let plain = encode_nbt(&deepest).unwrap();
        assert_eq!(decode_nbt(&plain).unwrap(), deepest);
        let mut outer = Compound::new();
        outer.set("a", Tag::Compound(deepest));
        assert!(matches!(encode_nbt(&outer), Err(NbtError::TooDeep)));
        let mut bytes = vec![10, 0, 0];
        for _ in 0..100_000 {
            bytes.extend_from_slice(&[10, 0, 0]);
        }
        assert!(matches!(decode_nbt(&bytes), Err(NbtError::TooDeep)));
    }

    #[test]
    fn decompression_is_bounded() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&vec![0u8; MAX_NBT_FILE_LEN + 1]).unwrap();
        let bomb = encoder.finish().unwrap();
        assert!(matches!(decode_nbt_gzip(&bomb), Err(NbtError::TooLarge)));
        assert!(matches!(
            decode_nbt_gzip(b"pas du gzip"),
            Err(NbtError::Gzip(_))
        ));
    }

    #[test]
    fn a_repeated_key_keeps_its_last_value() {
        let bytes = [
            10, 0, 0, 1, 0, 1, b'a', 1, 1, 0, 1, b'b', 2, 1, 0, 1, b'a', 3, 0,
        ];
        let root = decode_nbt(&bytes).unwrap();
        assert_eq!(root.get("a"), Some(&Tag::Byte(3)));
        assert_eq!(root.get("b"), Some(&Tag::Byte(2)));
    }

    #[test]
    fn mixed_lists_are_refused() {
        assert!(matches!(
            TagList::new(vec![Tag::Int(1), Tag::Byte(1)]),
            Err(NbtError::MixedList)
        ));
        assert!(TagList::new(vec![Tag::Int(1), Tag::Int(2)]).is_ok());
        assert_eq!(TagList::new(Vec::new()).unwrap(), TagList::default());
    }

    #[test]
    fn numbers_are_read_across_types() {
        assert_eq!(Tag::Byte(3).as_i32(), Some(3));
        assert_eq!(Tag::Long(7).as_i32(), Some(7));
        assert_eq!(Tag::Long(i64::MAX).as_i32(), None);
        assert_eq!(Tag::Int(-60).as_f64(), Some(-60.0));
        assert_eq!(Tag::text("3").as_i32(), None);
    }
}
