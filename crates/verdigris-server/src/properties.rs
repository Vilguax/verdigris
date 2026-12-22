#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Raw(String),
    Entry {
        key: String,
        value: String,
        raw: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Properties {
    lines: Vec<Line>,
}

fn continues(line: &str) -> bool {
    line.chars().rev().take_while(|&ch| ch == '\\').count() % 2 == 1
}

fn unescape(text: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut buffer = [0u16; 2];
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            units.extend_from_slice(ch.encode_utf16(&mut buffer));
            continue;
        }
        match chars.next() {
            Some('t') => units.push(u16::from(b'\t')),
            Some('n') => units.push(u16::from(b'\n')),
            Some('r') => units.push(u16::from(b'\r')),
            Some('f') => units.push(0x0C),
            Some('u') => {
                let rest = chars.as_str();
                match rest
                    .get(..4)
                    .and_then(|digits| u16::from_str_radix(digits, 16).ok())
                {
                    Some(unit) => {
                        units.push(unit);
                        chars = rest[4..].chars();
                    }
                    None => units.push(u16::from(b'u')),
                }
            }
            Some(other) => units.extend_from_slice(other.encode_utf16(&mut buffer)),
            None => {}
        }
    }
    String::from_utf16_lossy(&units)
}

fn escape(text: &str, is_key: bool) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for (index, ch) in text.chars().enumerate() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{0C}' => out.push_str("\\f"),
            ' ' if is_key || index == 0 => out.push_str("\\ "),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn split_entry(logical: &str) -> (String, String) {
    let mut escaped = false;
    let mut key_end = logical.len();
    for (index, ch) in logical.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '=' | ':' | ' ' | '\t' | '\u{0C}' => {
                key_end = index;
                break;
            }
            _ => {}
        }
    }
    let blank = [' ', '\t', '\u{0C}'];
    let rest = logical[key_end..].trim_start_matches(blank);
    let rest = rest
        .strip_prefix(['=', ':'])
        .unwrap_or(rest)
        .trim_start_matches(blank);
    (unescape(&logical[..key_end]), unescape(rest))
}

fn entry_line(key: &str, value: &str) -> Line {
    Line::Entry {
        key: key.to_owned(),
        value: value.to_owned(),
        raw: format!("{}={}", escape(key, true), escape(value, false)),
    }
}

impl Properties {
    pub fn parse(text: &str) -> Self {
        let blank = [' ', '\t', '\u{0C}'];
        let mut lines = Vec::new();
        let mut natural = text.lines();
        while let Some(first) = natural.next() {
            let trimmed = first.trim_start_matches(blank);
            if trimmed.is_empty() || trimmed.starts_with(['#', '!']) {
                lines.push(Line::Raw(first.to_owned()));
                continue;
            }
            let mut raw = first.to_owned();
            let mut logical = trimmed.to_owned();
            while continues(&logical) {
                logical.pop();
                let Some(next) = natural.next() else {
                    break;
                };
                raw.push('\n');
                raw.push_str(next);
                logical.push_str(next.trim_start_matches(blank));
            }
            let (key, value) = split_entry(&logical);
            lines.push(Line::Entry { key, value, raw });
        }
        Properties { lines }
    }

    pub fn get(&self, wanted: &str) -> Option<&str> {
        self.lines.iter().rev().find_map(|line| match line {
            Line::Entry { key, value, .. } if key == wanted => Some(value.as_str()),
            _ => None,
        })
    }

    pub fn set(&mut self, wanted: &str, value: &str) {
        let replacement = entry_line(wanted, value);
        let existing = self
            .lines
            .iter_mut()
            .rev()
            .find(|line| matches!(line, Line::Entry { key, .. } if key == wanted));
        match existing {
            Some(line) => *line = replacement,
            None => self.lines.push(replacement),
        }
    }

    pub fn push_comment(&mut self, text: &str) {
        self.lines.push(Line::Raw(format!("#{text}")));
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            match line {
                Line::Raw(raw) | Line::Entry { raw, .. } => out.push_str(raw),
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_separators_comments_and_escapes() {
        let properties = Properties::parse(
            "#commentaire\n! autre\n\nserver-port=25565\nlevel-type=minecraft\\:flat\n\
             motd : Bonjour le monde\nchemin=C\\:\\\\jeu\na\\=b=c\\=d\naccent=caf\\u00e9\n\
             vide=\nseul\n",
        );
        assert_eq!(properties.get("server-port"), Some("25565"));
        assert_eq!(properties.get("level-type"), Some("minecraft:flat"));
        assert_eq!(properties.get("motd"), Some("Bonjour le monde"));
        assert_eq!(properties.get("chemin"), Some("C:\\jeu"));
        assert_eq!(properties.get("a=b"), Some("c=d"));
        assert_eq!(properties.get("accent"), Some("café"));
        assert_eq!(properties.get("vide"), Some(""));
        assert_eq!(properties.get("seul"), Some(""));
        assert_eq!(properties.get("#commentaire"), None);
    }

    #[test]
    fn continuation_joins_lines_and_last_duplicate_wins() {
        let properties = Properties::parse("motd=un \\\n    deux\nmotd=trois\nfin=x\\");
        assert_eq!(properties.get("motd"), Some("trois"));
        assert_eq!(properties.get("fin"), Some("x"));
        let joined = Properties::parse("motd=un \\\n    deux");
        assert_eq!(joined.get("motd"), Some("un deux"));
    }

    #[test]
    fn rewriting_keeps_comments_unknown_keys_and_order() {
        let text = "#en-tete\nfoo=bar\nwhite-list=false\n\n# note\nmotd=a\\:b\n";
        let mut properties = Properties::parse(text);
        assert_eq!(properties.render(), text);
        properties.set("white-list", "true");
        properties.set("level-type", "minecraft:normal");
        assert_eq!(
            properties.render(),
            "#en-tete\nfoo=bar\nwhite-list=true\n\n# note\nmotd=a\\:b\n\
             level-type=minecraft\\:normal\n"
        );
    }

    #[test]
    fn written_values_read_back_identically() {
        for value in [
            "",
            " espace devant",
            "a=b:c#d!e",
            "C:\\dossier\\",
            "ligne\nsuite\t",
            "é€😀",
        ] {
            let mut properties = Properties::default();
            properties.set("cle a", value);
            let reread = Properties::parse(&properties.render());
            assert_eq!(reread.get("cle a"), Some(value), "valeur {value:?}");
        }
    }

    #[test]
    fn broken_unicode_escape_does_not_panic() {
        assert_eq!(Properties::parse("a=\\u12").get("a"), Some("u12"));
        assert_eq!(Properties::parse("a=\\u12é4").get("a"), Some("u12é4"));
        assert_eq!(
            Properties::parse("a=\\ud83d\\ude00").get("a"),
            Some("\u{1F600}")
        );
    }
}
