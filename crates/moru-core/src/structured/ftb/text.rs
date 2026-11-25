//! Read container boundaries to get editable byte ranges. JSON5 strings,
//! literals and identifier rules come from `json5`; an ordinary SNBT parser
//! would reject FTB's comma-free containers and `#` comments.

use super::{BorrowedText, Format, KeyPath, MAX_DEPTH};
use std::{borrow::Cow, ops::Range};

pub(super) fn visit<'a>(
    bytes: &'a [u8],
    format: Format,
    visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
) -> Result<(), String> {
    let source =
        std::str::from_utf8(bytes).map_err(|error| format!("invalid FTB Quests UTF-8: {error}"))?;
    let offset = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut reader = Reader {
        source,
        offset,
        format,
    };
    reader.trivia()?;
    if format != Format::Json5 && reader.peek() != Some(b'{') {
        return Err(reader.error("expected a compound root"));
    }
    reader.value(&mut KeyPath::default(), 0, visit)?;
    reader.trivia()?;
    if reader.offset != source.len() {
        return Err(reader.error("unexpected data after root"));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Compound,
    List,
    ByteArray,
    IntArray,
    LongArray,
    String,
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    End,
}

impl Kind {
    fn is_number(self) -> bool {
        matches!(
            self,
            Self::Byte | Self::Short | Self::Int | Self::Long | Self::Float | Self::Double
        )
    }
}

struct Reader<'a> {
    source: &'a str,
    offset: usize,
    format: Format,
}

impl<'a> Reader<'a> {
    fn error(&self, reason: &str) -> String {
        let format = if self.format == Format::Json5 {
            "JSON5"
        } else {
            "SNBT"
        };
        format!(
            "invalid FTB Quests {format} at byte {}: {reason}",
            self.offset
        )
    }

    fn tail(&self) -> &'a str {
        &self.source[self.offset..]
    }

    fn peek(&self) -> Option<u8> {
        self.tail().as_bytes().first().copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.offset += 1;
            true
        } else {
            false
        }
    }

    fn consume_while(&mut self, mut predicate: impl FnMut(char) -> bool) -> &'a str {
        let start = self.offset;
        self.offset += self
            .tail()
            .chars()
            .take_while(|&c| predicate(c))
            .map(char::len_utf8)
            .sum::<usize>();
        &self.source[start..self.offset]
    }

    fn snbt_word(&mut self) -> &'a str {
        let legacy = self.format == Format::LegacySnbt;
        self.consume_while(|c| {
            matches!(c, '.' | '_' | '-' | '+')
                || if legacy {
                    c.is_ascii_alphanumeric()
                } else {
                    c.is_alphanumeric() || c == '∞'
                }
        })
    }

    fn trivia(&mut self) -> Result<bool, String> {
        let start = self.offset;
        loop {
            if self.format == Format::Json5 {
                self.consume_while(json5::char::is_json5_whitespace);
            } else {
                self.consume_while(char::is_whitespace);
            }
            let tail = self.tail();
            if (self.format != Format::LegacySnbt && tail.starts_with("//"))
                || (matches!(self.format, Format::Snbt | Format::SnbtLocale)
                    && tail.starts_with('#'))
            {
                self.offset += tail
                    .find(json5::char::is_json5_line_terminator)
                    .unwrap_or(tail.len());
            } else if self.format == Format::Json5
                && let Some(comment) = tail.strip_prefix("/*")
            {
                self.offset += 4 + comment
                    .find("*/")
                    .ok_or_else(|| self.error("unterminated comment"))?;
            } else {
                return Ok(self.offset != start);
            }
        }
    }

    fn key(&mut self) -> Result<Cow<'a, str>, String> {
        if matches!(self.peek(), Some(b'\'' | b'"')) {
            let (_, text) = self.quoted()?;
            if self.format == Format::LegacySnbt && text.is_empty() {
                return Err(self.error("expected a non-empty compound key"));
            }
            return Ok(text);
        }
        if self.format != Format::Json5 {
            let key = self.snbt_word();
            if key.is_empty() {
                return Err(self.error("expected a compound key"));
            }
            return Ok(Cow::Borrowed(key));
        }
        let key = self.consume_while(|c| c == '\\' || json5::char::is_json5_identifier(c));
        if key.contains('\\') {
            // Let the same JSON5 decoder validate escaped IdentifierNames,
            // including the distinction between identifier start and part.
            let singleton = format!("{{{key}:null}}");
            let map: indexmap::IndexMap<String, ()> = json5::from_str(&singleton)
                .map_err(|_| self.error("invalid escaped identifier"))?;
            return map
                .into_keys()
                .next()
                .map(Cow::Owned)
                .ok_or_else(|| self.error("expected an object key"));
        }
        if !key.starts_with(json5::char::is_json5_identifier_start) {
            return Err(self.error("expected an object key"));
        }
        Ok(Cow::Borrowed(key))
    }

    fn quoted(&mut self) -> Result<(Range<usize>, Cow<'a, str>), String> {
        let start = self.offset;
        let quote = char::from(self.source.as_bytes()[start]);
        let legacy = self.format == Format::LegacySnbt;
        if legacy && quote != '"' {
            return Err(self.error("legacy SNBT requires double quotes"));
        }
        let mut escaped = false;
        for (offset, c) in self.source[start + 1..].char_indices() {
            if c == quote && !escaped {
                let end = start + offset + 2;
                let raw = &self.source[start..end];
                let text = if self.format == Format::Json5 {
                    let BorrowedText(text) =
                        json5::from_str(raw).map_err(|_| self.error("invalid string literal"))?;
                    text
                } else {
                    decode_snbt_string(&raw[1..raw.len() - 1], quote)
                };
                self.offset = end;
                return Ok((start..end, text));
            }
            if legacy && escaped && !matches!(c, '\\' | '"') {
                return Err(self.error("invalid legacy SNBT escape"));
            }
            if self.format != Format::Json5 && matches!(c, '\n' | '\r') {
                return Err(self.error("line break in quoted string"));
            }
            escaped = c == '\\' && !escaped;
        }
        Err(self.error("unterminated string literal"))
    }

    fn value(
        &mut self,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<Kind, String> {
        if depth > MAX_DEPTH {
            return Err(self.error("nesting exceeds 64 levels"));
        }
        match self.peek() {
            Some(b'{') => self.object(path, depth, visit),
            Some(b'[') => self.list(path, depth, visit),
            Some(b'\'' | b'"') => {
                let (span, text) = self.quoted()?;
                visit(&path.0, text, span)?;
                Ok(Kind::String)
            }
            _ if self.format != Format::Json5 => {
                let start = self.offset;
                let raw = self.snbt_word();
                let kind = snbt_kind(raw, self.format == Format::LegacySnbt)
                    .ok_or_else(|| self.error("invalid SNBT value"))?;
                if kind == Kind::String {
                    visit(&path.0, Cow::Borrowed(raw), start..self.offset)?;
                }
                Ok(kind)
            }
            _ => {
                let raw = self.consume_while(|c| {
                    !json5::char::is_json5_whitespace(c)
                        && !matches!(c, '[' | ']' | '{' | '}' | ',' | ':' | '/')
                });
                json5::from_str::<serde::de::IgnoredAny>(raw)
                    .map_err(|_| self.error("invalid JSON5 value"))?;
                Ok(Kind::End) // JSON5 scalars do not need an NBT type.
            }
        }
    }

    fn object(
        &mut self,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<Kind, String> {
        self.offset += 1;
        self.trivia()?;
        if !self.eat(b'}') {
            loop {
                let key = self.key()?;
                self.trivia()?;
                if !(self.eat(b':')
                    || (matches!(self.format, Format::Snbt | Format::SnbtLocale) && self.eat(b'=')))
                {
                    return Err(self.error("expected ':' after a key"));
                }
                self.trivia()?;
                path.field(&key, |path| self.value(path, depth + 1, visit))?;
                if self.finished_item(b'}')? {
                    break;
                }
            }
        }
        Ok(Kind::Compound)
    }

    fn list(
        &mut self,
        path: &mut KeyPath,
        depth: usize,
        visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
    ) -> Result<Kind, String> {
        self.offset += 1;
        let start = self.offset;
        self.trivia()?;
        if self.format != Format::Json5
            && (self.format != Format::LegacySnbt || self.offset == start)
            && let Some(kind) = self.array_kind()?
        {
            self.typed_array(kind)?;
            return Ok(kind);
        }
        let mut element_kind = None;
        if !self.eat(b']') {
            for index in 0.. {
                let kind = path.element(index, |path| self.value(path, depth + 1, visit))?;
                if self.format != Format::Json5
                    && (kind == Kind::End || *element_kind.get_or_insert(kind) != kind)
                {
                    return Err(self.error("SNBT list elements must have the same tag type"));
                }
                if self.finished_item(b']')? {
                    break;
                }
            }
        }
        Ok(Kind::List)
    }

    fn array_kind(&mut self) -> Result<Option<Kind>, String> {
        let legacy = self.format == Format::LegacySnbt;
        let kind = match self.peek() {
            Some(b'B') => Kind::ByteArray,
            Some(b'I') => Kind::IntArray,
            Some(b'L') => Kind::LongArray,
            Some(b'b') if !legacy => Kind::ByteArray,
            Some(b'i') if !legacy => Kind::IntArray,
            Some(b'l') if !legacy => Kind::LongArray,
            _ => return Ok(None),
        };
        let start = self.offset;
        self.offset += 1;
        if !legacy {
            self.trivia()?;
        }
        if self.eat(b';') {
            self.trivia()?;
            return Ok(Some(kind));
        }
        self.offset = start;
        Ok(None)
    }

    fn typed_array(&mut self, kind: Kind) -> Result<(), String> {
        if !self.eat(b']') {
            loop {
                let raw = self.snbt_word();
                let legacy = self.format == Format::LegacySnbt;
                let element = snbt_kind(raw, legacy);
                let valid = if legacy {
                    match kind {
                        // The legacy FTB loader tolerates unsuffixed positive
                        // byte and long entries, which the vanilla reader doesn't.
                        Kind::ByteArray => {
                            element == Some(Kind::Byte)
                                || (raw.bytes().all(|b| b.is_ascii_digit())
                                    && raw.parse::<i8>().is_ok())
                        }
                        Kind::IntArray => element == Some(Kind::Int),
                        Kind::LongArray => {
                            element == Some(Kind::Long)
                                || (raw.bytes().all(|b| b.is_ascii_digit())
                                    && raw.parse::<i64>().is_ok())
                        }
                        _ => unreachable!("typed array tag"),
                    }
                } else {
                    element.is_some_and(Kind::is_number)
                };
                if !valid {
                    return Err(self.error("invalid numeric type in SNBT typed array"));
                }
                if self.finished_item(b']')? {
                    break;
                }
            }
        }
        Ok(())
    }

    fn finished_item(&mut self, close: u8) -> Result<bool, String> {
        let separated = self.trivia()?;
        if self.eat(close) {
            return Ok(true);
        }
        if self.eat(b',') {
            self.trivia()?;
            return Ok(self.eat(close));
        }
        if matches!(self.format, Format::Snbt | Format::SnbtLocale) && separated {
            return Ok(false);
        }
        Err(self.error("expected a separator or end of collection"))
    }
}

fn snbt_kind(text: &str, legacy: bool) -> Option<Kind> {
    let (last, body) = text.as_bytes().split_last()?;
    if legacy && (text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false")) {
        return Some(Kind::Byte);
    }
    match text {
        "true" | "false" => return Some(Kind::Byte),
        "null" | "end" | "END" if !legacy => return Some(Kind::End),
        _ => {}
    }
    // The only number suffixes here are ASCII. Don't slice at an arbitrary
    // byte boundary in an unquoted Unicode string.
    if last.is_ascii() {
        let base = &text[..body.len()];
        match last.to_ascii_lowercase() {
            b'b' if integer(base, legacy) => {
                return numeric_tag(base.parse::<i8>(), Kind::Byte, legacy);
            }
            b's' if integer(base, legacy) => {
                return numeric_tag(base.parse::<i16>(), Kind::Short, legacy);
            }
            b'l' if integer(base, legacy) => {
                return numeric_tag(base.parse::<i64>(), Kind::Long, legacy);
            }
            b'f' if decimal(base, legacy) => return Some(Kind::Float),
            b'd' if decimal(base, legacy) => return Some(Kind::Double),
            _ => {}
        }
    }
    if integer(text, legacy) {
        return numeric_tag(text.parse::<i32>(), Kind::Int, legacy);
    }
    Some(
        if (!legacy || text.contains('.')) && decimal(text, legacy) {
            Kind::Double
        } else {
            Kind::String
        },
    )
}

fn numeric_tag<T, E>(value: Result<T, E>, kind: Kind, legacy: bool) -> Option<Kind> {
    value
        .ok()
        .map(|_| kind)
        .or_else(|| legacy.then_some(Kind::String))
}

fn integer(text: &str, legacy: bool) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    !digits.is_empty()
        && (!legacy || digits.len() == 1 || !digits.starts_with('0'))
        && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn decimal(text: &str, legacy: bool) -> bool {
    (!legacy
        && matches!(
            text,
            "∞" | "-∞" | "+∞" | "Infinity" | "-Infinity" | "+Infinity" | "NaN"
        ))
        || (text
            .bytes()
            .next()
            .is_some_and(|byte| matches!(byte, b'0'..=b'9' | b'.' | b'-' | b'+'))
            && text.parse::<f64>().is_ok())
}

fn decode_snbt_string(text: &str, quote: char) -> Cow<'_, str> {
    let Some(first_escape) = text.find('\\') else {
        return Cow::Borrowed(text);
    };
    let mut decoded = String::with_capacity(text.len());
    decoded.push_str(&text[..first_escape]);
    let mut chars = text[first_escape..].chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            decoded.push(c);
            continue;
        }
        match chars.next() {
            Some(next) if next == quote || next == '"' || next == '\\' => decoded.push(next),
            Some('n') => decoded.push('\n'),
            Some('r') => decoded.push('\r'),
            Some('t') => decoded.push('\t'),
            Some('b') => decoded.push('\u{0008}'),
            Some('f') => decoded.push('\u{000c}'),
            Some(next) => {
                // The legacy library retained unknown escapes (notably \&).
                decoded.push('\\');
                decoded.push(next);
            }
            None => unreachable!("the last string delimiter was not escaped"),
        }
    }
    Cow::Owned(decoded)
}

pub(super) fn write_legacy_string(output: &mut Vec<u8>, text: &str) -> Result<(), String> {
    // 1.12 joins trimmed physical lines before parsing. Vanilla JsonToNBT
    // only unescapes quotes and backslashes, so a literal newline would
    // not round-trip (nor would replacing it with a `\n` escape).
    if text.contains(['\r', '\n']) {
        return Err("legacy FTB SNBT strings cannot contain a line break".into());
    }
    output.push(b'"');
    for &byte in text.as_bytes() {
        if matches!(byte, b'"' | b'\\') {
            output.push(b'\\');
        }
        output.push(byte);
    }
    output.push(b'"');
    Ok(())
}

pub(super) fn write_snbt_string(output: &mut Vec<u8>, text: &str, component: bool) {
    // FTB accepts double quoted strings with its normal SNBT escapes. Do
    // not apply text markup escaping to a serialized JSON component.
    output.push(b'"');
    let mut chars = text.chars().peekable();
    let mut escaped = false;
    while let Some(c) = chars.next() {
        let bytes: &[u8] = match c {
            '"' => br#"\""#,
            '\\' => br"\\",
            '\n' => br"\n",
            '\r' => br"\r",
            '\t' => br"\t",
            '\u{0008}' => br"\b",
            '\u{000c}' => br"\f",
            '&' if !component
                && !escaped
                && !chars.peek().is_some_and(
                    |c| matches!(c.to_ascii_lowercase(), '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'),
                )
                && !has_hex_color(chars.clone()) =>
            {
                br"\\&"
            }
            _ => {
                let mut buf = [0; 4];
                output.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                escaped = false;
                continue;
            }
        };
        output.extend_from_slice(bytes);
        escaped = c == '\\' && !escaped;
    }
    output.push(b'"');
}

fn has_hex_color(mut text: impl Iterator<Item = char>) -> bool {
    text.next() == Some('#') && (0..6).all(|_| text.next().is_some_and(|c| c.is_ascii_hexdigit()))
}
