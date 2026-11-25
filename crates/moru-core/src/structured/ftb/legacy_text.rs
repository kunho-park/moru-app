//! FTB Quests 1.12 `QuestObjectBase.loadText` reads `text/<locale>/<id>.txt`
//! as named sections. A later non-empty section overrides the earlier one;
//! title and subtitle use its first line, quest detail uses all `[text]` lines.

use std::{borrow::Cow, ops::Range};

const FIELDS: [&str; 3] = ["title", "description", "text"];

pub(super) fn visit<'a>(
    bytes: &'a [u8],
    visit: &mut impl FnMut(&str, Cow<'a, str>, Range<usize>) -> Result<(), String>,
) -> Result<(), String> {
    let source = std::str::from_utf8(bytes)
        .map_err(|error| format!("invalid legacy FTB quest text UTF-8: {error}"))?;
    let mut sections = [0..0, 0..0, 0..0];
    let mut section = None;
    let mut current = 0..0;
    for (line, span) in lines(source, 0) {
        if let Some(name) = header(line) {
            save_section(&mut sections, section, &current);
            section = FIELDS.iter().position(|&field| field == name);
            current = 0..0;
        } else if section.is_some() && !line.is_empty() {
            if current.is_empty() {
                current.start = span.start;
            }
            current.end = span.end;
        }
    }
    save_section(&mut sections, section, &current);

    let mut ordered = [0, 1, 2];
    ordered.sort_unstable_by_key(|&i| sections[i].start);
    for i in ordered {
        let span = &sections[i];
        let contents = lines(&source[span.clone()], span.start);
        if FIELDS[i] == "text" {
            for (index, (line, span)) in contents.enumerate() {
                if !line.trim().is_empty() {
                    visit(&format!("text[{index}]"), Cow::Borrowed(line), span)?;
                }
            }
        } else if let Some((line, span)) = contents.into_iter().next() {
            visit(FIELDS[i], Cow::Borrowed(line), span)?;
        }
    }
    Ok(())
}

fn save_section(sections: &mut [Range<usize>; 3], index: Option<usize>, span: &Range<usize>) {
    if let Some(i) = index
        && !span.is_empty()
    {
        sections[i] = span.clone();
    }
}

fn header(line: &str) -> Option<&str> {
    let name = line.strip_prefix('[')?.strip_suffix(']')?;
    (!name.contains(']')).then_some(name)
}

fn lines(mut source: &str, mut offset: usize) -> impl Iterator<Item = (&str, Range<usize>)> {
    std::iter::from_fn(move || {
        if source.is_empty() {
            return None;
        }
        let end = source.find(['\r', '\n']).unwrap_or(source.len());
        let line = &source[..end];
        let span = offset..offset + end;
        let tail = &source[end..];
        let separator = if tail.starts_with("\r\n") {
            2
        } else {
            usize::from(!tail.is_empty())
        };
        offset += end + separator;
        source = &tail[separator..];
        Some((line, span))
    })
}

pub(super) fn write_line(output: &mut Vec<u8>, translated: &str) -> Result<(), String> {
    if translated.is_empty() || translated.contains(['\r', '\n']) || header(translated).is_some() {
        return Err("legacy FTB quest text requires one non-empty, non-header line".into());
    }
    output.extend_from_slice(translated.as_bytes());
    Ok(())
}
