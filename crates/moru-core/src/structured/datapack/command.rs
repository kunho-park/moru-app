//! Locate component arguments without scanning for words inside unrelated commands.

use super::value::{self, Layer, Value};
use std::ops::Range;

pub(super) struct Piece {
    pub(super) logical: Range<usize>,
    pub(super) original: usize,
}

/// Where a parsed value's offsets point in the file.
#[derive(Clone, Copy)]
pub(super) enum SourceMap<'a> {
    Direct(usize),
    Continued(&'a [Piece]),
    /// Inside the decoded text of a string token.
    Nested(&'a Layer<'a>),
}

pub(super) fn visit(
    source: &str,
    mut visit: impl FnMut(usize, Value<'_>, SourceMap<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let mut rest = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut number = 0;
    let mut first_line = 0;
    let mut joined = String::new();
    let mut pieces = Vec::new();
    while !rest.is_empty() {
        number += 1;
        let base = source.len() - rest.len();
        let (line, tail) = physical_line(rest);
        rest = tail;
        let trimmed = line.trim_start_matches(command_whitespace);
        let original = base + line.len() - trimmed.len();
        let trimmed = trimmed.trim_end_matches(command_whitespace);

        // Java 1.20.2 introduced line continuations. Only copy the uncommon
        // joined command; keep the backslashes, line endings and indentation
        // mapped to the original, even if a string crosses a line boundary.
        let continuation = trimmed.strip_suffix('\\');
        let (line, map) = if pieces.is_empty() && continuation.is_none() {
            first_line = number;
            (trimmed, SourceMap::Direct(original))
        } else {
            if pieces.is_empty() {
                first_line = number;
            }
            let start = joined.len();
            joined.push_str(continuation.unwrap_or(trimmed));
            pieces.push(Piece {
                logical: start..joined.len(),
                original,
            });
            if continuation.is_some() {
                continue;
            }
            (joined.as_str(), SourceMap::Continued(&pieces))
        };
        if let Some(argument) = component_argument(line) {
            let component = value::parse_command(argument, line.len() - argument.len())
                .map_err(|error| format!("mcfunction line {first_line}: {error}"))?;
            visit(first_line, component, map)?;
        }
        joined.clear();
        pieces.clear();
    }
    if !pieces.is_empty() && component_argument(&joined).is_some() {
        return Err(format!(
            "mcfunction line {first_line}: unterminated line continuation"
        ));
    }
    Ok(())
}

fn command_whitespace(ch: char) -> bool {
    ch <= ' '
}

fn physical_line(source: &str) -> (&str, &str) {
    let end = source.find(['\r', '\n']).unwrap_or(source.len());
    let line = &source[..end];
    let ending = &source[end..];
    let tail = ending
        .strip_prefix("\r\n")
        .or_else(|| ending.strip_prefix(['\r', '\n']))
        .unwrap_or(ending);
    (line, tail)
}

fn component_argument(line: &str) -> Option<&str> {
    if line.starts_with(['#', '$']) {
        return None;
    }
    let mut args = Arguments(line);
    loop {
        match args.take()? {
            "execute" => args.execute_prefix()?,
            "tellraw" => {
                args.take()?;
                break;
            }
            "title" => {
                args.take()?;
                if !matches!(args.take()?, "title" | "subtitle" | "actionbar") {
                    return None;
                }
                break;
            }
            "bossbar" => {
                match args.take()? {
                    "add" => {
                        args.take()?;
                    }
                    "set" => {
                        args.take()?;
                        if args.take()? != "name" {
                            return None;
                        }
                    }
                    _ => return None,
                }
                break;
            }
            _ => return None,
        }
    }
    let argument = args.0.trim_ascii_start();
    (!argument.starts_with('$')).then_some(argument)
}

struct Arguments<'a>(&'a str);

impl<'a> Arguments<'a> {
    fn take(&mut self) -> Option<&'a str> {
        let rest = self.0.trim_ascii_start();
        let bytes = rest.as_bytes();
        let mut end = 0;
        while let Some(&byte) = bytes.get(end) {
            if byte.is_ascii_whitespace() {
                break;
            }
            end = after_fragment(bytes, end, 0)?;
        }
        if end == 0 {
            return None;
        }
        let (arg, tail) = rest.split_at(end);
        self.0 = tail;
        Some(arg)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        for _ in 0..count {
            self.take()?;
        }
        Some(())
    }

    // Consume operands in their actual positions: `run` can be the name of
    // a score holder/objective, an NBT path, a dimension or other operand.
    // Source: https://github.com/misode/mcmeta/blob/1.21.5-summary/commands/data.json
    fn execute_prefix(&mut self) -> Option<()> {
        loop {
            match self.take()? {
                "run" => return Some(()),
                "align" | "anchored" | "as" | "at" | "in" | "on" | "summon" => self.skip(1)?,
                "facing" => self.skip(3)?,
                "positioned" => match self.take()? {
                    "as" | "over" => self.skip(1)?,
                    _ => self.skip(2)?,
                },
                "rotated" => self.skip(2)?,
                "if" | "unless" => self.condition()?,
                "store" => self.store()?,
                _ => return None,
            }
        }
    }

    fn condition(&mut self) -> Option<()> {
        let operands = match self.take()? {
            "biome" | "block" => 4,
            "blocks" => 10,
            "dimension" | "entity" | "function" | "predicate" => 1,
            "stopwatch" => 2,
            "loaded" => 3,
            "data" => self.data_source(true)? + 1,
            "slots" => self.data_source(false)? + 1,
            "items" => self.data_source(false)? + 2,
            "score" => {
                self.skip(2)?;
                match self.take()? {
                    "matches" => 1,
                    "<" | "<=" | "=" | ">" | ">=" => 2,
                    _ => return None,
                }
            }
            _ => return None,
        };
        self.skip(operands)
    }

    fn store(&mut self) -> Option<()> {
        if !matches!(self.take()?, "result" | "success") {
            return None;
        }
        match self.take()? {
            "block" => self.skip(6),
            "entity" | "storage" => self.skip(4),
            "score" => self.skip(2),
            "bossbar" => {
                self.take()?;
                matches!(self.take()?, "max" | "value").then_some(())
            }
            _ => None,
        }
    }

    fn data_source(&mut self, storage: bool) -> Option<usize> {
        match self.take()? {
            "block" => Some(3),
            "entity" => Some(1),
            "storage" if storage => Some(1),
            _ => None,
        }
    }
}

// Selectors, NBT paths and inline predicates/items can all contain spaces
// and quote the word `run`. Never interpret their contents as command tokens.
fn after_fragment(bytes: &[u8], at: usize, depth: usize) -> Option<usize> {
    if depth > 128 {
        return None;
    }
    let end = match bytes[at] {
        b'"' | b'\'' => return value::quoted_len(&bytes[at..]).map(|len| at + len),
        b'{' => b'}',
        b'[' => b']',
        b'(' => b')',
        b'}' | b']' | b')' => return None,
        _ => return Some(at + 1),
    };
    let mut at = at + 1;
    while *bytes.get(at)? != end {
        at = after_fragment(bytes, at, depth + 1)?;
    }
    Some(at + 1)
}
