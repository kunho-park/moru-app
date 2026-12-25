//! Borrowed spans over JSON and the SNBT used by commands since Java 1.21.5.
//! No part of a document is serialized back except the selected string tokens.
//! A string token can hold another document (SNBT or a JSON component inside a
//! JSON string, JSON inside an SNBT string): a [`Layer`] decodes it and maps a
//! replacement inside back onto the escaped token.

use std::{borrow::Cow, fmt::Write, ops::Range, str::CharIndices};

use serde_json::value::RawValue;

use super::command::SourceMap;

pub(crate) type Parse<T> = Result<T, &'static str>;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Json,
    /// JSON as people write it by hand.
    Lenient,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Object,
    List,
    String,
    Other,
}

#[derive(Clone, Copy)]
pub(crate) struct Value<'a> {
    raw: &'a str,
    syntax: Syntax,
    pub(crate) start: usize,
    pub(crate) kind: Kind,
}

pub(crate) fn parse_command(source: &str, base: usize) -> Parse<Value<'_>> {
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

/// JSON with all that the game's old reader took: comments, words and names
/// without quotes or in single ones, line breaks in strings, and anything at
/// all after the value.
pub(crate) fn parse_lenient(source: &str, base: usize) -> Parse<Value<'_>> {
    Reader {
        rest: source,
        at: base,
        syntax: Syntax::Lenient,
    }
    .value(0)
}

/// Any JSON value, spanned from its first byte in `source` (after `base`).
pub(crate) fn parse_json(source: &str, base: usize) -> Result<Value<'_>, serde_json::Error> {
    let raw = serde_json::from_str::<&RawValue>(source)?.get();
    let kind = match raw.as_bytes()[0] {
        b'{' => Kind::Object,
        b'[' => Kind::List,
        b'"' => Kind::String,
        _ => Kind::Other,
    };
    Ok(Value {
        raw,
        syntax: Syntax::Json,
        start: base + source.len() - source.trim_ascii_start().len(),
        kind,
    })
}

pub(crate) fn parse_advancement(source: &str, base: usize) -> Result<Value<'_>, String> {
    // Advancement components remain inline JSON, even in Java 1.21.5+.
    let value =
        parse_json(source, base).map_err(|error| format!("invalid advancement JSON: {error}"))?;
    if value.kind != Kind::Object {
        return Err("advancement JSON is not an object".into());
    }
    Ok(value)
}

/// How a quoted token escapes the text inside it.
#[derive(Clone, Copy)]
enum Quote {
    Json(char),
    Snbt(char),
}

impl Quote {
    /// `text` as it goes between this token's quotes. SNBT escapes only the
    /// quote and backslashes, all the reader before Java 1.21.5 accepted.
    fn escape(self, text: &str) -> String {
        let mut output = String::with_capacity(text.len() + 2);
        for ch in text.chars() {
            match (self, ch) {
                (_, '\\') => output.push_str("\\\\"),
                (Quote::Json(quote) | Quote::Snbt(quote), _) if ch == quote => {
                    output.push('\\');
                    output.push(ch);
                }
                (Quote::Json(_), '\u{8}') => output.push_str("\\b"),
                (Quote::Json(_), '\u{c}') => output.push_str("\\f"),
                (Quote::Json(_), '\n') => output.push_str("\\n"),
                (Quote::Json(_), '\r') => output.push_str("\\r"),
                (Quote::Json(_), '\t') => output.push_str("\\t"),
                (Quote::Json(_), _) if ch <= '\u{1f}' => {
                    write!(output, "\\u{:04x}", ch as u32).expect("writing to a String");
                }
                _ => output.push(ch),
            }
        }
        output
    }
}

/// The decoded text of a string token that holds another document.
pub(crate) struct Layer<'a> {
    pub(crate) text: String,
    /// The enclosing text's offset of every byte boundary in `text`, and of
    /// its end (the closing quote).
    offsets: Vec<usize>,
    quote: Quote,
    parent: SourceMap<'a>,
}

impl<'a> Layer<'a> {
    /// The file range and text that replace `range` of this layer's text
    /// with `text`, escaped for every enclosing token.
    pub(crate) fn lift(&self, range: Range<usize>, text: String) -> Option<(Range<usize>, String)> {
        let (mut range, mut text, mut map) = self.up(range, &text);
        loop {
            match map {
                SourceMap::Direct(base) => {
                    return Some((base + range.start..base + range.end, text));
                }
                SourceMap::Nested(parent) => (range, text, map) = parent.up(range, &text),
                // Only command lines continue, and they hold no layers.
                SourceMap::Continued(_) => return None,
            }
        }
    }

    /// The same replacement in the enclosing text: its range, the text
    /// escaped once, and where that text lies.
    pub(crate) fn up(
        &self,
        range: Range<usize>,
        text: &str,
    ) -> (Range<usize>, String, SourceMap<'a>) {
        (
            self.offsets[range.start]..self.offsets[range.end],
            self.quote.escape(text),
            self.parent,
        )
    }
}

impl<'a> Value<'a> {
    pub(crate) fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]> {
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

    /// Every member of an object, in document order.
    pub(crate) fn members(
        self,
        mut visit: impl FnMut(Cow<'a, str>, Self) -> Parse<()>,
    ) -> Parse<()> {
        if self.kind == Kind::Object {
            self.inside().series(b'}', |reader| {
                let (key, value) = reader.field(0)?;
                match string(key, self.syntax)? {
                    Some(key) => visit(key, value),
                    None => Ok(()),
                }
            })?;
        }
        Ok(())
    }

    pub(crate) fn items(self, mut visit: impl FnMut(Self) -> Parse<()>) -> Parse<()> {
        if self.kind == Kind::List {
            self.inside()
                .series(b']', |reader| visit(reader.value(0)?))?;
        }
        Ok(())
    }

    pub(crate) fn text(self) -> Parse<Option<Cow<'a, str>>> {
        if self.kind == Kind::String {
            string(self.raw, self.syntax)
        } else {
            Ok(None)
        }
    }

    pub(crate) fn raw(self) -> &'a str {
        self.raw
    }

    pub(crate) fn is_snbt(self) -> bool {
        self.syntax == Syntax::Command
    }

    pub(crate) fn range(self) -> Range<usize> {
        self.start..self.start + self.raw.len()
    }

    /// Leave the last character for the final physical line of a continued token.
    pub(crate) fn write_head(self, output: &mut String, text: &str) -> char {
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

    /// The whole token for `text`. JSON as [`Self::write_head`] writes it;
    /// SNBT as the reader before Java 1.21.5 takes it: in this token's quotes,
    /// or double quotes for a bare word that `text` can't stay.
    pub(crate) fn write_token(self, output: &mut String, text: &str) {
        if self.syntax != Syntax::Command {
            let last = self.write_head(output, text);
            output.push(last);
            return;
        }
        let quote = match self.raw.as_bytes()[0] {
            b'\'' => '\'',
            b'"' => '"',
            _ if is_bare_string(text) && text.bytes().all(word_byte) => {
                output.push_str(text);
                return;
            }
            _ => '"',
        };
        output.push(quote);
        output.push_str(&Quote::Snbt(quote).escape(text));
        output.push(quote);
    }

    /// `text` as a new string in a list this value is in.
    pub(crate) fn write_beside(self, output: &mut String, text: &str) {
        let quote = match self.syntax {
            Syntax::Json | Syntax::Lenient => Quote::Json('"'),
            Syntax::Command => Quote::Snbt('"'),
        };
        output.push('"');
        output.push_str(&quote.escape(text));
        output.push('"');
    }

    /// Decode a quoted string token whose text is read again. `parent` maps
    /// this token's enclosing text. `None` for a bare word, another kind of
    /// value, or an escape this reader leaves alone.
    pub(crate) fn layer<'m>(self, parent: SourceMap<'m>) -> Option<Layer<'m>> {
        let quote = match (self.kind, self.syntax, self.raw.as_bytes()[0]) {
            (Kind::String, Syntax::Command, quote @ (b'"' | b'\'')) => {
                Quote::Snbt(char::from(quote))
            }
            (Kind::String, _, quote @ (b'"' | b'\'')) => Quote::Json(char::from(quote)),
            _ => return None,
        };
        let body = &self.raw[1..self.raw.len() - 1];
        let mut text = String::with_capacity(body.len());
        let mut offsets = Vec::with_capacity(body.len() + 1);
        let mut chars = body.char_indices();
        while let Some((at, ch)) = chars.next() {
            let decoded = if ch == '\\' {
                unescape(&mut chars, quote)?
            } else {
                ch
            };
            offsets.push(self.start + 1 + at);
            // Inside a character is never a boundary of a replaced token.
            offsets.resize(offsets.len() + decoded.len_utf8() - 1, usize::MAX);
            text.push(decoded);
        }
        offsets.push(self.start + self.raw.len() - 1);
        Some(Layer {
            text,
            offsets,
            quote,
            parent,
        })
    }

    fn inside(self) -> Reader<'a> {
        Reader {
            rest: &self.raw[1..],
            at: self.start + 1,
            syntax: self.syntax,
        }
    }
}

/// The character after a backslash, consuming its operands.
fn unescape(chars: &mut CharIndices<'_>, quote: Quote) -> Option<char> {
    fn hex(chars: &mut CharIndices<'_>, digits: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..digits {
            value = value * 16 + chars.next()?.1.to_digit(16)?;
        }
        Some(value)
    }
    let (_, code) = chars.next()?;
    Some(match (quote, code) {
        (_, '"' | '\'' | '\\') | (Quote::Json(_), '/' | '\n') => code,
        (_, 'b') => '\u{8}',
        (_, 'f') => '\u{c}',
        (_, 'n') => '\n',
        (_, 'r') => '\r',
        (_, 't') => '\t',
        (Quote::Snbt(_), 's') => ' ',
        (Quote::Snbt(_), 'x') => char::from_u32(hex(chars, 2)?)?,
        (Quote::Snbt(_), 'u') => char::from_u32(hex(chars, 4)?)?,
        (Quote::Snbt(_), 'U') => char::from_u32(hex(chars, 8)?)?,
        (Quote::Json(_), 'u') => {
            let unit = hex(chars, 4)?;
            if (0xD800..0xDC00).contains(&unit) {
                let (_, '\\') = chars.next()? else {
                    return None;
                };
                let (_, 'u') = chars.next()? else {
                    return None;
                };
                let low = hex(chars, 4)?;
                if !(0xDC00..0xE000).contains(&low) {
                    return None;
                }
                char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00))?
            } else {
                char::from_u32(unit)?
            }
        }
        _ => return None,
    })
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
        loop {
            let trimmed = self.rest.trim_ascii_start();
            let comment = match self.syntax {
                Syntax::Lenient => comment_len(trimmed),
                _ => 0,
            };
            self.at += self.rest.len() - trimmed.len() + comment;
            self.rest = &trimmed[comment..];
            if comment == 0 {
                return;
            }
        }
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
            if !(self.eat(b',') || (self.syntax == Syntax::Lenient && self.eat(b';'))) {
                return Err("expected a comma or closing delimiter");
            }
            if self.syntax != Syntax::Json && self.eat(end) {
                return Ok(());
            }
        }
    }

    fn field(&mut self, depth: usize) -> Parse<(&'a str, Value<'a>)> {
        self.space();
        let key = match self.rest.as_bytes().first() {
            Some(b'"' | b'\'') => self.quoted()?,
            _ if self.syntax != Syntax::Json => self.word()?,
            _ => return Err("expected a JSON field name"),
        };
        if !(self.eat(b':') || (self.syntax == Syntax::Lenient && self.eat(b'='))) {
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
                if word.contains("$(") {
                    // Whatever a macro puts there.
                    Kind::Other
                } else if self.syntax == Syntax::Command
                    && matches!(word, "bool" | "uuid")
                    && self.rest.trim_ascii_start().starts_with('(')
                {
                    self.eat(b'(');
                    self.value(depth + 1)?;
                    if !self.eat(b')') {
                        return Err("expected the end of an SNBT operation");
                    }
                    Kind::Other
                } else if match self.syntax {
                    Syntax::Json => false,
                    Syntax::Lenient => !is_literal(word),
                    Syntax::Command => is_bare_string(word),
                } {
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
        let bytes = self.rest.as_bytes();
        let mut len = 0;
        while let Some(&byte) = bytes.get(len) {
            let inside = match self.syntax {
                Syntax::Lenient => !byte.is_ascii_whitespace() && !br"/\;#={}[]:,".contains(&byte),
                Syntax::Json | Syntax::Command => word_byte(byte),
            };
            if inside {
                len += 1;
            } else if self.syntax == Syntax::Command && bytes[len..].starts_with(b"$(") {
                let argument = bytes[len..].iter().position(|byte| *byte == b')');
                len += 1 + argument.ok_or("an unfinished macro argument")?;
            } else {
                break;
            }
        }
        if len == 0 {
            Err("expected a component value")
        } else {
            Ok(self.take(len))
        }
    }
}

/// The length of the comment that `text` begins with.
fn comment_len(text: &str) -> usize {
    if let Some(comment) = text.strip_prefix("/*") {
        comment.find("*/").map_or(text.len(), |end| end + 4)
    } else if text.starts_with("//") || text.starts_with('#') {
        text.find('\n').unwrap_or(text.len())
    } else {
        0
    }
}

/// Whether a JSON word without quotes is no string.
fn is_literal(word: &str) -> bool {
    let is = |literal: &str| word.eq_ignore_ascii_case(literal);
    is("true") || is("false") || is("null") || word.parse::<f64>().is_ok()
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

pub(crate) fn quoted_len(bytes: &[u8]) -> Option<usize> {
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
    if syntax == Syntax::Lenient {
        let mut decoded = String::with_capacity(body.len());
        let mut chars = body.char_indices();
        while let Some((_, ch)) = chars.next() {
            decoded.push(if ch == '\\' {
                unescape(&mut chars, Quote::Json(char::from(quote)))
                    .ok_or("invalid JSON string escape")?
            } else {
                ch
            });
        }
        return Ok(Some(Cow::Owned(decoded)));
    }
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
