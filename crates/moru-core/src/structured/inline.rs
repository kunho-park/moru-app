//! A link or a piece of code within a sentence, as a tag: a translator puts it
//! where the sentence has it, the placeholder pass keeps it whole, and a reader
//! sees nothing of it but the words.

use std::borrow::Cow;
use std::fmt::Write;
use std::sync::LazyLock;

use regex::Regex;

pub(super) const KEEP_OPEN: &str = "<md-keep raw=\"";
pub(super) const LINK_OPEN: &str = "<md-link to=\"";
pub(super) const LINK_CLOSE: &str = "</md-link>";

static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<md-keep raw="([^"]*)"/>|<md-link to="([^"]*)">|</md-link>"#)
        .expect("inline markup pattern")
});
static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&#(\d{1,7});").expect("entity pattern"));

pub(super) fn keep(raw: &str) -> String {
    format!("{KEEP_OPEN}{}\"/>", escape(raw))
}

/// Its words and [`LINK_CLOSE`] go behind it.
pub(super) fn link_open(target: &str) -> String {
    format!("{LINK_OPEN}{}\">", escape(target))
}

/// Numeric references for every character another placeholder pattern
/// reacts to, so the tag stays one token.
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if matches!(
            c,
            '&' | '"' | '<' | '>' | '{' | '}' | '%' | '§' | '$' | '\\'
        ) {
            let _ = write!(out, "&#{};", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape(text: &str) -> Cow<'_, str> {
    ENTITY.replace_all(text, |caps: &regex::Captures<'_>| {
        caps[1]
            .parse()
            .ok()
            .and_then(char::from_u32)
            .map_or_else(|| caps[0].to_owned(), String::from)
    })
}

/// Translated text back to Markdown. Links whose tags came back out of order
/// lose the link, never the words. `prose` writes what is between the tags.
pub(super) fn restore(text: &str, prose: impl Fn(&mut String, &str)) -> String {
    let mut depth = 0i32;
    let mut ordered = true;
    for caps in MARKUP.captures_iter(text) {
        if caps.get(2).is_some() {
            depth += 1;
            ordered &= depth == 1;
        } else if caps.get(1).is_none() {
            depth -= 1;
            ordered &= depth == 0;
        }
    }
    ordered &= depth == 0;
    let mut out = String::with_capacity(text.len());
    let mut target = None;
    let mut last = 0;
    for caps in MARKUP.captures_iter(text) {
        let whole = caps.get(0).expect("a match has a whole");
        prose(&mut out, &text[last..whole.start()]);
        if let Some(raw) = caps.get(1) {
            out.push_str(&unescape(raw.as_str()));
        } else if let Some(to) = caps.get(2) {
            if ordered {
                out.push('[');
                target = Some(unescape(to.as_str()).into_owned());
            }
        } else if ordered && let Some(to) = target.take() {
            let _ = write!(out, "]({to})");
        }
        last = whole.end();
    }
    prose(&mut out, &text[last..]);
    out
}
