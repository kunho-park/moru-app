//! Display text compiled into mod classes, as the scan line and the
//! completion list show it: per mod, the count and a few short samples.

use moru_core::jar::HardcodedMod;
use serde::Serialize;

const SAMPLES: usize = 5;
const SAMPLE_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct HardcodedView {
    mod_id: String,
    /// The jar's file name.
    jar: String,
    count: usize,
    samples: Vec<String>,
}

/// `text` cut to `units` UTF-16 code units, the unit the site's limits
/// count in.
pub(crate) fn utf16_prefix(text: &str, units: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= units
        })
        .collect()
}

/// `text` on one line within `max` UTF-16 units, an ellipsis marking a cut.
pub(crate) fn short(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.encode_utf16().count() <= max {
        return line;
    }
    let mut cut = utf16_prefix(&line, max.saturating_sub(1));
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// The mods with the most such text first.
pub(crate) fn views(mods: &[HardcodedMod]) -> Vec<HardcodedView> {
    let mut views: Vec<HardcodedView> = mods
        .iter()
        .map(|found| HardcodedView {
            mod_id: found.mod_id.clone(),
            jar: found
                .jar
                .rsplit('/')
                .next()
                .unwrap_or(&found.jar)
                .to_owned(),
            count: found.count,
            samples: found
                .strings
                .iter()
                .take(SAMPLES)
                .map(|string| short(&string.text, SAMPLE_CHARS))
                .collect(),
        })
        .collect();
    views.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.mod_id.cmp(&b.mod_id)));
    views
}

#[cfg(test)]
mod tests {
    use moru_core::jar::{HardcodedKind, HardcodedString};

    use super::*;

    fn found(mod_id: &str, texts: &[&str]) -> HardcodedMod {
        HardcodedMod {
            mod_id: mod_id.to_owned(),
            jar: format!("mods/{mod_id}-1.0.jar"),
            version: Some("1.0".to_owned()),
            strings: texts
                .iter()
                .map(|text| HardcodedString {
                    text: (*text).to_owned(),
                    class_name: "com/example/Books.class".to_owned(),
                    kind: HardcodedKind::Component,
                })
                .collect(),
            count: texts.len(),
        }
    }

    #[test]
    fn views_list_the_biggest_mod_first_with_five_short_samples() {
        let long = "word ".repeat(40);
        let pages: Vec<&str> = std::iter::repeat_n(long.as_str(), 7).collect();
        let views = views(&[
            found("small", &["Entry one\n\nof the log"]),
            found("books", &pages),
        ]);
        assert_eq!(views[0].mod_id, "books");
        assert_eq!(views[0].jar, "books-1.0.jar");
        assert_eq!(views[0].count, 7);
        assert_eq!(views[0].samples.len(), 5);
        assert!(
            views[0]
                .samples
                .iter()
                .all(|sample| sample.chars().count() <= 80)
        );
        assert!(views[0].samples[0].ends_with('…'));
        assert_eq!(views[1].samples, ["Entry one of the log"]);
    }
}
