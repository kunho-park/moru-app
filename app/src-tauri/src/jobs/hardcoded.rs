//! Mods with text in their code, as the scan line, the completion list and
//! the reports to moru.gg name them: per mod, the count and a few samples.

use moru_core::jar::{CodeMod, TextUse};
use serde::{Deserialize, Serialize};

const SAMPLES: usize = 5;
const SAMPLE_CHARS: usize = 80;
/// The samples kept for a report.
pub(crate) const REPORTED_SAMPLES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hardcoded {
    pub(crate) mod_id: String,
    /// Below the modpack; a mod inside another's jar has `!/` in it.
    pub(crate) jar: String,
    pub(crate) version: Option<String>,
    pub(crate) count: usize,
    pub(crate) samples: Vec<String>,
}

/// The mods with text that players see, the most first.
pub(crate) fn hardcoded(mods: &[CodeMod]) -> Vec<Hardcoded> {
    let mut found: Vec<Hardcoded> = mods
        .iter()
        .filter_map(|found| {
            let shown = || {
                let texts = found.texts.iter();
                texts.filter(|text| text.used == TextUse::Shown)
            };
            let count = shown().count();
            (count > 0).then(|| Hardcoded {
                mod_id: found.id.clone(),
                jar: found.jar.clone(),
                version: found.version.clone(),
                count,
                samples: shown()
                    .take(REPORTED_SAMPLES)
                    .map(|text| text.text.clone())
                    .collect(),
            })
        })
        .collect();
    found.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.mod_id.cmp(&b.mod_id)));
    found
}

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

pub(crate) fn views(mods: &[Hardcoded]) -> Vec<HardcodedView> {
    mods.iter()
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
                .samples
                .iter()
                .take(SAMPLES)
                .map(|text| short(text, SAMPLE_CHARS))
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use moru_core::jar::CodeText;

    use super::*;

    fn found(id: &str, texts: &[&str], used: TextUse) -> CodeMod {
        CodeMod {
            id: id.to_owned(),
            version: Some("1.0".to_owned()),
            jar: format!("mods/{id}-1.0.jar"),
            texts: texts
                .iter()
                .map(|text| CodeText {
                    text: (*text).to_owned(),
                    used,
                    class: "com/example/Books".to_owned(),
                    method: "open".to_owned(),
                    whole: None,
                })
                .collect(),
        }
    }

    #[test]
    fn the_biggest_mod_comes_first_with_a_few_short_samples() {
        let long = "word ".repeat(40);
        let pages: Vec<&str> = std::iter::repeat_n(long.as_str(), 12).collect();
        let mods = hardcoded(&[
            found("small", &["Entry one\n\nof the log"], TextUse::Shown),
            found("settings", &["What this is for"], TextUse::Setting),
            found("books", &pages, TextUse::Shown),
        ]);
        assert_eq!(mods.len(), 2);
        assert_eq!(
            (
                mods[0].mod_id.as_str(),
                mods[0].count,
                mods[0].samples.len()
            ),
            ("books", 12, 10)
        );
        let views = views(&mods);
        assert_eq!(
            (
                views[0].jar.as_str(),
                views[0].count,
                views[0].samples.len()
            ),
            ("books-1.0.jar", 12, 5)
        );
        assert!(
            views[0]
                .samples
                .iter()
                .all(|sample| sample.chars().count() <= 80 && sample.ends_with('…'))
        );
        assert_eq!(views[1].samples, ["Entry one of the log"]);
    }
}
