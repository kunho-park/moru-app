//! Borrowed spans over JSON and the SNBT used by commands since Java 1.21.5.
//! No part of a document is serialized back except the selected string tokens.

use std::{borrow::Cow, fmt::Write, ops::Range};

use serde_json::value::RawValue;

pub(super) type Parse<T> = Result<T, &'static str>;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Json,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Object,
    List,
    String,
    Other,
}

#[derive(Clone, Copy)]
pub(super) struct Value<'a> {
    raw: &'a str,
    syntax: Syntax,
    pub(super) start: usize,
    pub(super) kind: Kind,
}

pub(super) fn parse_command(source: &str, base: usize) -> Parse<Value<'_>> {
    let mut reader = Reader {
        rest: source,
        at: base,
        syntax: Syntax::Command,
    };
    let value = reader.value(0)?;
    if !reader.rest.trim_ascii().is_empty() {
        return Err("unexpected text after the component");
    }
    Ok(value)
}

pub(super) fn parse_advancement(source: &str, base: usize) -> Result<Value<'_>, String> {
    // Advancement components remain inline JSON, even in Java 1.21.5+.
    let raw = serde_json::from_str::<&RawValue>(source)
        .map_err(|error| format!("invalid advancement JSON: {error}"))?
        .get();
    if !raw.starts_with('{') {
        return Err("advancement JSON is not an object".into());
    }
    let start = base + source.len() - source.trim_ascii_start().len();
    Ok(Value {
        raw,
        syntax: Syntax::Json,
        start,
        kind: Kind::Object,
    })
}

impl<'a> Value<'a> {
    pub(super) fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]> {
        let mut result = [None; N];
        if self.kind == Kind::Object {
            self.inside().series(b'}', |reader| {
                let (key, value) = reader.field(0)?;
                if let Some(key) = string(key, self.syntax)?
                    && let Some(index) = names.iter().position(|name| *name == key.as_ref())
                {
                    result[index] = Some(value);
                }
                Ok(())
            })?;
        }
        Ok(result)
    }

    pub(super) fn items(self, mut visit: impl FnMut(Self) -> Parse<()>) -> Parse<()> {
        if self.kind == Kind::List {
            self.inside()
                .series(b']', |reader| visit(reader.value(0)?))?;
        }
        Ok(())
    }

    pub(super) fn text(self) -> Parse<Option<Cow<'a, str>>> {
        if self.kind == Kind::String {
            string(self.raw, self.syntax)
        } else {
            Ok(None)
        }
    }

    pub(super) fn range(self) -> Range<usize> {
        self.start..self.start + self.raw.len()
    }

    /// Leave the last character for the final physical line of a continued token.
    pub(super) fn write_head(self, output: &mut String, text: &str) -> char {
        let quote = match self.raw.as_bytes()[0] {
            b'\'' => '\'',
            b'"' => '"',
            _ if is_bare_string(text) && text.bytes().all(word_byte) => {
                let last = text.len() - 1;
                output.push_str(&text[..last]);
                return char::from(text.as_bytes()[last]);
            }
            _ => '\'',
        };
        output.push(quote);
        let mut copied = 0;
        for (at, ch) in text.char_indices() {
            if ch != quote && ch != '\\' && ch > '\u{1f}' {
                continue;
            }
            output.push_str(&text[copied..at]);
            match ch {
                '\\' | '"' | '\'' => {
                    output.push('\\');
                    output.push(ch);
                }
                '\u{8}' => output.push_str("\\b"),
                '\u{c}' => output.push_str("\\f"),
                '\n' => output.push_str("\\n"),
                '\r' => output.push_str("\\r"),
                '\t' => output.push_str("\\t"),
                _ => write!(output, "\\u{:04x}", ch as u32).expect("writing to a String"),
            }
            copied = at + ch.len_utf8();
        }
        output.push_str(&text[copied..]);
        quote
    }

    fn inside(self) -> Reader<'a> {
        Reader {
            rest: &self.raw[1..],
            at: self.start + 1,
            syntax: self.syntax,
        }
    }
}

struct Reader<'a> {
    rest: &'a str,
    at: usize,
    syntax: Syntax,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> &'a str {
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        self.at += len;
        head
    }

    fn space(&mut self) {
        let trimmed = self.rest.trim_ascii_start();
        self.at += self.rest.len() - trimmed.len();
        self.rest = trimmed;
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        if self.rest.as_bytes().first() == Some(&byte) {
            self.take(1);
            true
        } else {
            false
        }
    }

    fn series(&mut self, end: u8, mut next: impl FnMut(&mut Self) -> Parse<()>) -> Parse<()> {
        if self.eat(end) {
            return Ok(());
        }
        loop {
            next(self)?;
            if self.eat(end) {
                return Ok(());
            }
            if !self.eat(b',') {
                return Err("expected a comma or closing delimiter");
            }
            if self.syntax == Syntax::Command && self.eat(end) {
                return Ok(());
            }
        }
    }

    fn field(&mut self, depth: usize) -> Parse<(&'a str, Value<'a>)> {
        self.space();
        let key = match self.rest.as_bytes().first() {
            Some(b'"' | b'\'') => self.quoted()?,
            _ if self.syntax == Syntax::Command => self.word()?,
            _ => return Err("expected a JSON field name"),
        };
        if !self.eat(b':') {
            return Err("expected a colon after a field name");
        }
        Ok((key, self.value(depth)?))
    }

    fn value(&mut self, depth: usize) -> Parse<Value<'a>> {
        if depth > MAX_DEPTH {
            return Err("component nesting exceeds 128 levels");
        }
        self.space();
        let original = self.rest;
        let start = self.at;
        let kind = match original.as_bytes().first() {
            Some(b'{') => {
                self.take(1);
                self.series(b'}', |reader| reader.field(depth + 1).map(|_| ()))?;
                Kind::Object
            }
            Some(b'[') => {
                self.take(1);
                self.space();
                let typed = self.syntax == Syntax::Command
                    && matches!(self.rest.as_bytes().first(), Some(b'B' | b'I' | b'L'))
                    && self.rest[1..].trim_ascii_start().starts_with(';');
                if typed {
                    self.take(1);
                    self.eat(b';');
                }
                self.series(b']', |reader| reader.value(depth + 1).map(|_| ()))?;
                if typed { Kind::Other } else { Kind::List }
            }
            Some(b'"' | b'\'') => {
                self.quoted()?;
                Kind::String
            }
            _ => {
                let word = self.word()?;
                if self.syntax == Syntax::Command
                    && matches!(word, "bool" | "uuid")
                    && self.rest.trim_ascii_start().starts_with('(')
                {
                    self.eat(b'(');
                    self.value(depth + 1)?;
                    if !self.eat(b')') {
                        return Err("expected the end of an SNBT operation");
                    }
                    Kind::Other
                } else if self.syntax == Syntax::Command && is_bare_string(word) {
                    Kind::String
                } else {
                    Kind::Other
                }
            }
        };
        Ok(Value {
            raw: &original[..self.at - start],
            syntax: self.syntax,
            start,
            kind,
        })
    }

    fn quoted(&mut self) -> Parse<&'a str> {
        let len = quoted_len(self.rest.as_bytes()).ok_or("unterminated quoted string")?;
        Ok(self.take(len))
    }

    fn word(&mut self) -> Parse<&'a str> {
        let len = self
            .rest
            .bytes()
            .take_while(|byte| word_byte(*byte))
            .count();
        if len == 0 {
            Err("expected a component value")
        } else {
            Ok(self.take(len))
        }
    }
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'+' | b'-')
}

fn is_bare_string(word: &str) -> bool {
    word.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        && !word.eq_ignore_ascii_case("true")
        && !word.eq_ignore_ascii_case("false")
}

pub(super) fn quoted_len(bytes: &[u8]) -> Option<usize> {
    let quote = *bytes.first()?;
    let mut at = 1;
    loop {
        let byte = *bytes.get(at)?;
        at += 1;
        if byte == quote {
            return Some(at);
        }
        if byte == b'\\' {
            at += 1;
        }
    }
}

fn string(raw: &str, syntax: Syntax) -> Parse<Option<Cow<'_, str>>> {
    let quote = raw.as_bytes()[0];
    if !matches!(quote, b'"' | b'\'') {
        return Ok(Some(Cow::Borrowed(raw)));
    }
    let body = &raw[1..raw.len() - 1];
    let Some((before, _)) = body.split_once('\\') else {
        return Ok(Some(Cow::Borrowed(body)));
    };
    if quote == b'"' {
        // This also decodes JSON surrogate pairs in older commands.
        match serde_json::from_str::<String>(raw) {
            Ok(decoded) => return Ok(Some(Cow::Owned(decoded))),
            Err(_) if syntax == Syntax::Json => return Err("invalid JSON string escape"),
            Err(_) => {}
        }
    }
    let mut decoded = String::with_capacity(body.len());
    decoded.push_str(before);
    let mut rest = &body[before.len()..];
    while let Some(escape) = rest.strip_prefix('\\') {
        let mut chars = escape.chars();
        let code = chars.next().ok_or("incomplete SNBT escape")?;
        rest = chars.as_str();
        let ch = match code {
            '\'' | '"' | '\\' => code,
            'b' => '\u{8}',
            's' => ' ',
            't' => '\t',
            'n' => '\n',
            'f' => '\u{c}',
            'r' => '\r',
            'x' | 'u' | 'U' => {
                let len = match code {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let hex = rest
                    .get(..len)
                    .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or("invalid SNBT Unicode escape")?;
                rest = &rest[len..];
                let number =
                    u32::from_str_radix(hex, 16).map_err(|_| "invalid SNBT Unicode escape")?;
                let Some(ch) = char::from_u32(number) else {
                    return Ok(None);
                };
                ch
            }
            // Named escapes use Java's Unicode name table. Don't hand an
            // invented decoding to the translator or rewrite this literal.
            'N' => return Ok(None),
            _ => return Err("invalid SNBT string escape"),
        };
        decoded.push(ch);
        let end = rest.find('\\').unwrap_or(rest.len());
        decoded.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    Ok(Some(Cow::Owned(decoded)))
}
