//! moru.gg's candidates for the terms a job's questions are about, shown on
//! the question cards as evidence only (A22): never applied, never sent to a
//! model. Each batch of questions is one lookup of the terms not looked up
//! yet, for a job whose terms may go to moru.gg at all. What moru.gg answered
//! stays with the job until the app closes; a lookup that fails shows
//! nothing and goes again with the next batch.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use moru_translate::JobDir;
use moru_web_client::{
    CancellationToken, CandidateGroup, CandidateLookup, CandidateState, WebError,
};
use serde::Serialize;

use crate::{Workbench, blocking, lock};

/// Terms one lookup carries at most (contract).
const MAX_LOOKUP: usize = 200;
/// Terms one call may name: a job keeps 2,000 term messages.
const MAX_TERMS: usize = 2_000;
const MAX_TERM_UNITS: usize = 64;
/// Evidence that comes later than this is not worth waiting for.
const LOOKUP_TIME: Duration = Duration::from_secs(10);

/// What moru.gg answered, per job.
#[derive(Default)]
pub(crate) struct Candidates(Mutex<HashMap<String, Known>>);

#[derive(Default)]
struct Known {
    /// Terms moru.gg answered for, lowercased.
    asked: HashSet<String>,
    /// Its contested groups, by lowercased term.
    contested: HashMap<String, Vec<TermCandidates>>,
}

/// A group moru.gg's contributors have not settled: its candidates, most
/// backed first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TermCandidates {
    /// The term as the question has it.
    pub term: String,
    pub key_scope: Vec<String>,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub target: String,
    /// People backing it.
    pub contributors: u32,
}

impl Workbench {
    /// The contested groups for `terms` of job `id`, looking up the ones
    /// moru.gg has not answered for yet.
    pub async fn term_candidates(
        &self,
        id: String,
        terms: Vec<String>,
    ) -> Result<Vec<TermCandidates>, String> {
        let this = self.clone();
        // Asking about a job's terms sends them: the same rule as proposing.
        let job = blocking(move || {
            let job = this.open_job(&id)?;
            Ok(this.proposes(&job).then_some(job))
        })
        .await?;
        let Some(job) = job else {
            return Ok(Vec::new());
        };
        let terms = askable(terms);
        let id = job.record.id.clone();
        let unknown: Vec<String> = {
            let known = lock(&self.0.candidates.0);
            let asked = known.get(&id).map(|known| &known.asked);
            terms
                .iter()
                .filter(|term| !asked.is_some_and(|asked| asked.contains(&term.to_lowercase())))
                .take(MAX_LOOKUP)
                .cloned()
                .collect()
        };
        if !unknown.is_empty()
            && let Some(groups) = self.candidate_groups(&job, &unknown).await
        {
            let mut known = lock(&self.0.candidates.0);
            let known = known.entry(id.clone()).or_default();
            known
                .asked
                .extend(unknown.iter().map(|term| term.to_lowercase()));
            for group in contested(groups) {
                known
                    .contested
                    .entry(group.term.to_lowercase())
                    .or_default()
                    .push(group);
            }
        }
        let known = lock(&self.0.candidates.0);
        let Some(known) = known.get(&id) else {
            return Ok(Vec::new());
        };
        Ok(terms
            .iter()
            .flat_map(|term| {
                known
                    .contested
                    .get(&term.to_lowercase())
                    .into_iter()
                    .flatten()
                    .map(|group| TermCandidates {
                        term: term.clone(),
                        ..group.clone()
                    })
            })
            .collect())
    }

    /// moru.gg's groups for `sources`; `None` when it could not be asked.
    async fn candidate_groups(
        &self,
        job: &JobDir,
        sources: &[String],
    ) -> Option<Vec<CandidateGroup>> {
        let token = self.web_token().await.ok()?;
        let web = self.web_client(token).ok()?;
        let lookup = CandidateLookup {
            source_lang: Some(job.record.source.clone()),
            target_lang: job.record.target.clone(),
            sources: sources.to_vec(),
        };
        let cancel = CancellationToken::new();
        match tokio::time::timeout(LOOKUP_TIME, web.glossary_candidates(&lookup, &cancel)).await {
            Ok(Ok(groups)) => Some(groups),
            // A site before the route has no candidates for anything; today's
            // `/api/glossary/[id]` answers a POST with 405.
            Ok(Err(WebError::Http {
                status: 404 | 405, ..
            })) => Some(Vec::new()),
            Ok(Err(error)) => {
                eprintln!("warning: moru.gg candidates were not read: {error}");
                None
            }
            Err(_) => {
                cancel.cancel();
                None
            }
        }
    }
}

/// Terms moru.gg can be asked about, each once, in the order given.
fn askable(terms: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    terms
        .into_iter()
        .take(MAX_TERMS)
        .map(|term| term.trim().to_owned())
        .filter(|term| {
            !term.is_empty()
                && term.encode_utf16().count() <= MAX_TERM_UNITS
                && !term.contains(char::is_control)
                && seen.insert(term.to_lowercase())
        })
        .collect()
}

/// The groups still contested, as the cards show them.
fn contested(groups: Vec<CandidateGroup>) -> Vec<TermCandidates> {
    groups
        .into_iter()
        .filter(|group| group.state == CandidateState::Contested && !group.candidates.is_empty())
        .map(|group| TermCandidates {
            term: group.source,
            key_scope: group.key_scope,
            candidates: group
                .candidates
                .into_iter()
                .map(|candidate| Candidate {
                    target: candidate.target,
                    contributors: candidate.contributors,
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use moru_web_client::CandidateText;

    use super::*;

    fn group(source: &str, state: CandidateState, targets: &[(&str, u32)]) -> CandidateGroup {
        CandidateGroup {
            source: source.into(),
            key_scope: Vec::new(),
            state,
            candidates: targets
                .iter()
                .enumerate()
                .map(|(at, (target, contributors))| CandidateText {
                    target: (*target).into(),
                    contributors: *contributors,
                    leading: at == 0,
                })
                .collect(),
        }
    }

    #[test]
    fn only_contested_groups_become_evidence() {
        let groups = vec![
            group(
                "Sunken Shrine",
                CandidateState::Contested,
                &[("가라앉은 성지", 3), ("침몰 신전", 2)],
            ),
            group("Nether Star", CandidateState::Vanilla, &[("네더의 별", 0)]),
            group("Brass Ingot", CandidateState::Settled, &[("황동 주괴", 5)]),
            group("Ether Gem", CandidateState::Locked, &[("에테르 보석", 1)]),
            group("Void Lantern", CandidateState::Unknown, &[("공허 랜턴", 1)]),
            group("Mana Pool", CandidateState::Contested, &[]),
        ];
        assert_eq!(
            contested(groups),
            [TermCandidates {
                term: "Sunken Shrine".into(),
                key_scope: Vec::new(),
                candidates: vec![
                    Candidate {
                        target: "가라앉은 성지".into(),
                        contributors: 3
                    },
                    Candidate {
                        target: "침몰 신전".into(),
                        contributors: 2
                    },
                ],
            }]
        );
    }

    #[test]
    fn terms_are_asked_once_each_and_only_when_moru_gg_takes_them() {
        assert_eq!(
            askable(vec![
                " Sunken Shrine ".into(),
                "sunken shrine".into(),
                String::new(),
                "x".repeat(65),
                "Bad\u{7}".into(),
                "Storm Hammer".into(),
            ]),
            ["Sunken Shrine", "Storm Hammer"]
        );
    }
}
