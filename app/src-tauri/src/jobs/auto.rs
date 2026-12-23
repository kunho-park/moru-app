//! A job its provider's limit paused goes on by itself once the limit lifts,
//! also when the app or the computer was off or asleep then. Without a known
//! time its next real batch asks at growing intervals. It stays inside what
//! the person last approved for the job, never runs beside other work, and
//! nobody sees a try the provider refuses: the job stays paused as it was.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use moru_translate::{Pause, PauseReason};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Notify;

use super::budget::RunBudget;
use super::*;
use crate::{read_json, safe_id, write_json};

const AUTO_FILE: &str = "auto.json";
const APPROVED_FILE: &str = "approved.json";

const MINUTE_MS: u64 = 60 * 1000;
/// Providers round the time they name to a minute.
const SLACK_MS: u64 = MINUTE_MS;
/// Minutes between tries while nobody says when the limit lifts.
const TRY_AGAIN_MINUTES: [u64; 3] = [15, 30, 60];
/// How often the paused jobs are looked at. The time they wait for is the
/// wall clock's, so a computer that slept through it catches up on waking.
const LOOK: Duration = Duration::from_secs(20);

pub(super) const NEEDS_APPROVAL: &str =
    "This run needs your approval: resume the translation yourself once.";

type Sink = Arc<dyn Fn(AutoEvent<'_>) + Send + Sync>;

/// What the window hears about jobs that go on by themselves.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AutoEvent<'a> {
    /// What the job's run says, from the start, once a call got through;
    /// `message` is a [`JobEvent`].
    Run {
        id: &'a str,
        message: &'a Value,
    },
    /// That run returned.
    Done {
        id: &'a str,
        result: &'a JobResult,
    },
    Failed {
        id: &'a str,
        error: &'a str,
    },
    /// A try got nothing: the job waits for the next one, or for the person.
    Waiting {
        job: &'a Job,
    },
}

#[derive(Default)]
pub(crate) struct AutoResume {
    sink: Mutex<Option<Sink>>,
    /// Goes up with every window that takes over the watch.
    watch: AtomicU64,
    wake: Notify,
    /// The states a full disk would not take, by job, so none is tried over
    /// and over. Held while any state is read and written back.
    unsaved: Mutex<HashMap<String, AutoState>>,
}

/// What a job keeps about going on by itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct AutoState {
    /// The job's own switch; none follows the settings'.
    #[serde(skip_serializing_if = "Option::is_none")]
    on: Option<bool>,
    /// Tries the provider refused since the job last ran.
    refused: u32,
    /// Tries that did not get as far as its answer: no network yet, a drive
    /// that is not there.
    failed: u32,
    last_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// The run would go past what was approved.
    needs_approval: bool,
}

/// When and whether a paused job goes on by itself.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct AutoView {
    on: bool,
    /// Unix ms; `None` while it waits for the person.
    at_ms: Option<u64>,
    /// The time is a try's: nobody says when the limit lifts.
    probing: bool,
    needs_approval: bool,
    /// Why the last try never reached the provider.
    error: Option<String>,
}

/// What the person agreed to when the job last asked. A run nobody asked for
/// goes no further.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Approved {
    cap_usd: Option<f64>,
    /// A model's price was unknown, so nothing caps the total.
    unpriced: bool,
    upload: bool,
    /// The jars it named for mod packs of their own.
    pub(super) jars: Option<BTreeSet<String>>,
    scope: Scope,
    lines: usize,
}

impl AutoState {
    fn load(dir: &Path) -> Self {
        // Unreadable, it starts over: at worst one try too many.
        read_json(&dir.join(AUTO_FILE))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        write_json(&dir.join(AUTO_FILE), self)
    }

    /// When the job of `pause`, paused at `paused_ms`, is tried next.
    fn next(&self, pause: &Pause, paused_ms: u64) -> u64 {
        if self.failed > 0 {
            // The provider was not asked: soon again, then less often.
            let minutes = 2u64.saturating_pow(self.failed - 1).min(60);
            return self.last_ms + minutes * MINUTE_MS;
        }
        match pause.resume_at_ms {
            Some(at) if self.last_ms < at => at + SLACK_MS,
            _ => {
                let step = (self.refused as usize).min(TRY_AGAIN_MINUTES.len() - 1);
                self.last_ms.max(paused_ms) + TRY_AGAIN_MINUTES[step] * MINUTE_MS
            }
        }
    }
}

impl Approved {
    pub(super) fn new(
        job: &JobDir,
        budget: &RunBudget,
        upload: bool,
        jars: Option<&BTreeSet<String>>,
    ) -> Self {
        Self {
            cap_usd: budget.cap,
            unpriced: budget.unpriced_model.is_some(),
            upload,
            jars: jars.cloned(),
            scope: job.record.options.scope.clone().unwrap_or_default(),
            lines: budget.work.pending,
        }
    }

    pub(super) fn load(job: &JobDir) -> Option<Self> {
        read_json(&job.dir.join(APPROVED_FILE)).ok().flatten()
    }

    pub(super) fn save(&self, job: &JobDir) -> Result<(), String> {
        write_json(&job.dir.join(APPROVED_FILE), self)
    }

    /// `budget` for a run nobody asked for: under the cap that was approved,
    /// whatever the rest is thought to cost now. An error when the run would
    /// send, spend or publish more than the person agreed to.
    pub(super) fn hold(
        &self,
        job: &JobDir,
        budget: RunBudget,
        upload: bool,
    ) -> Result<RunBudget, String> {
        let within = self.covers_scope(job)
            && budget.work.pending <= self.lines
            && (self.upload || !upload)
            && (self.unpriced || budget.unpriced_model.is_none())
            && (self.unpriced || self.cap_usd.is_some() || budget.cap.is_none());
        if !within {
            return Err(NEEDS_APPROVAL.into());
        }
        Ok(RunBudget {
            cap: budget.cap.and(self.cap_usd),
            ..budget
        })
    }

    fn covers_scope(&self, job: &JobDir) -> bool {
        job.record
            .options
            .scope
            .as_ref()
            .unwrap_or(&Scope::default())
            .within(&self.scope)
    }
}

/// What a run nobody asked for says. Until it gets through, the window
/// hears nothing of it.
struct Quiet {
    id: String,
    control: JobControl,
    sink: Sink,
    held: Mutex<Vec<Value>>,
    /// Why it ended, by its own word.
    ended: Mutex<Option<PauseReason>>,
}

impl Quiet {
    fn show(&self, held: &mut Vec<Value>) {
        for message in held.drain(..) {
            (self.sink)(AutoEvent::Run {
                id: &self.id,
                message: &message,
            });
        }
    }

    fn say(&self, event: JobEvent<'_>) {
        match &event {
            // Batches are out: it waits for them like any slow run.
            JobEvent::Lane(LaneEvent::RemoteBatches { batches, .. }) if *batches > 0 => {
                self.control.let_through();
            }
            JobEvent::Lane(LaneEvent::Paused { pause }) => {
                *lock(&self.ended) = Some(pause.reason);
            }
            _ => {}
        }
        let Ok(mut message) = serde_json::to_value(&event) else {
            return;
        };
        if let JobEvent::Started { .. } = event {
            // Whoever hears this hears of a run under way.
            message["job"]["state"] = "running".into();
            message["job"]["pause"] = Value::Null;
            message["job"]["auto_resume"] = Value::Null;
        }
        let mut held = lock(&self.held);
        // Reading a pack counts its files one by one; the last count of a
        // phase says it all.
        let phase = message.get("phase");
        if phase.is_some() && held.last().and_then(|last| last.get("phase")) == phase {
            held.pop();
        }
        held.push(message);
        if !self.control.is_trying() {
            self.show(&mut held);
        }
    }
}

impl Workbench {
    /// Look after the jobs that go on by themselves and tell `on_event`, for
    /// as long as the caller waits. A window that reloads takes over from
    /// the one before.
    pub async fn watch_auto_resume(
        &self,
        on_event: impl Fn(AutoEvent<'_>) + Send + Sync + 'static,
    ) -> Result<(), String> {
        let auto = &self.0.auto;
        *lock(&auto.sink) = Some(Arc::new(on_event));
        let mine = auto.watch.fetch_add(1, Ordering::SeqCst) + 1;
        auto.wake.notify_waiters();
        while auto.watch.load(Ordering::SeqCst) == mine {
            // One after another, the longest due first.
            while self.resume_due(now_ms()).await {}
            tokio::select! {
                () = tokio::time::sleep(LOOK) => {}
                () = auto.wake.notified() => {}
            }
        }
        Ok(())
    }

    /// Whether the job goes on by itself; `on` `None` follows the settings.
    pub async fn set_auto_resume(&self, id: String, on: Option<bool>) -> Result<Job, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            this.keep_auto(&job, |state| state.on = on)?;
            if !this.auto_on(&this.auto_state(&job)) {
                this.call_off(&id);
            }
            this.0.auto.wake.notify_waiters();
            this.view(&job, true)
        })
        .await
    }

    fn auto_state(&self, job: &JobDir) -> AutoState {
        lock(&self.0.auto.unsaved)
            .get(&job.record.id)
            .cloned()
            .unwrap_or_else(|| AutoState::load(&job.dir))
    }

    fn keep_auto(&self, job: &JobDir, change: impl FnOnce(&mut AutoState)) -> Result<(), String> {
        let mut unsaved = lock(&self.0.auto.unsaved);
        let kept = unsaved.remove(&job.record.id);
        let before = kept.unwrap_or_else(|| AutoState::load(&job.dir));
        let mut state = before.clone();
        change(&mut state);
        if state == before {
            return Ok(());
        }
        state.save(&job.dir).inspect_err(|_| {
            unsaved.insert(job.record.id.clone(), state);
        })
    }

    /// The person runs the job themselves: whatever the tries came to is over.
    pub(super) fn forget_tries(&self, job: &JobDir) -> Result<(), String> {
        self.keep_auto(job, |state| {
            *state = AutoState {
                on: state.on,
                ..AutoState::default()
            }
        })
    }

    fn auto_on(&self, state: &AutoState) -> bool {
        state
            .on
            .unwrap_or_else(|| self.settings().translation.auto_resume)
    }

    /// `None` unless a limit that lifts by itself paused the job.
    pub(crate) fn auto_view(&self, job: &JobDir) -> Option<AutoView> {
        let pause =
            job.record.pause.as_ref().filter(|pause| {
                matches!(pause.reason, PauseReason::Quota | PauseReason::RateLimit)
            })?;
        if job.record.state != JobState::Paused || self.is_mock(job) {
            return None;
        }
        let state = self.auto_state(job);
        let on = self.auto_on(&state);
        let approved = Approved::load(job).is_some_and(|approved| approved.covers_scope(job));
        let needs_approval = !approved || state.needs_approval;
        Some(AutoView {
            on,
            at_ms: (on && !needs_approval).then(|| state.next(pause, job.record.updated_ms)),
            probing: state.failed > 0 || pause.resume_at_ms.is_none_or(|at| at <= state.last_ms),
            needs_approval,
            error: state.error,
        })
    }

    /// Try the paused job due longest at `now`, if any is and nothing else
    /// runs. Returns whether one was tried.
    pub(crate) async fn resume_due(&self, now: u64) -> bool {
        if self.restart_blocker().is_some() {
            return false;
        }
        let Some(sink) = lock(&self.0.auto.sink).clone() else {
            return false;
        };
        let this = self.clone();
        blocking(move || {
            Ok(this
                .next_due(now)
                .is_some_and(|id| this.try_again(&id, now, sink)))
        })
        .await
        .unwrap_or(false)
    }

    fn next_due(&self, now: u64) -> Option<String> {
        fs::read_dir(self.jobs_dir())
            .ok()?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|id| safe_id(id))
            .filter_map(|id| {
                let job = self.open_job(&id).ok()?;
                let at = self.auto_view(&job)?.at_ms.filter(|at| *at <= now)?;
                Some((at, id))
            })
            .min()
            .map(|(_, id)| id)
    }

    /// One run of a paused job that nobody asked for just now.
    fn try_again(&self, id: &str, now: u64, sink: Sink) -> bool {
        let control = JobControl::unattended();
        let quiet = Quiet {
            id: id.to_owned(),
            control: control.clone(),
            sink: sink.clone(),
            held: Mutex::default(),
            ended: Mutex::default(),
        };
        let emit = |event: JobEvent<'_>| quiet.say(event);
        let result = {
            // Someone else got to the job, or to work, first.
            let Ok(run) = preparation::Run::new(self, id, control.clone(), &emit) else {
                return false;
            };
            let Ok(mut job) = self.open_job(id) else {
                return false;
            };
            let due = self.auto_view(&job).and_then(|view| view.at_ms);
            if due.is_none_or(|at| at > now) {
                return false;
            }
            let settings = self.settings();
            let upload = preparation::keep_upload(self, &mut job, &settings, true);
            run.execute(job, settings, upload, true)
        };
        if control.is_trying() && control.is_cancelled() {
            // The person's own work took its place.
            return false;
        }
        let through = !control.is_trying();
        if through {
            quiet.show(&mut lock(&quiet.held));
        }
        let reason = *lock(&quiet.ended);
        let Ok(job) = self.open_job(id) else {
            return true;
        };
        let kept = self.keep_auto(&job, |state| {
            *state = AutoState {
                on: state.on,
                last_ms: now,
                ..match &result {
                    _ if through => AutoState::default(),
                    Ok(_) if reason.is_some_and(|reason| reason != PauseReason::Unreachable) => {
                        AutoState {
                            refused: state.refused + 1,
                            ..AutoState::default()
                        }
                    }
                    Ok(_) => AutoState {
                        refused: state.refused,
                        failed: state.failed + 1,
                        ..AutoState::default()
                    },
                    Err(error) => AutoState {
                        refused: state.refused,
                        failed: state.failed + 1,
                        needs_approval: error == NEEDS_APPROVAL,
                        error: Some(error.clone()),
                        ..AutoState::default()
                    },
                }
            }
        });
        if let Err(error) = kept {
            eprintln!("warning: when {id} is tried next could not be saved: {error}");
        }
        match (&result, through) {
            (Ok(result), true) => sink(AutoEvent::Done { id, result }),
            (Err(error), true) => sink(AutoEvent::Failed { id, error }),
            _ => {
                if let Ok(job) = self.view(&job, true) {
                    sink(AutoEvent::Waiting { job: &job });
                }
            }
        }
        true
    }

    /// Give up job `id`'s try unless it already got through.
    fn call_off(&self, id: &str) {
        if let Some(Some((_, control))) = lock(&self.0.operations).get(id)
            && control.is_trying()
        {
            control.cancel();
        }
    }
}

#[cfg(test)]
mod tests;
