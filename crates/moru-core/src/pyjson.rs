//! Python's `json` module, reproduced for the engine's files.
//!
//! `serde_json` cannot stand in for `json.loads`/`json.dumps` here: Python
//! accepts `NaN`/`Infinity`, keeps integers exact at any size, keeps the
//! first position of a duplicated key with the last value, reports errors
//! with a message the engine logs and re-raises, and writes floats with
//! `repr()`. This module follows CPython 3.13's C scanner (`_json.c`) and
//! the pure-Python indenting encoder (`json.encoder`) step for step.
//! Positions are code-point indices, as Python's `str` indices are.

use std::fmt;

use indexmap::IndexMap;

/// A decoded JSON value, as Python holds it.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// An `int`, as its canonical decimal text (`-0` reads as `0`).
    Int(String),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(IndexMap<String, Json>),
}

/// Why `json.loads` raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// `json.JSONDecodeError(msg, doc, pos)`.
    Decode {
        msg: &'static str,
        pos: usize,
        line: usize,
        column: usize,
    },
    /// The `ValueError` `int()` raises past `sys.get_int_max_str_digits()`.
    /// Not a `JSONDecodeError`: callers that only catch decode errors let
    /// it through.
    IntDigits(usize),
}

impl LoadError {
    pub fn is_decode(&self) -> bool {
        matches!(self, LoadError::Decode { .. })
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Decode {
                msg,
                pos,
                line,
                column,
            } => write!(f, "{msg}: line {line} column {column} (char {pos})"),
            LoadError::IntDigits(digits) => write!(
                f,
                "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: \
                 value has {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

/// `sys.int_info.default_max_str_digits`.
const INT_MAX_STR_DIGITS: usize = 4300;

/// `json.loads(text)`.
pub fn loads(text: &str) -> Result<Json, LoadError> {
    let chars: Vec<char> = text.chars().collect();
    let scanner = Scanner { s: &chars };
    if chars.first() == Some(&'\u{FEFF}') {
        return Err(scanner.error("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let start = scanner.skip_ws(0);
    let (value, end) = scanner.scan_once(start).map_err(|failure| match failure {
        Failure::Stop(pos) => scanner.error("Expecting value", pos),
        Failure::Raise(error) => error,
    })?;
    let end = scanner.skip_ws(end);
    if end != chars.len() {
        return Err(scanner.error("Extra data", end));
    }
    Ok(value)
}

enum Failure {
    /// `StopIteration(idx)`: no value starts here.
    Stop(usize),
    Raise(LoadError),
}

impl From<LoadError> for Failure {
    fn from(error: LoadError) -> Self {
        Failure::Raise(error)
    }
}

struct Scanner<'a> {
    s: &'a [char],
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

impl Scanner<'_> {
    fn error(&self, msg: &'static str, pos: usize) -> LoadError {
        let before = &self.s[..pos.min(self.s.len())];
        let line = before.iter().filter(|&&c| c == '\n').count() + 1;
        let column = match before.iter().rposition(|&c| c == '\n') {
            Some(newline) => pos - newline,
            None => pos + 1,
        };
        LoadError::Decode {
            msg,
            pos,
            line,
            column,
        }
    }

    fn at(&self, index: usize) -> Option<char> {
        self.s.get(index).copied()
    }

    fn skip_ws(&self, mut index: usize) -> usize {
        while self.at(index).is_some_and(is_ws) {
            index += 1;
        }
        index
    }

    fn matches(&self, index: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(offset, c)| self.at(index + offset) == Some(c))
    }

    fn scan_once(&self, idx: usize) -> Result<(Json, usize), Failure> {
        let Some(c) = self.at(idx) else {
            return Err(Failure::Stop(idx));
        };
        match c {
            '"' => {
                let (text, end) = self.scanstring(idx + 1)?;
                return Ok((Json::Str(text), end));
            }
            '{' => return self.parse_object(idx + 1),
            '[' => return self.parse_array(idx + 1),
            'n' if self.matches(idx, "null") => return Ok((Json::Null, idx + 4)),
            't' if self.matches(idx, "true") => return Ok((Json::Bool(true), idx + 4)),
            'f' if self.matches(idx, "false") => return Ok((Json::Bool(false), idx + 5)),
            'N' if self.matches(idx, "NaN") => return Ok((Json::Float(f64::NAN), idx + 3)),
            'I' if self.matches(idx, "Infinity") => {
                return Ok((Json::Float(f64::INFINITY), idx + 8));
            }
            '-' if self.matches(idx, "-Infinity") => {
                return Ok((Json::Float(f64::NEG_INFINITY), idx + 9));
            }
            _ => {}
        }
        self.match_number(idx)
    }

    fn digit(&self, index: usize) -> bool {
        self.at(index).is_some_and(|c| c.is_ascii_digit())
    }

    /// `_match_number_unicode`: `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?`.
    fn match_number(&self, start: usize) -> Result<(Json, usize), Failure> {
        let mut idx = start;
        if self.at(idx) == Some('-') {
            idx += 1;
        }
        match self.at(idx) {
            Some('1'..='9') => {
                idx += 1;
                while self.digit(idx) {
                    idx += 1;
                }
            }
            Some('0') => idx += 1,
            _ => return Err(Failure::Stop(start)),
        }
        let int_end = idx;
        let mut is_float = false;
        if self.at(idx) == Some('.') && self.digit(idx + 1) {
            is_float = true;
            idx += 2;
            while self.digit(idx) {
                idx += 1;
            }
        }
        if matches!(self.at(idx), Some('e' | 'E')) {
            let mut exp = idx + 1;
            if matches!(self.at(exp), Some('-' | '+')) {
                exp += 1;
            }
            if self.digit(exp) {
                while self.digit(exp) {
                    exp += 1;
                }
                is_float = true;
                idx = exp;
            }
        }
        let literal: String = self.s[start..idx].iter().collect();
        if is_float {
            let value = literal.parse::<f64>().expect("a JSON number parses as f64");
            return Ok((Json::Float(value), idx));
        }
        let negative = literal.starts_with('-');
        let digits = &literal[usize::from(negative)..];
        if digits.len() > INT_MAX_STR_DIGITS {
            return Err(LoadError::IntDigits(digits.len()).into());
        }
        debug_assert_eq!(int_end, idx);
        let canonical = if negative && digits != "0" {
            literal
        } else {
            digits.to_owned()
        };
        Ok((Json::Int(canonical), idx))
    }

    /// `scanstring_unicode` with `strict=True`; `end` is just past the
    /// opening quote.
    fn scanstring(&self, end: usize) -> Result<(String, usize), LoadError> {
        let begin = end - 1;
        let len = self.s.len();
        let mut out = String::new();
        let mut end = end;
        loop {
            let mut next = end;
            let mut terminator = None;
            while next < len {
                let d = self.s[next];
                if d == '"' || d == '\\' {
                    terminator = Some(d);
                    break;
                }
                if u32::from(d) <= 0x1F {
                    return Err(self.error("Invalid control character at", next));
                }
                next += 1;
            }
            let Some(c) = terminator else {
                return Err(self.error("Unterminated string starting at", begin));
            };
            out.extend(&self.s[end..next]);
            next += 1;
            if c == '"' {
                return Ok((out, next));
            }
            if next == len {
                return Err(self.error("Unterminated string starting at", begin));
            }
            let escape = self.s[next];
            if escape != 'u' {
                end = next + 1;
                let unescaped = match escape {
                    '"' => '"',
                    '\\' => '\\',
                    '/' => '/',
                    'b' => '\u{8}',
                    'f' => '\u{C}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    _ => return Err(self.error("Invalid \\escape", end - 2)),
                };
                out.push(unescaped);
                continue;
            }
            next += 1;
            end = next + 4;
            if end >= len {
                return Err(self.error("Invalid \\uXXXX escape", next - 1));
            }
            let mut code = self
                .hex4(next)
                .ok_or_else(|| self.error("Invalid \\uXXXX escape", end - 5))?;
            if (0xD800..=0xDBFF).contains(&code)
                && end + 6 < len
                && self.s[end] == '\\'
                && self.s[end + 1] == 'u'
            {
                let low = self
                    .hex4(end + 2)
                    .ok_or_else(|| self.error("Invalid \\uXXXX escape", end + 1))?;
                if (0xDC00..=0xDFFF).contains(&low) {
                    code = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                    end += 6;
                }
            }
            // A lone surrogate is a valid Python `str` but not a Rust one.
            out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }

    fn hex4(&self, start: usize) -> Option<u32> {
        let mut code = 0;
        for offset in 0..4 {
            code = (code << 4) | self.at(start + offset)?.to_digit(16)?;
        }
        Some(code)
    }

    fn parse_object(&self, start: usize) -> Result<(Json, usize), Failure> {
        let mut map = IndexMap::new();
        let mut idx = self.skip_ws(start);
        if self.at(idx) != Some('}') {
            loop {
                if self.at(idx) != Some('"') {
                    return Err(self
                        .error("Expecting property name enclosed in double quotes", idx)
                        .into());
                }
                let (key, next) = self.scanstring(idx + 1)?;
                idx = self.skip_ws(next);
                if self.at(idx) != Some(':') {
                    return Err(self.error("Expecting ':' delimiter", idx).into());
                }
                idx = self.skip_ws(idx + 1);
                let (value, next) = self.scan_once(idx)?;
                map.insert(key, value);
                idx = self.skip_ws(next);
                if self.at(idx) == Some('}') {
                    break;
                }
                if self.at(idx) != Some(',') {
                    return Err(self.error("Expecting ',' delimiter", idx).into());
                }
                let comma = idx;
                idx = self.skip_ws(idx + 1);
                if self.at(idx) == Some('}') {
                    return Err(self
                        .error("Illegal trailing comma before end of object", comma)
                        .into());
                }
            }
        }
        Ok((Json::Object(map), idx + 1))
    }

    fn parse_array(&self, start: usize) -> Result<(Json, usize), Failure> {
        let mut items = Vec::new();
        let mut idx = self.skip_ws(start);
        if self.at(idx) != Some(']') {
            loop {
                let (value, next) = self.scan_once(idx)?;
                items.push(value);
                idx = self.skip_ws(next);
                if self.at(idx) == Some(']') {
                    break;
                }
                if self.at(idx) != Some(',') {
                    return Err(self.error("Expecting ',' delimiter", idx).into());
                }
                let comma = idx;
                idx = self.skip_ws(idx + 1);
                if self.at(idx) == Some(']') {
                    return Err(self
                        .error("Illegal trailing comma before end of array", comma)
                        .into());
                }
            }
        }
        Ok((Json::Array(items), idx + 1))
    }
}

// --- encoding ------------------------------------------------------------------

/// `float.__repr__`: the shortest round-trip digits, positional between
/// 1e-4 and 1e16, otherwise `d.ddde±XX`.
pub fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("`{:e}` always writes an exponent");
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let exponent: i32 = exponent.parse().expect("`{:e}` writes an integer exponent");
    let decpt = exponent + 1;
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let count = digits.len() as i32;
    if decpt <= -4 || decpt > 16 {
        let (head, tail) = digits.split_at(1);
        let fraction = if tail.is_empty() {
            String::new()
        } else {
            format!(".{tail}")
        };
        let exp = decpt - 1;
        let exp_sign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{head}{fraction}e{exp_sign}{:02}", exp.abs());
    }
    if decpt <= 0 {
        let zeros = "0".repeat(decpt.unsigned_abs() as usize);
        format!("{sign}0.{zeros}{digits}")
    } else if decpt >= count {
        let zeros = "0".repeat((decpt - count) as usize);
        format!("{sign}{digits}{zeros}.0")
    } else {
        let (int, frac) = digits.split_at(decpt as usize);
        format!("{sign}{int}.{frac}")
    }
}

/// `json.encoder.py_encode_basestring` (`ensure_ascii=False`), quotes
/// included.
pub fn encode_str(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{C}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_float(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        float_repr(value)
    }
}

/// `json.dumps(value, ensure_ascii=False, indent=indent)`.
pub fn dumps_indent(value: &Json, indent: usize) -> String {
    let mut out = String::new();
    encode(value, indent, 0, &mut out);
    out
}

fn newline(out: &mut String, indent: usize, level: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', indent * level));
}

fn encode(value: &Json, indent: usize, level: usize, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Int(digits) => out.push_str(digits),
        Json::Float(value) => out.push_str(&encode_float(*value)),
        Json::Str(text) => encode_str(text, out),
        Json::Array(items) if items.is_empty() => out.push_str("[]"),
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, level + 1);
                encode(item, indent, level + 1, out);
            }
            newline(out, indent, level);
            out.push(']');
        }
        Json::Object(map) if map.is_empty() => out.push_str("{}"),
        Json::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, level + 1);
                encode_str(key, out);
                out.push_str(": ");
                encode(item, indent, level + 1, out);
            }
            newline(out, indent, level);
            out.push('}');
        }
    }
}

/// A flat string mapping as a JSON object, in order.
pub fn object_of<'a>(entries: impl IntoIterator<Item = (&'a String, &'a String)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.clone(), Json::Str(value.clone())))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(text: &str) -> String {
        loads(text).unwrap_err().to_string()
    }

    #[test]
    fn errors_match_cpython() {
        assert_eq!(
            err(r#"{"a":1,}"#),
            "Illegal trailing comma before end of object: line 1 column 7 (char 6)"
        );
        assert_eq!(
            err("[1,]"),
            "Illegal trailing comma before end of array: line 1 column 3 (char 2)"
        );
        assert_eq!(
            err(r#"{"a" 1}"#),
            "Expecting ':' delimiter: line 1 column 6 (char 5)"
        );
        assert_eq!(
            err(r#"{"a":}"#),
            "Expecting value: line 1 column 6 (char 5)"
        );
        assert_eq!(
            err("\"abc"),
            "Unterminated string starting at: line 1 column 1 (char 0)"
        );
        assert_eq!(
            err("\"a\u{1}\""),
            "Invalid control character at: line 1 column 3 (char 2)"
        );
        assert_eq!(err(r#""\x""#), "Invalid \\escape: line 1 column 2 (char 1)");
        assert_eq!(
            err(r#""\u12""#),
            "Invalid \\uXXXX escape: line 1 column 3 (char 2)"
        );
        assert_eq!(
            err(r#""\u0041"#),
            "Invalid \\uXXXX escape: line 1 column 3 (char 2)"
        );
        assert_eq!(
            err("{"),
            "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"
        );
        assert_eq!(err(" "), "Expecting value: line 1 column 2 (char 1)");
        assert_eq!(err("01"), "Extra data: line 1 column 2 (char 1)");
        assert_eq!(err("[-]"), "Expecting value: line 1 column 2 (char 1)");
        assert_eq!(
            err("\u{FEFF}{}"),
            "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"
        );
        assert_eq!(
            err("{\n,}"),
            "Expecting property name enclosed in double quotes: line 2 column 1 (char 2)"
        );
        assert!(err(&"1".repeat(4301)).starts_with("Exceeds the limit (4300 digits)"));
    }

    #[test]
    fn values_match_cpython() {
        assert_eq!(loads("-0").unwrap(), Json::Int("0".to_owned()));
        assert_eq!(loads("1e400").unwrap(), Json::Float(f64::INFINITY));
        assert_eq!(
            loads(r#""\ud83c\udf42""#).unwrap(),
            Json::Str("🍂".to_owned())
        );
        let Json::Object(map) = loads(r#"{"a":1,"b":2,"a":3}"#).unwrap() else {
            panic!("object expected")
        };
        assert_eq!(map.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(map["a"], Json::Int("3".to_owned()));
    }

    #[test]
    fn float_repr_matches_python() {
        for (value, repr) in [
            (1.0, "1.0"),
            (1e16, "1e+16"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (-0.0, "-0.0"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (1.5e300, "1.5e+300"),
            (1234567890123456.0, "1234567890123456.0"),
            (0.1, "0.1"),
            (2.5e-7, "2.5e-07"),
        ] {
            assert_eq!(float_repr(value), repr);
        }
    }

    #[test]
    fn indent_matches_python() {
        let value = loads(r#"{"a":[1.0,{},[]],"b":"\u0001é"}"#).unwrap();
        assert_eq!(
            dumps_indent(&value, 4),
            "{\n    \"a\": [\n        1.0,\n        {},\n        []\n    ],\n    \"b\": \"\\u0001é\"\n}"
        );
    }
}
