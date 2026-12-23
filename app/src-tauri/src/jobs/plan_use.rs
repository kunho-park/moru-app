//! What a job took of a subscription's limits, where the provider says how
//! much of them is used. The person's own use in the meantime counts too:
//! nobody tells the two apart.

use std::collections::BTreeMap;
use std::path::Path;

use moru_llm::plan::{Span, Used, used};
use moru_translate::JobDir;
use serde::Serialize;

use crate::{lock, read_json, write_json};

const FILE: &str = "plan-use.json";
/// Providers round when a limit starts over.
const SAME_MS: u64 = 10 * 60 * 1000;

/// Percent of each limit, by provider.
type Taken = BTreeMap<String, BTreeMap<Span, f64>>;

/// What the job's runs took of one plan's limits, 0 to 100 and more than
/// that over several of its hours.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct PlanUse {
    provider: String,
    session: Option<f64>,
    week: Option<f64>,
}

/// One limit through a run.
#[derive(Clone, Copy)]
struct Meter {
    from: Used,
    last: Used,
    /// Before it started over.
    earlier: f64,
}

impl Meter {
    fn new(from: Used) -> Self {
        Self {
            from,
            last: from,
            earlier: 0.0,
        }
    }

    fn read(&mut self, now: Used) {
        let resets = self.last.resets_ms.zip(now.resets_ms);
        let same = resets.is_none_or(|(a, b)| a.abs_diff(b) < SAME_MS);
        if !same || now.percent < self.last.percent {
            self.earlier += self.last.percent - self.from.percent;
            self.from = Used {
                percent: 0.0,
                ..now
            };
        }
        self.last = now;
    }

    fn taken(&self) -> f64 {
        self.earlier + self.last.percent - self.from.percent
    }
}

/// What a run takes of the plans it uses.
pub(super) struct Meters {
    providers: Vec<String>,
    read: std::sync::Mutex<BTreeMap<(String, Span), Meter>>,
}

impl Meters {
    /// From what each of `providers` said before the run.
    pub(super) fn new(providers: Vec<String>, now: u64) -> Self {
        let mut read = BTreeMap::new();
        for provider in &providers {
            for (span, used) in used(provider) {
                // An old word about hours that are over says nothing now.
                if used.resets_ms.is_some_and(|at| at > now) {
                    read.insert((provider.clone(), span), Meter::new(used));
                }
            }
        }
        Self {
            providers,
            read: read.into(),
        }
    }

    /// An answer came.
    pub(super) fn look(&self) {
        let mut read = lock(&self.read);
        for provider in &self.providers {
            for (span, now) in used(provider) {
                read.entry((provider.clone(), span))
                    .and_modify(|meter| meter.read(now))
                    .or_insert_with(|| Meter::new(now));
            }
        }
    }

    /// Add it to what the job's earlier runs took.
    pub(super) fn keep(&self, dir: &Path) -> Result<(), String> {
        let read = lock(&self.read);
        if read.is_empty() {
            return Ok(());
        }
        let mut taken = load(dir);
        for ((provider, span), meter) in &*read {
            let spans = taken.entry(provider.clone()).or_default();
            *spans.entry(*span).or_default() += meter.taken().max(0.0);
        }
        write_json(&dir.join(FILE), &taken)
    }
}

fn load(dir: &Path) -> Taken {
    read_json(&dir.join(FILE))
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(crate) fn of(job: &JobDir) -> Vec<PlanUse> {
    load(&job.dir)
        .into_iter()
        .map(|(provider, spans)| PlanUse {
            provider,
            session: spans.get(&Span::Session).copied(),
            week: spans.get(&Span::Week).copied(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_that_starts_over_counts_on() {
        let at = |percent, hours: u64| Used {
            percent,
            resets_ms: Some(hours * 3_600_000),
        };
        let mut meter = Meter::new(at(80.0, 5));
        meter.read(at(97.0, 5));
        assert_eq!(meter.taken(), 17.0);
        // The next five hours.
        meter.read(at(4.0, 10));
        meter.read(at(9.0, 10));
        assert_eq!(meter.taken(), 26.0);
    }

    #[test]
    fn a_jobs_runs_add_up() {
        let dir = tempfile::tempdir().unwrap();
        let used = |percent| Used {
            percent,
            resets_ms: None,
        };
        for (from, to) in [(10.0, 12.0), (30.0, 35.0)] {
            let mut meter = Meter::new(used(from));
            meter.read(used(to));
            let meters = Meters {
                providers: Vec::new(),
                read: BTreeMap::from([(("openai-codex".into(), Span::Session), meter)]).into(),
            };
            meters.keep(dir.path()).unwrap();
        }
        assert_eq!(load(dir.path())["openai-codex"][&Span::Session], 7.0);
    }
}
