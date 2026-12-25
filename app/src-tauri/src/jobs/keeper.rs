//! Jobs go on by themselves: one that was just started, the ones that wait
//! for their turn behind it, one a closed app or a crash cut short, and one
//! whose provider refused it for a while, also when the computer was off or
//! asleep in between. One runs at a time and stays inside what the person
//! approved ([`super::order::Approved`]).
//!
//! A run after a refusal only tries at first: its next real call asks the
//! provider, and nobody hears of it until that call got through.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use moru_translate::{Pause, PauseReason};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Notify;

use super::order::Approved;
use super::preparation::Run;
use super::*;
use crate::{read_json, safe_id, write_json};

const AUTO_FILE: &str = "auto.json";

pub(super) const MINUTE_MS: u64 = 60 * 1000;
/// Providers round the time they name to a minute.
const SLACK_MS: u64 = MINUTE_MS;
/// Minutes between tries while nobody says when a limit lifts.
const TRY_AGAIN_MINUTES: [u64; 3] = [15, 30, 60];
/// Runs that ended in the same kind of trouble before the person is asked.
const TROUBLES: u32 = 6;
/// How often waiting jobs are looked at. The time they wait for is the wall
/// clock's, so a computer that slept through it catches up on waking.
pub(super) const LOOK: Duration = Duration::from_secs(20);
/// Rows a window that opens in the middle of a run is shown.
const LINES_KEPT: usize = 60;

type Sink = Arc<dyn Fn(JobsEvent<'_>) + Send + Sync>;

/// What the window hears about jobs, whoever started them.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum JobsEvent<'a> {
    /// What the job's run says; `message` is a [`JobEvent`].
    Run { id: &'a str, message: &'a Value },
    /// That run ended.
    Done { id: &'a str, result: &'a JobResult },
    /// It ended in an error; `job` says what happens next.
    Failed { job: &'a Job, error: &'a str },
    /// Something about the job changed without a run.
    Job { job: &'a Job },
    /// A file of the translation is where it is used: in the game, or in a
    /// map's copy.
    Placed { id: &'a str, file: &'a str },
    /// The person asked to see the job from outside the window.
    Open { id: &'a str },
}

pub(crate) struct Keeper {
    /// When this app started: a job approved before it was cut short.
    since_ms: u64,
    sink: Mutex<Option<Sink>>,
    /// Goes up with every window that takes over the watch.
    watch: AtomicU64,
    taken_over: Notify,
    /// The run under way, as far as it spoke.
    said: Mutex<Option<Said>>,
    pub(super) runs: Notify,
    pub(super) steps: Notify,
    /// The states a full disk would not take, by job, so none is tried over
    /// and over. Held while any state is read and written back.
    unsaved: Mutex<HashMap<String, AutoState>>,
}

impl Default for Keeper {
    fn default() -> Self {
        Self {
            since_ms: now_ms(),
            sink: Mutex::default(),
            watch: AtomicU64::default(),
            taken_over: Notify::default(),
            said: Mutex::default(),
            runs: Notify::default(),
            steps: Notify::default(),
            unsaved: Mutex::default(),
        }
    }
}

/// What only the person can put right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Need {
    /// A price nobody showed them, or none on record.
    Approval,
    /// The cap is reached.
    Budget,
    /// The AI's account is out of credit.
    Credit,
    /// Its sign-in or key is missing or refused.
    SignIn,
    /// The model is not offered any more.
    Model,
    /// The pack's folder is gone or was replaced.
    Folder,
    /// The resource pack that was chosen for the map is.
    MapPack,
    /// The pack is another version now.
    Version,
    /// Nothing in it is left to translate.
    Nothing,
    /// The provider refused the batch.
    Batch,
    /// The disk is full or read-only.
    Disk,
    /// It failed again and again.
    Trouble,
}

impl Need {
    fn of_pause(reason: PauseReason) -> Option<Need> {
        Some(match reason {
            PauseReason::Budget => Need::Budget,
            PauseReason::Credit => Need::Credit,
            PauseReason::AccountRefused => Need::SignIn,
            PauseReason::BatchRefused => Need::Batch,
            PauseReason::Journal => Need::Disk,
            _ => return None,
        })
    }

    /// `None` for an error that may be gone the next time.
    pub(super) fn of_error(error: &str) -> Option<Need> {
        if error == crate::locations::REVOKED {
            return Some(Need::Folder);
        }
        let code = error.split_once(": ").map_or("", |(code, _)| code);
        Some(match code {
            "approval-needed" | "price-unseen" => Need::Approval,
            "version-changed" => Need::Version,
            "folder-gone" => Need::Folder,
            "map-pack-gone" | "map-pack-invalid" | "map-pack-large" => Need::MapPack,
            "nothing-to-translate" | "pack-empty" => Need::Nothing,
            "key-missing" => Need::SignIn,
            "model-unknown" | "signin-model" => Need::Model,
            // No known cause may be a busy computer: worth another try.
            "signin-network" | "signin-timed-out" | "signin-busy" | "signin-in-use"
            | "signin-failed" => return None,
            _ if code.starts_with("signin-") => Need::SignIn,
            _ => return None,
        })
    }
}

/// What a job waits for that comes by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WaitsFor {
    /// The provider's limit.
    Limit,
    /// The way to the provider.
    Network,
    /// Whatever its last run failed on.
    Retry,
}

/// Where a job stands, for a person.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Now {
    /// Its run is next once the one under way ends.
    Queued,
    Running,
    /// It goes on by itself at `at_ms`; `sure` when the provider named the
    /// time.
    Waiting {
        why: WaitsFor,
        at_ms: u64,
        sure: bool,
        error: Option<String>,
    },
    /// It waits for the person to go on, and nothing is wrong. `why` when a
    /// limit stopped it and it is told not to go on by itself.
    Paused {
        why: Option<PauseReason>,
    },
    Needs {
        what: Need,
        error: Option<String>,
    },
    Done,
    Stopped,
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
    /// Runs since then that did not get as far as its answer: no network
    /// yet, a drive that is not there.
    failed: u32,
    /// When the last of either was; 0 before the first.
    last_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs: Option<Need>,
    /// The person put the account right: worth a try at once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    fixed: bool,
    /// The last need the person was told of.
    #[serde(skip_serializing_if = "Option::is_none")]
    told: Option<Need>,
}

/// A job that goes on at `at_ms`, and in which order.
struct Due {
    /// What the person asked for first, then what waited longest.
    turn: (bool, u64),
    id: String,
    /// It only tries: the provider refused the last run.
    tries: bool,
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

    /// Soon again, then less often.
    fn after_trouble(&self) -> u64 {
        let minutes = 2u64.saturating_pow(self.failed.saturating_sub(1)).min(60);
        self.last_ms + minutes * MINUTE_MS
    }

    /// When the job of `pause`, paused at `paused_ms`, is tried next, and
    /// whether the provider named that time.
    fn after_refusal(&self, pause: &Pause, paused_ms: u64) -> (u64, bool) {
        if self.failed > 0 {
            return (self.after_trouble(), false);
        }
        match pause.resume_at_ms {
            Some(at) if self.last_ms < at => (at + SLACK_MS, true),
            _ => {
                let step = (self.refused as usize).min(TRY_AGAIN_MINUTES.len() - 1);
                let waited = TRY_AGAIN_MINUTES[step] * MINUTE_MS;
                (self.last_ms.max(paused_ms) + waited, false)
            }
        }
    }

    /// The state after a run at `now` that ended as `ended`.
    fn after(&self, ended: Ended<'_>, now: u64) -> Self {
        let kept = AutoState {
            on: self.on,
            last_ms: now,
            told: self.told,
            ..AutoState::default()
        };
        match ended {
            Ended::Itself => AutoState {
                on: self.on,
                ..AutoState::default()
            },
            Ended::Refused => AutoState {
                refused: self.refused + 1,
                ..kept
            },
            Ended::Unreachable => AutoState {
                refused: self.refused,
                failed: self.failed + 1,
                ..kept
            },
            Ended::Trouble(error) => AutoState {
                refused: self.refused,
                failed: self.failed + 1,
                needs: Need::of_error(error)
                    .or_else(|| (self.failed + 1 >= TROUBLES).then_some(Need::Trouble)),
                error: Some(error.to_owned()),
                ..kept
            },
        }
    }
}

/// How a run ended, for the next one.
#[derive(Clone, Copy)]
enum Ended<'a> {
    /// The job's record says it all.
    Itself,
    /// It only tried, and the provider still refuses.
    Refused,
    /// It only tried, and did not reach the provider.
    Unreachable,
    Trouble(&'a str),
}

/// What the run under way said: as little of it as a window needs to show
/// the run as if it had listened from the start.
struct Said {
    id: String,
    /// Whether windows hear it: not while it only tries.
    aloud: bool,
    count: u64,
    /// The last word on each thing, with its place among the others.
    latest: HashMap<String, (u64, Value)>,
    lines: VecDeque<Value>,
}

impl Said {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            aloud: false,
            count: 0,
            latest: HashMap::new(),
            lines: VecDeque::new(),
        }
    }

    fn keep(&mut self, message: Value) {
        let text = |name: &str| message[name].as_str().unwrap_or_default();
        let thing = match text("event") {
            "entry_done" | "entry_failed" | "corrected" => {
                if self.lines.len() == LINES_KEPT {
                    self.lines.pop_front();
                }
                self.lines.push_back(message);
                return;
            }
            // The job keeps its own record of them.
            "term_message" => return,
            "batch_finished" => {
                self.latest
                    .remove(&format!("batch {}", message["request_id"]));
                return;
            }
            "batch_started" => format!("batch {}", message["request_id"]),
            event @ "progress" => format!("{event} {}", text("file")),
            event @ "preparing" => format!("{event} {}", text("phase")),
            event @ "stage" => format!("{event} {}", text("stage")),
            event @ "model_switched" => format!("{event} {}", text("role")),
            event => event.to_owned(),
        };
        self.count += 1;
        self.latest.insert(thing, (self.count, message));
    }

    fn replay(&self, hear: impl Fn(&Value)) {
        let mut messages: Vec<&(u64, Value)> = self.latest.values().collect();
        messages.sort_unstable_by_key(|(place, _)| *place);
        messages
            .into_iter()
            .map(|(_, message)| message)
            .chain(&self.lines)
            .for_each(hear);
    }
}

/// A run's way to the window.
struct Voice<'a> {
    keeper: &'a Keeper,
    id: &'a str,
    control: JobControl,
    /// Why it ended, by its own word.
    ended: Mutex<Option<PauseReason>>,
}

impl Voice<'_> {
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
            message["job"]["now"] = serde_json::json!(Now::Running);
        }
        let mut said = lock(&self.keeper.said);
        let run = said.get_or_insert_with(|| Said::new(self.id));
        if run.aloud {
            self.keeper.tell(JobsEvent::Run {
                id: self.id,
                message: &message,
            });
            return run.keep(message);
        }
        run.keep(message);
        if !self.control.is_trying() {
            self.aloud(run);
        }
    }

    fn aloud(&self, run: &mut Said) {
        if !run.aloud {
            run.aloud = true;
            run.replay(|message| {
                self.keeper.tell(JobsEvent::Run {
                    id: self.id,
                    message,
                })
            });
        }
    }
}

impl Keeper {
    pub(super) fn tell(&self, event: JobsEvent<'_>) {
        let sink = lock(&self.sink).clone();
        if let Some(sink) = sink {
            sink(event);
        }
    }

    /// Tell `on_event` from now on, and what it needs of a run under way
    /// first. Answers which watch this is.
    pub(super) fn hear(&self, on_event: impl Fn(JobsEvent<'_>) + Send + Sync + 'static) -> u64 {
        // Under the lock runs speak with, so nothing is told twice.
        let said = lock(&self.said);
        *lock(&self.sink) = Some(Arc::new(on_event));
        if let Some(run) = said.as_ref().filter(|run| run.aloud) {
            run.replay(|message| {
                self.tell(JobsEvent::Run {
                    id: &run.id,
                    message,
                });
            });
        }
        self.watch.fetch_add(1, Ordering::SeqCst) + 1
    }
}

impl Workbench {
    /// Look after the jobs for as long as the app runs.
    pub async fn keep_going(self) {
        tokio::join!(self.keep_running(), self.keep_finishing());
    }

    async fn keep_running(&self) {
        loop {
            while self.run_due(now_ms()).await {}
            tokio::select! {
                () = tokio::time::sleep(LOOK) => {}
                () = self.0.keeper.runs.notified() => {}
            }
        }
    }

    /// Tell `on_event` about every job until another window asks. One that
    /// opens in the middle of a run hears what it needs of it first.
    pub async fn watch_jobs(
        &self,
        on_event: impl Fn(JobsEvent<'_>) + Send + Sync + 'static,
    ) -> Result<(), String> {
        let keeper = &self.0.keeper;
        let mine = keeper.hear(on_event);
        keeper.taken_over.notify_waiters();
        loop {
            let mut other = std::pin::pin!(keeper.taken_over.notified());
            other.as_mut().enable();
            if keeper.watch.load(Ordering::SeqCst) != mine {
                return Ok(());
            }
            other.await;
        }
    }

    /// Tell the window how the job stands now.
    /// Show the job in the window: a notification about it was clicked.
    pub fn open_in_window(&self, id: &str) {
        self.0.keeper.tell(JobsEvent::Open { id });
    }

    /// The first job that still goes on by itself: it runs, waits for its
    /// turn or out a limit, or its translation goes into the game once that
    /// is closed.
    pub fn at_work(&self) -> Option<String> {
        self.job_ids().into_iter().find(|id| {
            let Ok(job) = self.open_job(id) else {
                return false;
            };
            match self.now(&job).0 {
                Now::Running | Now::Queued | Now::Waiting { .. } => true,
                Now::Done => self.places_soon(&job),
                _ => false,
            }
        })
    }

    pub(crate) fn placed(&self, job: &JobDir, file: &str) {
        let id = &job.record.id;
        self.0.keeper.tell(JobsEvent::Placed { id, file });
    }

    pub(crate) fn tell_job(&self, id: &str) {
        if let Ok(job) = self.open_job(id).and_then(|job| self.view(&job, true)) {
            self.0.keeper.tell(JobsEvent::Job { job: &job });
        }
    }

    /// Whether the job goes on by itself; `on` `None` follows the settings.
    pub async fn set_auto_resume(&self, id: String, on: Option<bool>) -> Result<Job, String> {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            this.keep_auto(&job, |state| state.on = on)?;
            if !this.goes_on(&this.auto_state(&job)) {
                this.call_off(&id);
            }
            this.0.keeper.runs.notify_one();
            this.view(&job, true)
        })
        .await
    }

    fn auto_state(&self, job: &JobDir) -> AutoState {
        lock(&self.0.keeper.unsaved)
            .get(&job.record.id)
            .cloned()
            .unwrap_or_else(|| AutoState::load(&job.dir))
    }

    fn keep_auto(&self, job: &JobDir, change: impl FnOnce(&mut AutoState)) -> Result<(), String> {
        let mut unsaved = lock(&self.0.keeper.unsaved);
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

    /// Someone signed in, saved a key or topped up: what waited for that is
    /// worth a try.
    pub(crate) fn account_changed(&self) {
        for job in self.unfinished() {
            let state = self.auto_state(&job);
            let waited = matches!(
                self.stand(&job, &state),
                Now::Needs {
                    what: Need::SignIn | Need::Credit | Need::Model,
                    ..
                }
            );
            if waited
                && let Err(error) = self.keep_auto(&job, |state| {
                    state.needs = None;
                    state.fixed = true;
                })
            {
                moru_core::warn!("{} waits for its next look: {error}", job.record.id);
            }
        }
        self.0.keeper.runs.notify_one();
    }

    /// The job's folder is back: it goes on, and what follows it does too.
    pub(crate) fn job_found(&self, job: &JobDir) -> Result<(), String> {
        self.forget_tries(job)?;
        self.0.keeper.runs.notify_one();
        self.0.keeper.steps.notify_one();
        Ok(())
    }

    /// Settings no longer let jobs go on: neither do the tries that follow
    /// them.
    pub(crate) fn call_off_tries(&self) {
        for job in self.unfinished() {
            if !self.goes_on(&self.auto_state(&job)) {
                self.call_off(&job.record.id);
            }
        }
    }

    fn unfinished(&self) -> Vec<JobDir> {
        self.job_ids()
            .into_iter()
            .filter_map(|id| self.open_job(&id).ok())
            .filter(|job| matches!(job.record.state, JobState::Running | JobState::Paused))
            .collect()
    }

    pub(crate) fn job_ids(&self) -> Vec<String> {
        fs::read_dir(self.jobs_dir()).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                    .filter(|id| safe_id(id))
                    .collect()
            },
        )
    }

    fn goes_on(&self, state: &AutoState) -> bool {
        state
            .on
            .unwrap_or_else(|| self.settings().translation.auto_resume)
    }

    /// How the job stands, and whether it goes on by itself.
    pub(crate) fn now(&self, job: &JobDir) -> (Now, bool) {
        let state = self.auto_state(job);
        let live = lock(&self.0.operations)
            .get(&job.record.id)
            .is_some_and(|run| {
                run.as_ref()
                    .is_some_and(|(_, control)| !control.is_trying())
            });
        let now = if live && matches!(job.record.state, JobState::Running | JobState::Paused) {
            Now::Running
        } else {
            self.stand(job, &state)
        };
        (now, self.goes_on(&state))
    }

    /// [`Workbench::now`] of a job nothing runs.
    fn stand(&self, job: &JobDir, state: &AutoState) -> Now {
        let error = state.error.clone();
        let record = &job.record;
        match record.state {
            JobState::Completed => return Now::Done,
            JobState::Cancelled => return Now::Stopped,
            JobState::Running | JobState::Paused => {}
        }
        if let Some(what) = state.needs {
            return Now::Needs { what, error };
        }
        let pause = match &record.pause {
            Some(pause) if record.state == JobState::Paused => pause,
            None if record.state == JobState::Paused => return Now::Paused { why: None },
            // Approved, and nobody has it: it was cut short, or its turn is
            // still to come.
            _ => {
                let Some(approved) = Approved::load(&job.dir).filter(|_| !self.is_mock(job)) else {
                    return Now::Needs {
                        what: Need::Approval,
                        error,
                    };
                };
                if state.failed > 0 {
                    return Now::Waiting {
                        why: WaitsFor::Retry,
                        at_ms: state.after_trouble(),
                        sure: false,
                        error,
                    };
                }
                let cut_short = approved.at_ms < self.0.keeper.since_ms;
                return if cut_short && !self.goes_on(state) {
                    Now::Paused { why: None }
                } else {
                    Now::Queued
                };
            }
        };
        if let Some(what) = Need::of_pause(pause.reason) {
            return Now::Needs { what, error };
        }
        let why = match pause.reason {
            PauseReason::Quota | PauseReason::RateLimit => WaitsFor::Limit,
            PauseReason::Unreachable | PauseReason::BatchUnknown => WaitsFor::Network,
            _ => return Now::Paused { why: None },
        };
        if !self.goes_on(state) || self.is_mock(job) {
            return Now::Paused {
                why: Some(pause.reason),
            };
        }
        if !Approved::load(&job.dir).is_some_and(|approved| approved.covers_scope(job)) {
            return Now::Needs {
                what: Need::Approval,
                error,
            };
        }
        let (at_ms, sure) = state.after_refusal(pause, record.updated_ms);
        Now::Waiting {
            why,
            at_ms,
            sure,
            error,
        }
    }

    /// When the job goes on by itself, if its time has come at `now`.
    fn due(&self, job: &JobDir, now: u64) -> Option<Due> {
        let state = self.auto_state(job);
        let asked = |tries| Due {
            turn: (false, Approved::load(&job.dir).map_or(0, |it| it.at_ms)),
            id: job.record.id.clone(),
            tries,
        };
        let waited = |at_ms: u64| {
            (at_ms <= now).then(|| Due {
                turn: (true, at_ms),
                id: job.record.id.clone(),
                tries: true,
            })
        };
        match self.stand(job, &state) {
            _ if state.fixed => Some(asked(true)),
            Now::Queued => Some(asked(false)),
            Now::Waiting { at_ms, .. } => waited(at_ms),
            // Nobody says when the account was topped up; asking costs
            // nothing while it is not.
            Now::Needs {
                what: Need::Credit, ..
            } if self.goes_on(&state) => waited(
                state
                    .after_refusal(job.record.pause.as_ref()?, job.record.updated_ms)
                    .0,
            ),
            // The drive is back, or the folder is.
            Now::Needs {
                what: Need::Folder, ..
            } if self.goes_on(&state) && self.check_bound_instance(job).is_ok() => {
                Some(asked(true))
            }
            _ => None,
        }
    }

    /// Run the job whose turn it is at `now`, if any is and no other run is
    /// under way; whether one ran.
    pub(crate) async fn run_due(&self, now: u64) -> bool {
        if self.0.restart.closed() {
            return false;
        }
        let this = self.clone();
        blocking(move || {
            let mut due: Vec<Due> = this
                .unfinished()
                .iter()
                .filter_map(|job| this.due(job, now))
                .collect();
            due.sort_unstable_by(|a, b| (a.turn, &a.id).cmp(&(b.turn, &b.id)));
            // One that is held, by a person at its rows or by another app,
            // lets the next go first.
            Ok(due.iter().any(|due| this.go_on(due, now)))
        })
        .await
        .unwrap_or(false)
    }

    fn go_on(&self, due: &Due, now: u64) -> bool {
        let id = due.id.as_str();
        let keeper = &self.0.keeper;
        let control = if due.tries {
            JobControl::unattended()
        } else {
            JobControl::new()
        };
        let voice = Voice {
            keeper,
            id,
            control: control.clone(),
            ended: Mutex::default(),
        };
        let emit = |event: JobEvent<'_>| voice.say(event);
        let result = {
            let Ok(run) = Run::new(self, id, control.clone(), &emit) else {
                return false;
            };
            // It may have been stopped, changed or deleted meanwhile.
            let Ok(job) = self.open_job(id) else {
                return false;
            };
            if self.due(&job, now).is_none() {
                return false;
            }
            run.execute(job)
        };
        if control.is_trying() && control.is_cancelled() {
            // The person's own work took its place.
            *lock(&keeper.said) = None;
            return false;
        }
        let through = !control.is_trying();
        let reason = *lock(&voice.ended);
        let ended = match &result {
            Err(error) => Ended::Trouble(error),
            Ok(_) if through => Ended::Itself,
            Ok(_) if reason.is_some_and(|reason| reason != PauseReason::Unreachable) => {
                Ended::Refused
            }
            Ok(_) => Ended::Unreachable,
        };
        if let Ok(job) = self.open_job(id)
            && let Err(error) = self.keep_auto(&job, |state| *state = state.after(ended, now))
        {
            moru_core::warn!("when {id} goes on next could not be saved: {error}");
        }
        {
            let mut said = lock(&keeper.said);
            if through && let Some(run) = said.as_mut() {
                voice.aloud(run);
            }
            *said = None;
        }
        self.log_run(id, through, &result);
        match (&result, through) {
            (Ok(result), true) => {
                // What was decided about its next run is in the view too.
                let job = self.open_job(id).and_then(|job| self.view(&job, true));
                let result = JobResult {
                    job: job.unwrap_or_else(|_| result.job.clone()),
                    ..result.clone()
                };
                keeper.tell(JobsEvent::Done {
                    id,
                    result: &result,
                });
            }
            (Err(error), true) => {
                if let Ok(job) = self.open_job(id).and_then(|job| self.view(&job, true)) {
                    keeper.tell(JobsEvent::Failed { job: &job, error });
                }
            }
            _ => self.tell_job(id),
        }
        keeper.steps.notify_one();
        self.tell_need(id);
        true
    }

    fn log_run(&self, id: &str, through: bool, result: &Result<JobResult, String>) {
        let logs = &self.0.logs;
        match result {
            Err(error) => logs.line(format_args!("job {id}: run failed: {error}")),
            Ok(_) if !through => logs.line(format_args!("job {id}: tried, not let through")),
            Ok(result) => {
                let Job { state, pause, .. } = &result.job;
                let why = pause.as_ref().map_or(String::new(), |pause| {
                    format!(" ({}) {}", pause.reason.as_str(), pause.detail)
                });
                logs.line(format_args!("job {id}: {}{why}", state.as_str()));
            }
        }
    }

    /// Say once that the job waits for something only the person can do.
    fn tell_need(&self, id: &str) {
        let Ok(job) = self.open_job(id) else { return };
        let Now::Needs { what, .. } = self.now(&job).0 else {
            return;
        };
        if self.auto_state(&job).told == Some(what) {
            return;
        }
        self.notify_need(&job, what);
        if let Err(error) = self.keep_auto(&job, |state| state.told = Some(what)) {
            moru_core::warn!("that {id} was told could not be saved: {error}");
        }
    }

    /// Give up job `id`'s run while it only tries.
    pub(super) fn call_off(&self, id: &str) {
        if let Some(Some((_, control))) = lock(&self.0.operations).get(id) {
            control.give_way();
        }
    }
}

#[cfg(test)]
mod tests;
