use super::error::Fault;
use super::reader::{Reader, Reading, is_word};
use super::snbt_number::{Integral, Suffix};
use super::suggest::Completion;
use crate::nbtfile::{Compound, MAX_NBT_DEPTH, Tag, TagList};

const EXPECTED_WORD: &str = "snbt.parser.expected_unquoted_string";
const BAD_ELEMENT: &str = "snbt.parser.invalid_array_element_type";
const TOO_DEEP: &str = "arguments.nbtpath.too_deep";
const MAX_CODE_POINT: u32 = 0x10_FFFF;

pub(super) struct Grammar<'r, 'a> {
    pub(super) reader: &'r mut Reader<'a>,
    furthest: Option<Fault>,
    too_deep: bool,
}

enum ArrayKind {
    Bytes,
    Longs,
    Ints,
}

pub fn tag(reader: &mut Reader) -> Reading<Tag> {
    let mut grammar = Grammar {
        reader,
        furthest: None,
        too_deep: false,
    };
    match grammar.value(0) {
        Some(tag) => Ok(tag),
        None if grammar.too_deep => Err(Fault::new(TOO_DEEP)),
        None => {
            let end = grammar.reader.at();
            Err(grammar
                .furthest
                .unwrap_or_else(|| Fault::new(EXPECTED_WORD).at(end)))
        }
    }
}

pub fn compound(reader: &mut Reader) -> Reading<Compound> {
    match tag(reader)? {
        Tag::Compound(compound) => Ok(compound),
        _ => Err(reader.fault("argument.nbt.expected.compound", &[])),
    }
}

pub fn word_flag(word: &str) -> Option<bool> {
    if word.eq_ignore_ascii_case("true") {
        Some(true)
    } else if word.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

impl Grammar<'_, '_> {
    pub(super) fn note(&mut self, at: usize, fault: impl FnOnce() -> Fault) {
        let further = self
            .furthest
            .as_ref()
            .is_none_or(|known| known.at.is_none_or(|known| at > known));
        if further {
            self.furthest = Some(fault().at(at));
        }
    }

    pub(super) fn note_here(&mut self, key: &str, args: &[&str]) {
        self.note(self.reader.at(), || Fault::with(key, args));
    }

    pub(super) fn literal(&mut self, expected: char) -> bool {
        let start = self.reader.at();
        self.reader.skip_blanks();
        if self.reader.accept(expected) {
            return true;
        }
        self.note(self.reader.at(), || Fault::literal(&expected.to_string()));
        self.reader.seek(start);
        false
    }

    pub(super) fn either_case(&mut self, letter: char) -> bool {
        let start = self.reader.at();
        self.reader.skip_blanks();
        if self.reader.accept(letter) || self.reader.accept(letter.to_ascii_uppercase()) {
            return true;
        }
        let shown = format!("{letter}|{}", letter.to_ascii_uppercase());
        self.note(self.reader.at(), || Fault::literal(&shown));
        self.reader.seek(start);
        false
    }

    fn value(&mut self, depth: usize) -> Option<Tag> {
        let start = self.reader.at();
        let value = self.element(depth);
        if value.is_none() {
            self.reader.seek(start);
        }
        value
    }

    fn element(&mut self, depth: usize) -> Option<Tag> {
        if depth > MAX_NBT_DEPTH {
            self.too_deep = true;
            return None;
        }
        self.reader.skip_blanks();
        match self.reader.peek() {
            Some('0'..='9' | '+' | '-' | '.') => {
                let start = self.reader.at();
                if let Some(number) = self.number() {
                    return Some(number);
                }
                self.reader.seek(start);
                self.word_or_call(depth)
            }
            Some('"' | '\'') => self.quoted().map(|text| Tag::text(&text)),
            Some('[') => {
                self.reader.take();
                self.list(depth)
            }
            Some('{') => {
                self.reader.take();
                self.fields(depth).map(Tag::Compound)
            }
            _ => self.word_or_call(depth),
        }
    }

    fn unquoted(&mut self) -> Option<String> {
        self.reader.skip_blanks();
        let word = self.reader.take_while(is_word);
        if word.is_empty() {
            self.note_here(EXPECTED_WORD, &[]);
            return None;
        }
        Some(word.to_owned())
    }

    fn word_or_call(&mut self, depth: usize) -> Option<Tag> {
        self.reader.skip_blanks();
        let start = self.reader.at();
        let word = self.unquoted()?;
        if self.literal('(') {
            return self.call(&word, depth);
        }
        if word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')) {
            self.note(start, || Fault::new("snbt.parser.invalid_unquoted_start"));
            return None;
        }
        Some(match word_flag(&word) {
            Some(flag) => Tag::Byte(i8::from(flag)),
            None => Tag::text(&word),
        })
    }

    fn call(&mut self, name: &str, depth: usize) -> Option<Tag> {
        let mut arguments = Vec::new();
        while let Some(argument) = self.value(depth + 1) {
            arguments.push(argument);
            if !self.literal(',') {
                break;
            }
        }
        if !self.literal(')') {
            return None;
        }
        match (name, arguments.as_slice()) {
            ("bool", [argument]) => {
                let flag = argument.as_f64().map(|value| value != 0.0);
                if flag.is_none() {
                    self.note_here("snbt.parser.expected_number_or_boolean", &[]);
                }
                flag.map(|flag| Tag::Byte(i8::from(flag)))
            }
            ("uuid", [argument]) => {
                let uuid = argument.as_text().and_then(|text| lenient_uuid(&text));
                if uuid.is_none() {
                    self.note_here("snbt.parser.expected_string_uuid", &[]);
                }
                uuid.map(|uuid| Tag::IntArray(uuid_ints(uuid).to_vec()))
            }
            _ => {
                let shown = format!("{name}/{}", arguments.len());
                self.note_here("snbt.parser.no_such_operation", &[&shown]);
                None
            }
        }
    }

    fn list(&mut self, depth: usize) -> Option<Tag> {
        let start = self.reader.at();
        for (letter, kind) in [
            ('B', ArrayKind::Bytes),
            ('L', ArrayKind::Longs),
            ('I', ArrayKind::Ints),
        ] {
            if self.literal(letter) {
                if self.literal(';') {
                    return self.array(&kind);
                }
                break;
            }
        }
        self.reader.seek(start);
        let mut items = Vec::new();
        while let Some(item) = self.value(depth + 1) {
            items.push(item);
            if !self.literal(',') {
                break;
            }
        }
        if self.too_deep {
            return None;
        }
        self.literal(']')
            .then(|| Tag::List(TagList::wrapping(items)))
    }

    fn array(&mut self, kind: &ArrayKind) -> Option<Tag> {
        let mut items: Vec<Integral> = Vec::new();
        loop {
            let start = self.reader.at();
            let Some(item) = self.integral() else {
                self.reader.seek(start);
                break;
            };
            items.push(item);
            if !self.literal(',') {
                break;
            }
        }
        if !self.literal(']') {
            return None;
        }
        match kind {
            ArrayKind::Bytes => {
                let bytes = self.elements(&items, Suffix::Byte, |_| false)?;
                Some(Tag::ByteArray(bytes.iter().map(|&b| b as u8).collect()))
            }
            ArrayKind::Ints => {
                let ints = self.elements(&items, Suffix::Int, |suffix| {
                    matches!(suffix, Suffix::Byte | Suffix::Short)
                })?;
                Some(Tag::IntArray(ints.iter().map(|&int| int as i32).collect()))
            }
            ArrayKind::Longs => self
                .elements(&items, Suffix::Long, |_| true)
                .map(Tag::LongArray),
        }
    }

    fn elements(
        &mut self,
        items: &[Integral],
        default: Suffix,
        widens: impl Fn(Suffix) -> bool,
    ) -> Option<Vec<i64>> {
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let suffix = item.suffix.unwrap_or(default);
            if suffix != default && !widens(suffix) {
                self.note_here(BAD_ELEMENT, &[]);
                return None;
            }
            match item.value(suffix) {
                Ok(value) => values.push(value),
                Err(fault) => {
                    self.note(self.reader.at(), || fault);
                    return None;
                }
            }
        }
        Some(values)
    }

    fn fields(&mut self, depth: usize) -> Option<Compound> {
        let mut fields = Compound::new();
        while let Some(key) = self.key() {
            if !self.literal(':') {
                return None;
            }
            let value = self.value(depth + 1)?;
            if key.is_empty() {
                self.note_here("snbt.parser.empty_key", &[]);
                return None;
            }
            fields.set(&key, value);
            if !self.literal(',') {
                break;
            }
        }
        self.literal('}').then_some(fields)
    }

    fn key(&mut self) -> Option<String> {
        self.reader.skip_blanks();
        let start = self.reader.at();
        self.reader
            .hint(start, || ["\"", "'", "}"].map(Completion::plain).into());
        for quote in ['"', '\''] {
            if self.reader.follows(quote) {
                return self.quoted();
            }
            self.note(start, || Fault::literal(&quote.to_string()));
        }
        let key = self.unquoted();
        if key.is_some() {
            self.reader.forget_hint();
        }
        key
    }

    fn quoted(&mut self) -> Option<String> {
        self.reader.forget_hint();
        let quote = self.reader.take()?;
        let mut units: Vec<u16> = Vec::new();
        let mut buffer = [0; 2];
        loop {
            let run = self.reader.take_while(|c| c != quote && c != '\\');
            units.extend(run.encode_utf16());
            match self.reader.take() {
                Some(c) if c == quote => return Some(String::from_utf16_lossy(&units)),
                Some(_) => {
                    let escaped = self.escape()?;
                    units.extend_from_slice(match char::from_u32(escaped) {
                        Some(c) => c.encode_utf16(&mut buffer),
                        None => {
                            buffer[0] = escaped as u16;
                            &buffer[..1]
                        }
                    });
                }
                None => {
                    self.note_here("snbt.parser.invalid_string_contents", &[]);
                    return None;
                }
            }
        }
    }

    fn escape(&mut self) -> Option<u32> {
        self.reader.skip_blanks();
        let start = self.reader.at();
        let escaped = match self.reader.take() {
            Some('b') => 0x08,
            Some('s') => 0x20,
            Some('t') => 0x09,
            Some('n') => 0x0A,
            Some('f') => 0x0C,
            Some('r') => 0x0D,
            Some(c @ ('\\' | '\'' | '"')) => u32::from(c),
            Some('x') => return self.code_point(2),
            Some('u') => return self.code_point(4),
            Some('U') => return self.code_point(8),
            Some('N') => {
                if self.literal('{') {
                    self.reader
                        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-'));
                    if self.literal('}') {
                        self.note_here("snbt.parser.invalid_character_name", &[]);
                    }
                }
                return None;
            }
            _ => {
                self.note(start, || Fault::literal("b"));
                return None;
            }
        };
        Some(escaped)
    }

    fn code_point(&mut self, len: usize) -> Option<u32> {
        let start = self.reader.at();
        let digits = self
            .reader
            .rest()
            .bytes()
            .take(len)
            .take_while(u8::is_ascii_hexdigit)
            .count();
        if digits < len {
            self.note_here("snbt.parser.expected_hex_escape", &[&len.to_string()]);
            return None;
        }
        self.reader.seek(start + len);
        let point = u32::from_str_radix(self.reader.since(start), 16).ok()?;
        if point > MAX_CODE_POINT {
            let shown = format!("U+{point:08X}");
            self.note_here("snbt.parser.invalid_codepoint", &[&shown]);
            return None;
        }
        Some(point)
    }
}

pub fn uuid_ints(uuid: u128) -> [i32; 4] {
    [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32)
}

pub fn lenient_uuid(text: &str) -> Option<u128> {
    const LENGTHS: [u32; 5] = [32, 16, 16, 16, 48];
    const MAX_LEN: usize = 36;
    if text.len() > MAX_LEN {
        return None;
    }
    let mut parts = text.split('-');
    let mut uuid = 0u128;
    for bits in LENGTHS {
        let part = parts.next().filter(|part| !part.starts_with('+'))?;
        let value = u128::from(i64::from_str_radix(part, 16).ok()? as u64);
        uuid = (uuid << bits) | (value & ((1u128 << bits) - 1));
    }
    parts.next().is_none().then_some(uuid)
}

pub fn write(tag: &Tag) -> String {
    let mut out = String::new();
    write_tag(tag, &mut out);
    out
}

fn write_tag(tag: &Tag, out: &mut String) {
    use super::numbers::{double_text, float_text};
    match tag {
        Tag::Byte(value) => out.push_str(&format!("{value}b")),
        Tag::Short(value) => out.push_str(&format!("{value}s")),
        Tag::Int(value) => out.push_str(&value.to_string()),
        Tag::Long(value) => out.push_str(&format!("{value}L")),
        Tag::Float(value) => out.push_str(&(float_text(*value) + "f")),
        Tag::Double(value) => out.push_str(&(double_text(*value) + "d")),
        Tag::Text(text) => write_quoted(&text.to_text().unwrap_or_default(), out),
        Tag::ByteArray(bytes) => {
            write_array("B", bytes.iter().map(|&b| format!("{}B", b as i8)), out);
        }
        Tag::IntArray(ints) => write_array("I", ints.iter().map(i32::to_string), out),
        Tag::LongArray(longs) => {
            write_array("L", longs.iter().map(|long| format!("{long}L")), out);
        }
        Tag::List(_) => {
            out.push('[');
            for (index, item) in tag.as_list().unwrap_or_default().iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_tag(item.unwrapped(), out);
            }
            out.push(']');
        }
        Tag::Compound(fields) => {
            let mut named: Vec<(String, &Tag)> = fields
                .iter()
                .map(|(name, value)| (name.to_text().unwrap_or_default(), value))
                .collect();
            named.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (index, (name, value)) in named.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                if is_plain_key(name) {
                    out.push_str(name);
                } else {
                    write_quoted(name, out);
                }
                out.push(':');
                write_tag(value, out);
            }
            out.push('}');
        }
    }
}

fn is_plain_key(name: &str) -> bool {
    let starts = |c: char| c.is_ascii_alphabetic() || c == '_';
    word_flag(name).is_none() && name.starts_with(starts) && name.chars().all(is_word)
}

fn write_array(kind: &str, items: impl Iterator<Item = String>, out: &mut String) {
    out.push_str(&format!("[{kind};{}]", items.collect::<Vec<_>>().join(",")));
}

fn write_quoted(text: &str, out: &mut String) {
    let quote = match text.chars().find(|c| matches!(c, '"' | '\'')) {
        Some('"') => '\'',
        _ => '"',
    };
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c < ' ' => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push(quote);
}
