//! What a job can show of itself besides numbers: what it made out about the
//! pack, the names it settled on, and a few of its finished lines.

use moru_core::placeholder::count_placeholders;
use moru_translate::scope::TextKind;

use super::*;
use crate::read_json;

const NAMES: usize = 60;
const SAMPLES: usize = 4;
/// A line a person reads in one look, and that says something.
const TELLS: std::ops::RangeInclusive<usize> = 24..=150;

#[derive(Serialize)]
pub struct DecidedName {
    source: String,
    target: String,
}

#[derive(Serialize)]
pub struct JobFacts {
    /// What all who work on it were told ([`moru_translate::brief::Brief`]),
    /// as it is on disk; none before it is written.
    brief: Option<serde_json::Value>,
    /// Names with one translation everywhere, the last settled first.
    names: Vec<DecidedName>,
    /// All there are.
    decided: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SampleKind {
    Quest,
    /// What someone says, or a map does.
    Dialogue,
    Book,
    /// An item, a block or a creature.
    Name,
    Line,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    pub(crate) kind: SampleKind,
    pub(crate) file: String,
    pub(crate) key: String,
    pub(crate) source: String,
    pub(crate) text: String,
}

impl Workbench {
    pub async fn job_facts(&self, id: String) -> Result<JobFacts, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            let pair = LangPair::new(&job.record.source, &job.record.target);
            let terms = job.checkpoint.terms(&pair).map_err(detail)?;
            // Until a first round is over its parts are on their own.
            let mut settled: Vec<_> = terms
                .ledger
                .entries()
                .chain(if terms.curated { &[][..] } else { &terms.kept })
                .filter(|entry| entry.target() != entry.source)
                .collect();
            settled.sort_by_key(|entry| std::cmp::Reverse(entry.version));
            let name = |entry: &&moru_translate::terms::LedgerEntry| DecidedName {
                source: entry.source.clone(),
                target: entry.target().to_owned(),
            };
            Ok(JobFacts {
                brief: read_json(&job.dir.join("brief.json"))?,
                names: settled.iter().take(NAMES).map(name).collect(),
                decided: settled.len(),
            })
        })
        .await
    }

    /// A few finished lines worth showing, of different kinds.
    pub async fn job_samples(&self, id: String) -> Result<Vec<Sample>, String> {
        self.review(id, |review| Ok(samples(review.list(ReviewFilter::All)?)))
            .await
    }
}

/// How well a row shows a translation, the smallest best; `None` when it
/// says little on its own.
fn worth(row: &ReviewRow) -> Option<(SampleKind, usize)> {
    let text = row.translated_text.as_deref()?;
    let source = row.source_text.trim();
    let plain = |text: &str| {
        count_placeholders(text).is_empty() && !text.contains(['\n', '\\', '§', '<', '{', '$'])
    };
    if !row.errors.is_empty() || text == row.source_text || !plain(source) || !plain(text) {
        return None;
    }
    let length = source.chars().count();
    let words = source.split_whitespace().count();
    let kind = TextKind::of(&row.id.file);
    if kind == TextKind::Language {
        let named = ["item.", "block.", "entity.", "enchantment.", "biome."];
        let key = row.id.key.as_str();
        // `item.mod.sword` is a name, `item.mod.sword.desc` is not.
        let name = named.iter().any(|start| key.starts_with(start))
            && key.split('.').count() <= 3
            && (2..=4).contains(&words);
        if name {
            return Some((SampleKind::Name, words.abs_diff(3)));
        }
    }
    if !TELLS.contains(&length) || words < 5 || !source.ends_with(['.', '!', '?', '…', '"']) {
        return None;
    }
    let kind = match kind {
        TextKind::Quests => SampleKind::Quest,
        TextKind::World => SampleKind::Dialogue,
        TextKind::Books => SampleKind::Book,
        _ => SampleKind::Line,
    };
    Some((kind, length.abs_diff(80)))
}

/// The best line of each kind, then the next best of any.
fn samples(rows: Vec<ReviewRow>) -> Vec<Sample> {
    let mut best: Vec<(SampleKind, usize, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(at, row)| worth(row).map(|(kind, off)| (kind, off, at)))
        .collect();
    best.sort_unstable();
    // One of each kind first.
    let mut round: Vec<(usize, SampleKind, usize)> = Vec::with_capacity(best.len());
    let (mut last, mut nth) = (None, 0);
    for (kind, _, at) in best {
        nth = if last == Some(kind) { nth + 1 } else { 0 };
        last = Some(kind);
        round.push((nth, kind, at));
    }
    round.sort_unstable();
    let mut shown: Vec<Sample> = round
        .into_iter()
        .take(SAMPLES)
        .map(|(_, kind, at)| {
            let row = &rows[at];
            Sample {
                kind,
                file: row.id.file.clone(),
                key: row.id.key.clone(),
                source: row.source_text.clone(),
                text: row.translated_text.clone().unwrap_or_default(),
            }
        })
        .collect();
    shown.sort_by_key(|sample| sample.kind);
    shown
}

#[cfg(test)]
mod tests;
