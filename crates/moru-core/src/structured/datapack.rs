//! Localizable server-side data pack prose, spliced into the original files.

mod command;
mod component;
#[cfg(test)]
mod tests;
mod value;

use std::{fmt, fmt::Write, ops::Range};

use crate::parsers::Entries;
use command::SourceMap;
use value::Value;

enum FileKind {
    Function,
    Advancement,
}

pub(crate) fn accepts(path: &str) -> bool {
    file_kind(path).is_some()
}

fn file_kind(path: &str) -> Option<FileKind> {
    let (kind, directories, suffix) = match path.rsplit_once('.')?.1 {
        "mcfunction" => (FileKind::Function, ["function", "functions"], ".mcfunction"),
        "json" => (
            FileKind::Advancement,
            ["advancement", "advancements"],
            ".json",
        ),
        _ => return None,
    };
    let path = path.rsplit_once("!/").map_or(path, |(_, member)| member);
    let file = path.rsplit('/').next()?;
    if file.strip_suffix(suffix)?.is_empty() {
        return None;
    }
    // Java 1.21 renamed the registries' directories. A pack overlay can add
    // a prefix before `data/`, as can a loose or zipped pack on disk.
    // https://www.minecraft.net/en-us/article/minecraft-java-edition-1-21
    let mut parts = path.split('/');
    while let Some(part) = parts.next() {
        if part != "data" {
            continue;
        }
        let mut tail = parts.clone();
        if tail.next().is_some_and(resource_part)
            && tail.next().is_some_and(|part| directories.contains(&part))
            && tail.clone().next().is_some()
            && tail.all(resource_part)
        {
            return Some(kind);
        }
    }
    None
}

fn resource_part(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
        && part.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        })
}

pub(super) fn extract(path: &str, bytes: &[u8]) -> Result<Entries, String> {
    let source = source_text(bytes)?;
    let mut entries = Entries::new();
    walk(path, source, |key, text, _, _| {
        entries.insert(key.to_owned(), text.to_owned());
    })?;
    Ok(entries)
}

pub(super) fn apply(path: &str, bytes: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    let source = source_text(bytes)?;
    let mut patch = Patch {
        source,
        result: String::new(),
        copied: 0,
    };
    walk(path, source, |key, text, value, map| {
        if let Some(target) = translated.get(key).filter(|target| target.as_str() != text) {
            patch.replace(value, map, target);
        }
    })?;
    if patch.copied == 0 {
        return Ok(bytes.to_vec());
    }
    patch.result.push_str(&source[patch.copied..]);
    Ok(patch.result.into_bytes())
}

fn source_text(bytes: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(bytes).map_err(|error| format!("invalid datapack UTF-8: {error}"))
}

fn walk(
    path: &str,
    source: &str,
    emit: impl FnMut(&str, &str, Value<'_>, SourceMap<'_>),
) -> Result<(), String> {
    let mut walk = Walk {
        key: String::new(),
        emit,
    };
    match file_kind(path) {
        Some(FileKind::Function) => command::visit(source, |number, value, map| {
            walk.component(format_args!("line.{number}"), value, map)
                .map_err(|error| format!("mcfunction line {number}: {error}"))
        }),
        Some(FileKind::Advancement) => {
            let input = source.strip_prefix('\u{feff}').unwrap_or(source);
            let root = value::parse_advancement(input, source.len() - input.len())?;
            if let [Some(display)] = root.fields(["display"])? {
                let [title, description] = display.fields(["title", "description"])?;
                let mut fields = [("description", description), ("title", title)];
                fields.sort_unstable_by_key(|(_, value)| {
                    value.map_or(usize::MAX, |value| value.start)
                });
                for (field, value) in fields {
                    if let Some(value) = value {
                        walk.component(
                            format_args!("display.{field}"),
                            value,
                            SourceMap::Direct(0),
                        )?;
                    }
                }
            }
            Ok(())
        }
        None => Err("not a supported datapack path".into()),
    }
}

struct Walk<Emit> {
    key: String,
    emit: Emit,
}

impl<Emit: FnMut(&str, &str, Value<'_>, SourceMap<'_>)> Walk<Emit> {
    fn component(
        &mut self,
        prefix: fmt::Arguments<'_>,
        value: Value<'_>,
        map: SourceMap<'_>,
    ) -> value::Parse<()> {
        self.key.clear();
        self.key.write_fmt(prefix).expect("writing to a String");
        let prefix_len = self.key.len();
        let mut ordinal = 0;
        component::visit(value, &mut |literal| {
            // Count even skipped strings so later keys are unchanged when a
            // translation subsequently makes an earlier string empty.
            ordinal += 1;
            if let Some(text) = literal.text()?
                && !text.trim().is_empty()
                && !text.contains("$(")
            {
                self.key.truncate(prefix_len);
                write!(&mut self.key, ".{ordinal:04}").expect("writing to a String");
                (self.emit)(&self.key, &text, literal, map);
            }
            Ok(())
        })
    }
}

struct Patch<'a> {
    source: &'a str,
    result: String,
    copied: usize,
}

impl Patch<'_> {
    fn replace(&mut self, value: Value<'_>, map: SourceMap<'_>, text: &str) {
        let range = value.range();
        match map {
            SourceMap::Direct(base) => {
                self.splice(base + range.start..base + range.end);
                let last = value.write_head(&mut self.result, text);
                self.result.push(last);
            }
            SourceMap::Continued(pieces) => {
                let mut tail = None;
                let first = pieces.partition_point(|piece| piece.logical.end <= range.start);
                for piece in &pieces[first..] {
                    if piece.logical.start >= range.end {
                        break;
                    }
                    let start = range.start.max(piece.logical.start);
                    let end = range.end.min(piece.logical.end);
                    if start < end {
                        let base = piece.original;
                        self.splice(
                            base + start - piece.logical.start..base + end - piece.logical.start,
                        );
                        let last =
                            *tail.get_or_insert_with(|| value.write_head(&mut self.result, text));
                        if end == range.end {
                            self.result.push(last);
                            break;
                        }
                    }
                }
            }
        }
    }

    fn splice(&mut self, range: Range<usize>) {
        if self.copied == 0 {
            self.result.reserve(self.source.len());
        }
        self.result.push_str(&self.source[self.copied..range.start]);
        self.copied = range.end;
    }
}
