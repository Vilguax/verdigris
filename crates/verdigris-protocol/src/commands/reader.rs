use super::error::Fault;
use super::suggest::Completion;

const ESCAPE: char = '\\';

#[derive(Debug, Clone, Default)]
pub struct Hint {
    pub at: usize,
    pub options: Vec<Completion>,
}

#[derive(Debug, Clone)]
pub struct Reader<'a> {
    input: &'a str,
    at: usize,
    hint: Option<Hint>,
    hinting: bool,
}

pub type Reading<T> = Result<T, Fault>;

impl<'a> Reader<'a> {
    pub fn new(input: &'a str, at: usize) -> Self {
        Reader {
            input,
            at,
            hint: None,
            hinting: false,
        }
    }

    pub fn hinting(input: &'a str, at: usize) -> Self {
        Reader {
            hinting: true,
            ..Reader::new(input, at)
        }
    }

    pub fn hint(&mut self, at: usize, options: impl FnOnce() -> Vec<Completion>) {
        if self.hinting {
            self.hint = Some(Hint {
                at,
                options: options(),
            });
        }
    }

    pub fn forget_hint(&mut self) {
        self.hint = None;
    }

    pub fn into_hint(self) -> Option<Hint> {
        self.hint
    }

    pub fn input(&self) -> &'a str {
        self.input
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn seek(&mut self, at: usize) {
        self.at = at;
    }

    pub fn rest(&self) -> &'a str {
        &self.input[self.at..]
    }

    pub fn since(&self, start: usize) -> &'a str {
        &self.input[start..self.at]
    }

    pub fn at_end(&self) -> bool {
        self.at >= self.input.len()
    }

    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub fn follows(&self, expected: char) -> bool {
        self.peek() == Some(expected)
    }

    pub fn take(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.at += next.len_utf8();
        Some(next)
    }

    pub fn accept(&mut self, expected: char) -> bool {
        let accepted = self.follows(expected);
        if accepted {
            self.at += expected.len_utf8();
        }
        accepted
    }

    pub fn expect(&mut self, expected: char) -> Reading<()> {
        if self.accept(expected) {
            return Ok(());
        }
        Err(self.fault("parsing.expected", &[&expected.to_string()]))
    }

    pub fn skip_blanks(&mut self) {
        self.take_while(is_blank);
    }

    pub fn take_while(&mut self, accepts: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let len = rest.find(|c| !accepts(c)).unwrap_or(rest.len());
        self.at += len;
        &rest[..len]
    }

    pub fn fault(&self, key: &str, args: &[&str]) -> Fault {
        Fault::with(key, args).at(self.at)
    }

    pub fn word(&mut self) -> &'a str {
        self.take_while(is_word)
    }

    pub fn until_space(&mut self) -> &'a str {
        self.take_while(|c| c != ' ')
    }

    pub fn everything(&mut self) -> &'a str {
        self.take_while(|_| true)
    }

    pub fn text(&mut self) -> Reading<String> {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => self.quoted(quote),
            _ => Ok(self.word().to_owned()),
        }
    }

    fn quoted(&mut self, quote: char) -> Reading<String> {
        self.take();
        let mut text = String::new();
        while let Some(c) = self.take() {
            if c == quote {
                return Ok(text);
            }
            if c != ESCAPE {
                text.push(c);
                continue;
            }
            let before = self.at;
            match self.take() {
                Some(c) if c == quote || c == ESCAPE => text.push(c),
                Some(c) => {
                    self.at = before;
                    return Err(self.fault("parsing.quote.escape", &[&c.to_string()]));
                }
                None => break,
            }
        }
        Err(self.fault("parsing.quote.expected.end", &[]))
    }
}

pub fn is_blank(c: char) -> bool {
    matches!(c, '\t'..='\r' | '\u{1C}'..='\u{20}')
        || c == '\u{1680}'
        || matches!(c, '\u{2000}'..='\u{200A}' if c != '\u{2007}')
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}')
}

pub fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
}

pub fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '.' | '-')
}
