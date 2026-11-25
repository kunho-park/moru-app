use super::{BorrowedText, Entries, MAX_DEPTH, Splice, segment_key};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

pub(super) fn parse(text: &str) -> Option<&RawValue> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if !matches!(
        (bytes.first(), bytes.last()),
        (Some(b'{'), Some(b'}')) | (Some(b'['), Some(b']'))
    ) {
        return None;
    }
    // FTB markup such as {@pagebreak} looks like JSON but is plain text.
    serde_json::from_str(text).ok()
}

// Raw slices keep event payloads immutable, including key order, whitespace,
// and number spellings. The only descendant component field is `extra`.
#[derive(Deserialize)]
struct Slots<'a> {
    #[serde(borrow)]
    text: Option<&'a RawValue>,
    #[serde(borrow)]
    extra: Option<&'a RawValue>,
}

pub(super) fn visit<'a>(
    component: &'a RawValue,
    mut visit: impl FnMut(usize, Cow<'a, str>, &'a str),
) -> Result<(), String> {
    let mut index = 0;
    walk(component.get(), 0, &mut |text, raw| {
        if !text.trim().is_empty() {
            visit(index, text, raw);
            index += 1;
        }
    })
}

fn walk<'a>(
    raw: &'a str,
    depth: usize,
    visit: &mut impl FnMut(Cow<'a, str>, &'a str),
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("FTB Quests embedded component exceeds 64 levels".into());
    }
    match raw.as_bytes().first() {
        Some(b'[') => {
            let items: Vec<&RawValue> = decode(raw)?;
            for item in items {
                walk(item.get(), depth + 1, visit)?;
            }
        }
        Some(b'{') => {
            let Slots { text, extra } = decode(raw)?;
            if let Some(text) = text.filter(|value| value.get().starts_with('"')) {
                walk(text.get(), depth + 1, visit)?;
            }
            if let Some(extra) = extra.filter(|value| value.get().starts_with('[')) {
                walk(extra.get(), depth + 1, visit)?;
            }
        }
        Some(b'"') => {
            let BorrowedText(value) = decode(raw)?;
            visit(value, raw);
        }
        _ => {}
    }
    Ok(())
}

fn decode<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|_| "invalid FTB Quests embedded component".into())
}

pub(super) fn apply(
    text: &str,
    component: &RawValue,
    key: &str,
    translated: &Entries,
) -> Result<Option<String>, String> {
    let mut edits = Vec::new();
    visit(component, |index, value, raw| {
        if let Some(change) = translated
            .get(&segment_key(key, index))
            .filter(|change| change.as_str() != value.as_ref())
        {
            let start = raw.as_ptr().addr() - text.as_ptr().addr();
            edits.push((start..start + raw.len(), change));
        }
    })?;
    // Text precedes extra in the legacy segment order, regardless of their
    // storage order. Apply in byte order, not segment-number order.
    edits.sort_unstable_by_key(|(span, _)| span.start);
    let mut output = Splice::new(text.as_bytes());
    for (span, value) in edits {
        serde_json::to_writer(output.replace(span), value)
            .map_err(|error| format!("could not encode FTB Quests component segment: {error}"))?;
    }
    output
        .finish()
        .map(String::from_utf8)
        .transpose()
        .map_err(|error| error.to_string())
}
