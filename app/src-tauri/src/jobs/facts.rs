//! What a job can show of itself besides numbers: what it made out about the
//! pack, the names it settled on, and a few of its finished lines.

use moru_core::placeholder::{Pattern, count_placeholders, outline};
use moru_translate::scope::TextKind;

use super::*;
use crate::read_json;

const NAMES: usize = 60;
const SAMPLES: usize = 3;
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

/// In the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Told {
    Quest,
    /// What someone says, or a map does.
    Dialogue,
    Book,
    /// An item, a block or a creature.
    Name,
    Line,
}

/// A finished line as a player reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    kind: TextKind,
    file: String,
    key: String,
    source: String,
    text: String,
    /// A reviewer or a check put it right.
    corrected: bool,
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
        self.look(id, |review| Ok(samples(&review.list(ReviewFilter::All)?)))
            .await
    }
}

/// How well a row shows a translation, the smallest best; `None` when it
/// says little on its own.
fn worth(row: &ReviewRow) -> Option<(Told, usize)> {
    let text = row.translated_text.as_deref()?;
    // The game fills something in there that is not known here.
    let whole = |text: &str| {
        count_placeholders(text).iter().all(|(pattern, _)| {
            use Pattern::{JavaFormat, JsTemplate, NamedPlaceholder, PercentName};
            !matches!(
                pattern,
                JavaFormat | JsTemplate | NamedPlaceholder | PercentName
            )
        })
    };
    if !row.errors.is_empty() || text == row.source_text || !whole(&row.source_text) || !whole(text)
    {
        return None;
    }
    let source = outline(&row.source_text);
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
            return Some((Told::Name, words.abs_diff(3)));
        }
    }
    let length = source.chars().count();
    if !TELLS.contains(&length) || words < 5 || !source.ends_with(['.', '!', '?', '…', '"']) {
        return None;
    }
    let told = match kind {
        TextKind::Quests => Told::Quest,
        TextKind::World => Told::Dialogue,
        TextKind::Books => Told::Book,
        _ => Told::Line,
    };
    // Between two alike, the one that was put right shows more of the work.
    Some((
        told,
        2 * length.abs_diff(80) + usize::from(row.corrected.is_none()),
    ))
}

/// The best line of each kind, then the next best of any.
fn samples(rows: &[ReviewRow]) -> Vec<Sample> {
    let mut best: Vec<(Told, usize, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(at, row)| worth(row).map(|(told, off)| (told, off, at)))
        .collect();
    best.sort_unstable();
    let mut turns: Vec<(usize, Told, usize)> = Vec::with_capacity(best.len());
    for (told, _, at) in best {
        let turn = match turns.last() {
            Some(&(turn, last, _)) if last == told => turn + 1,
            _ => 0,
        };
        turns.push((turn, told, at));
    }
    turns.sort_unstable();
    turns.truncate(SAMPLES);
    turns.sort_unstable_by_key(|&(turn, told, _)| (told, turn));
    let show = |&(_, _, at): &(usize, Told, usize)| {
        let row = &rows[at];
        Sample {
            kind: TextKind::of(&row.id.file),
            file: row.id.file.clone(),
            key: row.id.key.clone(),
            source: outline(&row.source_text),
            text: outline(row.translated_text.as_deref().unwrap_or_default()),
            corrected: row.corrected.is_some(),
        }
    };
    turns.iter().map(show).collect()
}

#[cfg(test)]
mod tests;
