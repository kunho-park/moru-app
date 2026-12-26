//! A second look at the pictures once the translation is in them. What came
//! out wrong, cut off or illegible, is worse than the original: such a
//! picture stays as it was.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::{Handle, RuntimeFlavor};

use super::{Drawn, OpenRedraw, Read, Readings, kept_at, part, sheet};
use crate::budget::Role;
use crate::caller::Caller;
use crate::job::{JobControl, JobDir, source_digest};
use crate::lane::{EventSink, TransportPolicy};
use crate::model::TranslationModel;
use crate::prompt;

/// How much of a text somebody has to read in the picture for it to be there.
/// Small letters on a map are hard to tell apart, and one misread is no harm.
const READABLE: f32 = 0.6;

/// What somebody saw in the picture with its translation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Proof {
    /// The texts that were in it.
    of: String,
    /// What is wrong with it; nothing when it may be shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wrong: Vec<String>,
}

impl Proof {
    fn stamp(texts: &[Option<&str>]) -> String {
        let texts = serde_json::to_string(texts).expect("texts serialize");
        source_digest(&texts)
    }

    pub fn is_bad(&self) -> bool {
        !self.wrong.is_empty()
    }

    pub fn refuses(&self, texts: &[Option<&str>]) -> bool {
        self.is_bad() && self.of == Self::stamp(texts)
    }
}

/// What looking at a job's pictures once more uses besides the job.
pub(crate) struct ProofRun<'a> {
    pub drawn: &'a [Drawn],
    pub store: Option<&'a Path>,
    pub open: OpenRedraw<'a>,
    /// The first that sees looks.
    pub models: &'a [&'a dyn TranslationModel],
    pub control: &'a JobControl,
    pub events: EventSink<'a>,
    pub transport: &'a TransportPolicy,
}

/// Draw every picture that has a translation in `texts`, by the keys of its
/// rows, and have it looked at beside the original. Without an answer it
/// counts as good: nothing here holds a job up.
pub(crate) async fn prove(
    job: &JobDir,
    run: ProofRun<'_>,
    mut readings: Readings,
    texts: &HashMap<&str, &str>,
) {
    let texts_of = |read: &Read| read.texts(|key| texts.get(key).copied());
    // Frames of one picture share their rows, and what is said of one holds
    // for all.
    let mut rows = HashSet::new();
    let open: Vec<(&Drawn, String)> = run
        .drawn
        .iter()
        .filter_map(|drawn| {
            let read = readings.read.get(&drawn.id)?;
            let texts = texts_of(read);
            let stamp = Proof::stamp(&texts);
            let known = read.proof.as_ref().is_some_and(|proof| proof.of == stamp);
            let new = !known && texts.iter().any(Option::is_some);
            (new && rows.insert(&read.key)).then_some((drawn, stamp))
        })
        .collect();
    let Some(model) = run.models.iter().find(|model| model.sees()) else {
        return;
    };
    if open.is_empty() {
        return;
    }
    let mut redraw = match blocking(|| (run.open)(job, readings.clone())) {
        Ok(redraw) => redraw,
        Err(error) => return moru_core::warn!("the new pictures were not looked at: {error}"),
    };
    let caller = Caller::new(
        job,
        *model,
        Role::Pictures,
        run.control,
        run.events,
        run.transport,
        job.record.options.max_concurrent.max(1),
    );
    let looked = async |drawn: &Drawn, stamp, sheet, read: &Read, left: Vec<String>| {
        let texts = texts_of(read);
        let set = read.reading.pieces.iter().zip(&texts).enumerate();
        let set = set.filter(|(at, _)| !left.contains(&read.row(*at)));
        let (replaced, new): (Vec<&str>, Vec<&str>) = set
            .filter_map(|(_, (piece, text))| Some((piece.text.as_str(), (*text)?)))
            .unzip();
        let record = &job.record;
        let messages = prompt::proof(&record.source, &record.target, &drawn.place, &replaced);
        let answer = caller.ask_about(&messages, &part(sheet)).await?.ok()?;
        let wrong = wrong(&answer, &new)?;
        Some((drawn.id.clone(), Proof { of: stamp, wrong }))
    };
    let mut proofs = Vec::new();
    {
        let at_once = caller.limiter.maximum();
        let mut queue = open.into_iter();
        let mut running = FuturesUnordered::new();
        loop {
            while running.len() < at_once
                && !run.control.is_stopping()
                && let Some((drawn, stamp)) = queue.next()
            {
                let new = blocking(|| redraw.redrawn(&drawn.id, texts));
                let old = (drawn.image)();
                let Some((new, left)) = new.filter(|(new, _)| *new != old) else {
                    continue;
                };
                let (read, sheet) = (&readings.read[&drawn.id], sheet::both(&old, &new));
                running.push(looked(drawn, stamp, sheet, read, left));
            }
            match running.next().await {
                Some(proof) => proofs.extend(proof),
                None => break,
            }
        }
    }
    if proofs.is_empty() {
        return;
    }
    for (id, proof) in proofs {
        if proof.is_bad() {
            moru_core::warn!(
                "the picture {id} stays as it was: {}",
                proof.wrong.join("; ")
            );
            // The next job with this picture has it read anew.
            if let Some(store) = run.store {
                let _ = fs::remove_file(kept_at(store, &id));
            }
        }
        let key = readings.read[&id].key.clone();
        for read in readings.read.values_mut().filter(|read| read.key == key) {
            read.proof = Some(proof.clone());
        }
    }
    if let Err(error) = readings.save(job) {
        moru_core::warn!("keeping what the new pictures look like: {error}");
    }
}

/// Fetching fonts and drawing take a while, and the rest of the run goes on.
fn blocking<T>(work: impl FnOnce() -> T) -> T {
    match Handle::current().runtime_flavor() {
        RuntimeFlavor::CurrentThread => work(),
        _ => tokio::task::block_in_place(work),
    }
}

/// What an answer finds wrong in a picture that should say `texts`; `None`
/// when it is no answer.
fn wrong(answer: &str, texts: &[&str]) -> Option<Vec<String>> {
    let answer = prompt::parse_object(answer).ok()?;
    let list = |name: &str| -> Option<Vec<&str>> {
        let list = answer.get(name)?.as_array()?;
        let said = list.iter().filter_map(Value::as_str);
        Some(
            said.map(str::trim)
                .filter(|said| !said.is_empty())
                .collect(),
        )
    };
    let reads = list("reads")?;
    let all = reads.concat();
    let mut wrong: Vec<String> = texts
        .iter()
        .filter(|text| !reads.iter().chain([&&*all]).any(|read| says(read, text)))
        .map(|text| format!("{text:?} can't be read in it"))
        .collect();
    let named = |name, what: &str| {
        let list = list(name).unwrap_or_default().into_iter();
        list.map(|said| format!("{what}: {said}"))
            .collect::<Vec<_>>()
    };
    wrong.extend(named("left", "of the old lettering is left"));
    wrong.extend(named("lost", "gone"));
    Some(wrong)
}

/// Whether most letters of `text` are in `read`, in their order.
fn says(read: &str, text: &str) -> bool {
    let letters = |text: &str| -> Vec<char> {
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let (read, text) = (letters(read), letters(text));
    // The longest run of letters both have, with others between them.
    let mut row = vec![0usize; read.len() + 1];
    for letter in &text {
        let mut before = 0;
        for (at, other) in read.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = match letter == other {
                true => before + 1,
                false => above.max(row[at]),
            };
            before = above;
        }
    }
    row[read.len()] as f32 >= text.len() as f32 * READABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_there_when_most_of_its_letters_are_read() {
        for (read, text, there) in [
            ("중요 안내:", "중요\n안내:", true),
            ("쭝요 안내", "중요 안내:", true),
            ("신상", "신작", false),
            ("KILL DILL", "킬 딜", false),
            ("", "신작", false),
            // Nothing to read is there.
            ("", "!!!", true),
        ] {
            assert_eq!(says(read, text), there, "{read} · {text}");
        }
    }

    #[test]
    fn an_answer_tells_what_is_wrong_or_that_nothing_is() {
        let of = |answer: &str| wrong(answer, &["우리 동네 꿀", "신작"]);
        assert_eq!(
            of(r#"{"reads": ["우리 동네 꿀", "신작"], "left": [], "lost": []}"#),
            Some(Vec::new())
        );
        // Told line by line, and nothing said of the rest.
        assert_eq!(
            of(r#"{"reads": ["우리", "동네 꿀", "신작!"]}"#),
            Some(Vec::new())
        );
        let found =
            of(r#"{"reads": ["우리 동네 꿀"], "left": ["the D of DIPS"], "lost": ["red ribbon"]}"#);
        assert_eq!(found.unwrap().len(), 3);
        assert_eq!(of("It looks fine."), None);
        assert_eq!(of(r#"{"left": []}"#), None);
    }
}
