//! A forgiving JSON reader for model answers, after the `json_repair`
//! package v1 parsed them with: leading prose and code fences are skipped,
//! and the common breakages (trailing commas, single quotes, raw newlines in
//! strings, Python literals, an answer cut off before its closing braces)
//! are read as what they obviously meant.

use serde_json::{Map, Number, Value};

/// As deep as `serde_json` reads. A model that repeats itself can open
/// brackets until its answer is cut off.
const MAX_DEPTH: usize = 128;

/// The first JSON value in `text`, or `None` when there is none.
pub fn parse(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    let bytes = trimmed.as_bytes();
    let mut from = 0;
    while let Some(offset) = trimmed[from..].find(['{', '[']) {
        let start = from + offset;
        let mut reader = Reader {
            chars: trimmed[start..].chars().collect(),
            at: 0,
            depth: 0,
        };
        if let Some(value) = reader.value() {
            return Some(value);
        }
        if reader.depth > MAX_DEPTH {
            return None;
        }
        from = start + 1;
        if from >= bytes.len() {
            break;
        }
    }
    None
}

struct Reader {
    chars: Vec<char>,
    at: usize,
    /// How many brackets are open; it stays above the limit once it was.
    depth: usize,
}

impl Reader {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.skip_space();
        match self.peek()? {
            '{' => self.nested(Self::object),
            '[' => self.nested(Self::array),
            '"' | '\'' => self.string().map(Value::String),
            _ => self.bare(),
        }
    }

    fn nested(&mut self, read: fn(&mut Self) -> Option<Value>) -> Option<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let value = read(self)?;
        self.depth -= 1;
        Some(value)
    }

    fn object(&mut self) -> Option<Value> {
        self.at += 1;
        let mut map = Map::new();
        loop {
            self.skip_space();
            match self.peek() {
                None => return Some(Value::Object(map)),
                Some('}') => {
                    self.at += 1;
                    return Some(Value::Object(map));
                }
                Some(',') => {
                    self.at += 1;
                    continue;
                }
                _ => {}
            }
            let key = match self.peek()? {
                '"' | '\'' => self.string()?,
                _ => self.bare_word()?,
            };
            self.skip_space();
            if self.peek() != Some(':') {
                // A key cut off at the end of the answer has no value.
                return (self.peek().is_none()).then_some(Value::Object(map));
            }
            self.at += 1;
            self.skip_space();
            if self.peek().is_none() {
                return Some(Value::Object(map));
            }
            let value = self.value()?;
            map.insert(key, value);
        }
    }

    fn array(&mut self) -> Option<Value> {
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                None => return Some(Value::Array(items)),
                Some(']') => {
                    self.at += 1;
                    return Some(Value::Array(items));
                }
                Some(',') => {
                    self.at += 1;
                    continue;
                }
                _ => items.push(self.value()?),
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        self.at += 1;
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.at += 1;
            if c == quote {
                return Some(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let Some(escaped) = self.peek() else { break };
            self.at += 1;
            match escaped {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => out.push(self.unicode_escape()),
                other => out.push(other),
            }
        }
        // Cut off mid-string: keep what arrived.
        Some(out)
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits: String = self.chars.get(self.at..self.at + 4)?.iter().collect();
        let value = u32::from_str_radix(&digits, 16).ok()?;
        self.at += 4;
        Some(value)
    }

    fn unicode_escape(&mut self) -> char {
        let Some(high) = self.hex4() else {
            return '\u{fffd}';
        };
        if (0xD800..0xDC00).contains(&high)
            && self.chars.get(self.at) == Some(&'\\')
            && self.chars.get(self.at + 1) == Some(&'u')
        {
            let saved = self.at;
            self.at += 2;
            if let Some(low) = self.hex4().filter(|low| (0xDC00..0xE000).contains(low)) {
                let code = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
                return char::from_u32(code).unwrap_or('\u{fffd}');
            }
            self.at = saved;
        }
        char::from_u32(high).unwrap_or('\u{fffd}')
    }

    fn bare_word(&mut self) -> Option<String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| !matches!(c, ',' | ':' | '}' | ']' | '{' | '[') && !c.is_whitespace())
        {
            self.at += 1;
        }
        (self.at > start).then(|| self.chars[start..self.at].iter().collect())
    }

    fn bare(&mut self) -> Option<Value> {
        let word = self.bare_word()?;
        Some(match word.as_str() {
            "true" | "True" => Value::Bool(true),
            "false" | "False" => Value::Bool(false),
            "null" | "None" => Value::Null,
            _ => match word.parse::<i64>() {
                Ok(n) => Value::Number(n.into()),
                Err(_) => Value::Number(word.parse::<f64>().ok().and_then(Number::from_f64)?),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::parse;

    #[test]
    fn reads_strict_json() {
        assert_eq!(parse(r#"{"a": "b"}"#), Some(json!({"a": "b"})));
    }

    #[test]
    fn skips_prose_and_fences() {
        let text = "Sure! Here it is:\n```json\n{\"translations\": {\"k\": \"v\"}}\n```";
        assert_eq!(parse(text), Some(json!({"translations": {"k": "v"}})));
    }

    #[test]
    fn repairs_common_breakage() {
        let text = "{'translations': {\"a\": \"x\",\n \"b\": \"line\nbreak\",},}";
        assert_eq!(
            parse(text),
            Some(json!({"translations": {"a": "x", "b": "line\nbreak"}}))
        );
    }

    #[test]
    fn closes_a_cut_off_answer() {
        let text = r#"{"translations": {"a": "x", "b": "y"#;
        assert_eq!(
            parse(text),
            Some(json!({"translations": {"a": "x", "b": "y"}}))
        );
    }

    #[test]
    fn an_answer_of_brackets_is_nothing() {
        for bracket in ["[", "{\"a\":", "[{\"a\":"] {
            assert_eq!(parse(&bracket.repeat(100_000)), None);
        }
        let nested = |deep: usize| format!("{}1{},", "[".repeat(deep), "]".repeat(deep));
        assert!(parse(&nested(100)).is_some());
    }

    #[test]
    fn prose_without_json_is_nothing() {
        assert_eq!(parse("I cannot comply."), None);
    }
}
