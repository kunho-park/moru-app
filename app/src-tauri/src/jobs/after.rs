//! What follows a finished translation by itself: its files, the game it came
//! from (a map gets its translated copy beside it) and moru.gg. Every step is
//! kept with the job as done, waiting or failed, so a closed app, a running
//! game or a lost network only puts it off.

use std::collections::{BTreeSet, HashSet};
use std::sync::Mutex;

use moru_core::jar::HardcodedMod;
use moru_runtime::PublishError;
use moru_translate::review::IN_USE;
use moru_web_client::{RefusalReason, WebError};
use serde::Deserialize;

use super::keeper::{LOOK, MINUTE_MS};
use super::preparation::Translated;
use super::*;
use crate::apply::{ApplyOutcome, Before, UndoOutcome};
use crate::locations::REVOKED;
use crate::web::Unshared;
use crate::{read_json, write_json};

const AFTER_FILE: &str = "after.json";
/// The mods and texts one report names at most.
const REPORTED_MODS: usize = 15;
const REPORTED_TEXTS: usize = 10;

/// What follows a translation, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishStep {
    /// The files a person can open.
    Files,
    /// Into the game, or for a map its translated copy or resource pack.
    Place,
    /// To moru.gg.
    Share,
}

impl FinishStep {
    const ALL: [FinishStep; 3] = [FinishStep::Files, FinishStep::Place, FinishStep::Share];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StepState {
    /// Not asked for.
    #[default]
    Off,
    Todo,
    Done,
    Failed,
}

/// What a step waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hold {
    /// The game to close.
    Game,
    /// The person's word that the game is closed: nothing else can tell.
    GameUnsure,
    /// The game's folder, on a drive that is not there now.
    Folder,
    /// No way to the site.
    Network,
    /// The site: its limit, one that is down or too old for it.
    Site,
    /// A name: the pack has none to be shared under.
    Name,
}

impl Hold {
    /// Whether waiting is of no use without the person.
    fn asks(self) -> bool {
        matches!(self, Hold::GameUnsure | Hold::Name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Step {
    state: StepState,
    #[serde(skip_serializing_if = "Option::is_none")]
    hold: Option<Hold>,
    /// Tries since it began to wait.
    tries: u32,
    next_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// What the run found that the site is told with the translation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Found {
    failed: usize,
    unsupported: usize,
    hardcoded: Vec<HardcodedMod>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct After {
    files: Step,
    place: Step,
    share: Step,
    #[serde(skip_serializing_if = "Option::is_none")]
    found: Option<Found>,
    /// What was written beside a map: its copy, or its resource pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    copy: Option<Copied>,
    /// Pictures with their words translated in what was written.
    pictures: usize,
    /// The person was told that it is done.
    told: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Copied {
    /// Which of the two it is.
    #[serde(default)]
    way: MapWay,
    /// The folder that opens: the copy itself, or the one its zip is in.
    directory: String,
    path: String,
    zip: bool,
    /// What the job delivered then.
    #[serde(default)]
    stamp: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct CopyView {
    way: MapWay,
    directory: String,
    path: String,
    zip: bool,
    /// Lines of the job changed since.
    behind: bool,
}

/// How one step stands, for a person.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct StepView {
    /// `off`, `waiting`, `doing`, `done` or `failed`.
    pub(super) state: &'static str,
    pub(super) hold: Option<Hold>,
    /// When it is tried again by itself.
    at_ms: Option<u64>,
    pub(super) error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct AfterView {
    pub(super) files: StepView,
    pub(super) place: StepView,
    pub(super) share: StepView,
    copy: Option<CopyView>,
    pictures: usize,
}

/// What a step came to.
pub(crate) enum Taken {
    Done,
    /// The files, and how many pictures in them have their words translated.
    Made(usize),
    Copied(Copied, usize),
    Wait(Hold, Option<String>, Option<Duration>),
    Failed(String),
}

/// The steps being taken now, and the jobs that have any left.
#[derive(Default)]
pub(crate) struct Finishing {
    doing: Mutex<HashSet<(String, FinishStep)>>,
    /// Jobs whose lease a step has, or is about to.
    holds: Mutex<HashSet<String>>,
    /// `None` until the jobs were looked through once.
    left: Mutex<Option<BTreeSet<String>>>,
}

impl Step {
    fn when(on: bool) -> Self {
        Self {
            state: if on { StepState::Todo } else { StepState::Off },
            ..Self::default()
        }
    }

    fn settle(&mut self, taken: Taken, now: u64) {
        *self = match taken {
            Taken::Done | Taken::Made(_) | Taken::Copied(..) => Step {
                state: StepState::Done,
                ..Step::default()
            },
            Taken::Failed(error) => Step {
                state: StepState::Failed,
                error: Some(error),
                ..Step::default()
            },
            Taken::Wait(hold, error, after) => {
                let tries = if self.hold == Some(hold) {
                    self.tries + 1
                } else {
                    1
                };
                let wait_ms = match hold {
                    // Looked at every time: it costs nothing.
                    Hold::Game | Hold::Folder => 0,
                    _ if hold.asks() => 0,
                    _ => after.map_or_else(
                        || 2u64.saturating_pow(tries - 1).min(60) * MINUTE_MS,
                        |after| after.as_millis() as u64,
                    ),
                };
                Step {
                    state: StepState::Todo,
                    hold: Some(hold),
                    tries,
                    next_ms: now + wait_ms,
                    error,
                }
            }
        };
    }

    /// Whether it is to be taken at `now` without the person.
    fn due(&self, now: u64) -> bool {
        self.state == StepState::Todo && self.next_ms <= now && !self.hold.is_some_and(Hold::asks)
    }

    fn view(&self, doing: bool) -> StepView {
        let state = match self.state {
            _ if doing => "doing",
            StepState::Off => "off",
            StepState::Todo => "waiting",
            StepState::Done => "done",
            StepState::Failed => "failed",
        };
        StepView {
            state,
            hold: self.hold.filter(|_| !doing),
            at_ms: (self.state == StepState::Todo && self.next_ms > 0 && !doing)
                .then_some(self.next_ms),
            error: self.error.clone(),
        }
    }
}

impl After {
    fn load(dir: &Path) -> Option<Self> {
        read_json(&dir.join(AFTER_FILE)).ok().flatten()
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        write_json(&dir.join(AFTER_FILE), self)
    }

    fn step(&mut self, kind: FinishStep) -> &mut Step {
        match kind {
            FinishStep::Files => &mut self.files,
            FinishStep::Place => &mut self.place,
            FinishStep::Share => &mut self.share,
        }
    }

    fn steps(&self) -> [&Step; 3] {
        [&self.files, &self.place, &self.share]
    }

    /// Whether anything of it comes by itself still.
    fn is_open(&self) -> bool {
        !self.told
            || self
                .steps()
                .iter()
                .any(|step| step.state == StepState::Todo)
    }
}

impl From<PublishError> for Taken {
    fn from(error: PublishError) -> Self {
        let text = error.to_string();
        match error {
            PublishError::Prepare(_) => folder_or_failed(text),
            // The same uploader's translation of the same version is updated
            // in place, so one whose answer was lost goes again.
            PublishError::Upload(ref cause) if error.may_have_registered() => {
                Taken::Wait(on_the_way(cause), Some(text), None)
            }
            PublishError::Upload(error) => error.into(),
        }
    }
}

impl From<Unshared> for Taken {
    fn from(error: Unshared) -> Self {
        match error {
            Unshared::Unnamed => Taken::Wait(Hold::Name, None, None),
            Unshared::Refused(error) => error.into(),
        }
    }
}

/// Who has to be there again for what `error` stopped: the network, or a site
/// that answered with something else.
fn on_the_way(error: &WebError) -> Hold {
    match error {
        WebError::Timeout(_) | WebError::Network(_) | WebError::Cancelled => Hold::Network,
        _ => Hold::Site,
    }
}

impl From<WebError> for Taken {
    fn from(error: WebError) -> Self {
        let text = Some(error.to_string());
        let hold = on_the_way(&error);
        match error {
            WebError::Timeout(_) | WebError::Network(_) | WebError::Protocol { .. } => {
                Taken::Wait(hold, text, None)
            }
            WebError::Http {
                status: 429,
                retry_after,
                ..
            } => Taken::Wait(
                Hold::Site,
                text,
                Some(retry_after.unwrap_or(Duration::from_secs(30 * 60))),
            ),
            WebError::Http { status: 500.., .. } => Taken::Wait(hold, text, None),
            // It was lost on the way, and goes up whole the next time.
            WebError::Refused(refusal) if refusal.reason == RefusalReason::Missing => {
                Taken::Wait(hold, text, None)
            }
            WebError::NotOffered(_) => {
                Taken::Wait(Hold::Site, text, Some(Duration::from_secs(24 * 60 * 60)))
            }
            error => Taken::Failed(error.to_string()),
        }
    }
}

fn folder_or_failed(error: String) -> Taken {
    if error == REVOKED {
        Taken::Wait(Hold::Folder, None, None)
    } else {
        Taken::Failed(error)
    }
}

impl Workbench {
    /// The run finished: what the person asked for follows.
    pub(super) fn begin_after(&self, job: &JobDir, run: &Translated) -> Result<(), String> {
        let options = &job.record.options;
        let mine = !self.is_example(job);
        let mut hardcoded = run.hardcoded.clone();
        hardcoded.sort_by_key(|found| std::cmp::Reverse(found.count));
        hardcoded.truncate(REPORTED_MODS);
        for found in &mut hardcoded {
            found.strings.truncate(REPORTED_TEXTS);
        }
        self.keep_after(
            job,
            &After {
                files: Step::when(!options.map),
                // One that is in the game already is brought up to date there.
                place: Step::when(mine && (options.apply || self.has_apply(job))),
                share: Step::when(mine && self.shares(job)),
                found: Some(Found {
                    failed: run.stats.failed_entries,
                    unsupported: run.unsupported.len(),
                    hardcoded,
                }),
                copy: None,
                pictures: 0,
                told: false,
            },
        )
    }

    /// The job's translation came from moru.gg: only the game is left.
    pub(crate) fn begin_taken(&self, job: &JobDir) -> Result<(), String> {
        let after = After {
            files: Step::when(!job.record.options.map),
            place: Step::when(job.record.options.apply),
            told: true,
            ..After::default()
        };
        self.keep_after(job, &after)
    }

    /// Whether the job goes to moru.gg by itself: the person started it that
    /// way, and did not turn sharing off in the settings since.
    pub(crate) fn shares(&self, job: &JobDir) -> bool {
        let since = lock(&self.0.preferences).private_before_ms;
        job.record.options.auto_publish
            && self.web_origin().is_some()
            && super::order::approved_ms(job) >= since
    }

    /// Sharing was turned off in the settings: what waited to be shared does
    /// not go out any more.
    pub(crate) fn withdraw_sharing(&self) {
        for id in self.job_ids() {
            // One that is held is on its way already.
            let Ok(_lease) = self.lease_to_change(&id) else {
                continue;
            };
            let Ok(job) = self.open_job(&id) else {
                continue;
            };
            let waits =
                After::load(&job.dir).is_some_and(|after| after.share.state == StepState::Todo);
            if waits && let Err(error) = self.drop_step(&job, FinishStep::Share) {
                moru_core::warn!("{id} may still be shared: {error}");
            }
        }
    }

    fn keep_after(&self, job: &JobDir, after: &After) -> Result<(), String> {
        after.save(&job.dir)?;
        if let Some(left) = lock(&self.0.finishing.left).as_mut() {
            left.insert(job.record.id.clone());
        }
        self.0.keeper.steps.notify_one();
        Ok(())
    }

    /// What became of a job; for one finished by an app that did none of this
    /// by itself, what was done by hand.
    fn after(&self, job: &JobDir) -> After {
        let by_hand = |done: bool| Step {
            state: if done {
                StepState::Done
            } else {
                StepState::Off
            },
            ..Step::default()
        };
        After::load(&job.dir).unwrap_or_else(|| After {
            files: by_hand(self.auto_folder(job).is_some()),
            place: by_hand(self.has_apply(job)),
            share: by_hand(matches!(self.receipt(job), Ok(Some(_)))),
            told: true,
            ..After::default()
        })
    }

    /// How what follows a finished translation stands.
    pub(crate) fn after_view(&self, job: &JobDir) -> Option<AfterView> {
        if job.record.state != JobState::Completed {
            return None;
        }
        let after = self.after(job);
        let doing = lock(&self.0.finishing.doing);
        let view = |step: &Step, kind| step.view(doing.contains(&(job.record.id.clone(), kind)));
        Some(AfterView {
            files: view(&after.files, FinishStep::Files),
            place: view(&after.place, FinishStep::Place),
            share: view(&after.share, FinishStep::Share),
            pictures: after.pictures,
            copy: after.copy.as_ref().map(|copy| CopyView {
                way: copy.way,
                directory: copy.directory.clone(),
                path: copy.path.clone(),
                zip: copy.zip,
                behind: copy.stamp.is_some() && stamp(job).is_ok_and(|now| now != copy.stamp),
            }),
        })
    }

    /// Take a step now that failed or waits: the person asked. `game_closed`
    /// is their word that the game does not run.
    pub async fn take_step(
        &self,
        id: String,
        step: FinishStep,
        game_closed: bool,
    ) -> Result<Job, String> {
        let this = self.clone();
        let job = id.clone();
        blocking(move || {
            let _lease = this.lease_to_change(&job)?;
            let job = this.open_job(&job)?;
            if job.record.state != JobState::Completed {
                return Err("Only a finished translation can be put to use.".into());
            }
            let mut after = this.after(&job);
            *after.step(step) = Step::when(true);
            after.told = true;
            this.keep_after(&job, &after)
        })
        .await?;
        self.take(&id, step, now_ms(), game_closed).await;
        self.view_of(id).await
    }

    pub(crate) async fn view_of(&self, id: String) -> Result<Job, String> {
        let this = self.clone();
        blocking(move || this.open_job(&id).and_then(|job| this.view(&job, true))).await
    }

    /// The person undid or turned down a step: it stays undone.
    pub(crate) fn drop_step(&self, job: &JobDir, step: FinishStep) -> Result<(), String> {
        let Some(mut after) = After::load(&job.dir) else {
            return Ok(());
        };
        *after.step(step) = Step::default();
        after.save(&job.dir)
    }

    /// The step was taken some other way than by itself.
    pub(crate) fn step_done(&self, job: &JobDir, step: FinishStep) -> Result<(), String> {
        let Some(mut after) = After::load(&job.dir) else {
            return Ok(());
        };
        after.step(step).settle(Taken::Done, now_ms());
        after.save(&job.dir)
    }

    /// The person named the pack: it can be shared now.
    pub(crate) fn job_named(&self, job: &JobDir) -> Result<(), String> {
        match After::load(&job.dir) {
            Some(mut after) if after.share.hold == Some(Hold::Name) => {
                after.share = Step::when(true);
                self.keep_after(job, &after)
            }
            _ => Ok(()),
        }
    }

    pub(super) async fn keep_finishing(&self) {
        loop {
            self.finish_due(now_ms()).await;
            tokio::select! {
                () = tokio::time::sleep(LOOK) => {}
                () = self.0.keeper.steps.notified() => {}
            }
        }
    }

    /// Take every step whose time has come at `now`.
    pub(crate) async fn finish_due(&self, now: u64) {
        for id in self.jobs_left().await {
            self.finish_job(id, now).await;
        }
    }

    pub(crate) async fn finish_job(&self, id: String, now: u64) {
        for step in FinishStep::ALL {
            self.take(&id, step, now, false).await;
        }
        let this = self.clone();
        let _ = blocking(move || {
            this.tell_finished(&id);
            Ok(())
        })
        .await;
    }

    /// The jobs something of this is left for.
    async fn jobs_left(&self) -> Vec<String> {
        let this = self.clone();
        blocking(move || {
            let mut left = lock(&this.0.finishing.left);
            let ids = match left.take() {
                Some(ids) => ids.into_iter().collect(),
                None => this.job_ids(),
            };
            let ids: BTreeSet<String> = ids
                .into_iter()
                .filter(|id| {
                    After::load(&this.jobs_dir().join(id)).is_some_and(|after| after.is_open())
                })
                .collect();
            let list = ids.iter().cloned().collect();
            *left = Some(ids);
            Ok(list)
        })
        .await
        .unwrap_or_default()
    }

    /// Whether something of what follows the job is on its way, or waits for
    /// nothing but the game to close.
    pub(super) fn places_soon(&self, job: &JobDir) -> bool {
        let Some(after) = After::load(&job.dir) else {
            return false;
        };
        after.steps().iter().any(|step| {
            step.state == StepState::Todo && matches!(step.hold, None | Some(Hold::Game))
        })
    }

    /// Whether what holds the job only reads its rows.
    pub(crate) fn finishing(&self, id: &str) -> bool {
        lock(&self.0.finishing.holds).contains(id)
    }

    /// Take one step of the job if it is due.
    async fn take(&self, id: &str, kind: FinishStep, now: u64, game_closed: bool) {
        lock(&self.0.finishing.holds).insert(id.to_owned());
        self.take_if_due(id, kind, now, game_closed).await;
        lock(&self.0.finishing.holds).remove(id);
    }

    async fn take_if_due(&self, id: &str, kind: FinishStep, now: u64, game_closed: bool) {
        let this = self.clone();
        let key = id.to_owned();
        let ready = blocking(move || {
            // Whoever reads it is through in a moment; a run keeps it, and the
            // next look finds it.
            let lease = this
                .lease_in_turn(&key, None, || false)
                .map_err(String::from)?;
            let job = this.open_job(&key)?;
            let mut after = After::load(&job.dir).ok_or("Nothing is left to do.")?;
            if job.record.state != JobState::Completed || !after.step(kind).due(now) {
                return Ok(None);
            }
            if kind == FinishStep::Place
                && let Some(taken) = this.still_held(&job, game_closed)
            {
                // Waiting on is no news.
                if after.step(kind).hold == held(&taken) {
                    return Ok(None);
                }
                after.step(kind).settle(taken, now);
                after.save(&job.dir)?;
                drop(lease);
                this.tell_job(&key);
                return Ok(None);
            }
            Ok(Some((lease, job)))
        })
        .await;
        let Ok(Some((lease, job))) = ready else {
            return;
        };
        let doing = (id.to_owned(), kind);
        lock(&self.0.finishing.doing).insert(doing.clone());
        self.tell_job(id);
        let taken = match kind {
            FinishStep::Files => self.make_files(id.to_owned()).await,
            FinishStep::Place => self.place(id.to_owned(), game_closed).await,
            FinishStep::Share => self.share(&job, lease).await,
        };
        lock(&self.0.finishing.doing).remove(&doing);
        // Somebody works on the job right now: the step is taken at the next look.
        if matches!(&taken, Taken::Failed(error) if error.contains(IN_USE)) {
            self.tell_job(id);
            return;
        }
        if let Taken::Failed(error) | Taken::Wait(_, Some(error), _) = &taken {
            self.0.logs.line(format_args!(
                "job {id}: {kind:?} did not go through: {error}"
            ));
        }
        let kept = After::load(&job.dir).map_or(Ok(()), |mut after| {
            match &taken {
                Taken::Made(pictures) => after.pictures = *pictures,
                Taken::Copied(copy, pictures) => {
                    after.copy = Some(copy.clone());
                    after.pictures = *pictures;
                }
                _ => {}
            }
            after.step(kind).settle(taken, now);
            after.save(&job.dir)
        });
        if let Err(error) = kept {
            moru_core::warn!("how {id} went on could not be saved: {error}");
        }
        self.tell_job(id);
    }

    /// What keeps the translation out of its game now, without touching
    /// anything.
    fn still_held(&self, job: &JobDir, game_closed: bool) -> Option<Taken> {
        if let Err(error) = self.check_bound_instance(job) {
            return (error == REVOKED).then_some(Taken::Wait(Hold::Folder, None, None));
        }
        if job.record.options.map {
            return None;
        }
        match self.game_of(job) {
            Ok(crate::GameState::Running) => Some(Taken::Wait(Hold::Game, None, None)),
            Ok(crate::GameState::Unknown) if !game_closed => {
                Some(Taken::Wait(Hold::GameUnsure, None, None))
            }
            _ => None,
        }
    }

    async fn make_files(&self, id: String) -> Taken {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            this.export_into(&job, &job.dir.join("exports"))
        })
        .await
        .map_or_else(folder_or_failed, |files| Taken::Made(files.pictures))
    }

    async fn place(&self, id: String, game_closed: bool) -> Taken {
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            if job.record.options.map {
                let way = job.record.options.map_way();
                let (directory, path, zip, pictures) = match way {
                    MapWay::Pack => {
                        let pack = this.pack_map_beside(&job)?;
                        (pack.directory, pack.path, true, 0)
                    }
                    MapWay::Copy => {
                        let copy = this.copy_map_beside(&job)?;
                        (copy.directory, copy.path, copy.zip, copy.pictures)
                    }
                };
                let copy = Copied {
                    way,
                    directory,
                    path,
                    zip,
                    stamp: stamp(&job)?,
                };
                return Ok(Taken::Copied(copy, pictures));
            }
            this.put_into_game(&job, game_closed)
        })
        .await
        .unwrap_or_else(folder_or_failed)
    }

    /// Into the job's instance, in place of an earlier translation there.
    fn put_into_game(&self, job: &JobDir, game_closed: bool) -> Result<Taken, String> {
        let Ok(_gate) = self.apply_gate() else {
            return Ok(Taken::Wait(Hold::Game, None, None));
        };
        let _applying = self.busy(crate::updater::Activity::Applying);
        let Some(before) = self.applied_before(job)? else {
            return Ok(placed(self.apply(job, game_closed, true)?));
        };
        let _lease = self.lease(&before.job.record.id, None)?;
        match self.undo(&before.job, game_closed)? {
            UndoOutcome::Undone { .. } => self.drop_step(&before.job, FinishStep::Place)?,
            UndoOutcome::Running => return Ok(Taken::Wait(Hold::Game, None, None)),
            UndoOutcome::Unknown => return Ok(Taken::Wait(Hold::GameUnsure, None, None)),
        }
        let outcome = self.apply(job, game_closed, true);
        if !matches!(outcome, Ok(ApplyOutcome::Applied { .. }))
            && let Err(error) = self.put_back(&before, game_closed, outcome.is_err())
        {
            moru_core::warn!(
                "{} did not go back into the game: {error}",
                before.job.record.id
            );
        }
        self.tell_job(&before.job.record.id);
        Ok(placed(outcome?))
    }

    /// The translation that was to take its place did not go in: the game has
    /// this one again. When it cannot go back now either, it is tried `again`,
    /// unless the other one is.
    fn put_back(
        &self,
        Before { job, language }: &Before,
        game_closed: bool,
        again: bool,
    ) -> Result<(), String> {
        let outcome = self.apply(job, game_closed, *language);
        if matches!(outcome, Ok(ApplyOutcome::Applied { .. })) {
            return self.step_done(job, FinishStep::Place);
        }
        if again && let Some(mut after) = After::load(&job.dir) {
            after.place = Step::when(true);
            self.keep_after(job, &after)?;
        }
        outcome.map(drop)
    }

    async fn share(&self, job: &JobDir, mut lease: Lease) -> Taken {
        if let Err(error) = self.publish_now(job, &mut lease).await {
            return error.into();
        }
        let found = After::load(&job.dir).and_then(|after| after.found);
        if let Some(found) = found
            && let Err(error) = self
                .report_run(job, found.failed, found.unsupported, &found.hardcoded)
                .await
        {
            moru_core::warn!("the run's report did not reach moru.gg: {error}");
        }
        Taken::Done
    }

    /// Say once that the job is done, with what became of it.
    fn tell_finished(&self, id: &str) {
        let Ok(job) = self.open_job(id) else { return };
        let Some(mut after) = After::load(&job.dir).filter(|after| !after.told) else {
            return;
        };
        // One nobody got to yet has nothing to say.
        if after
            .steps()
            .iter()
            .any(|step| step.state == StepState::Todo && step.hold.is_none())
        {
            return;
        }
        let Some(view) = self.after_view(&job) else {
            return;
        };
        self.notify_finished(&job, &view);
        after.told = true;
        if let Err(error) = after.save(&job.dir) {
            moru_core::warn!("that {id} was told could not be saved: {error}");
        }
    }
}

fn placed(outcome: ApplyOutcome) -> Taken {
    match outcome {
        ApplyOutcome::Applied { .. } => Taken::Done,
        ApplyOutcome::Running | ApplyOutcome::OtherJob => Taken::Wait(Hold::Game, None, None),
        ApplyOutcome::Unknown => Taken::Wait(Hold::GameUnsure, None, None),
    }
}

fn held(taken: &Taken) -> Option<Hold> {
    match taken {
        Taken::Wait(hold, ..) => Some(*hold),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
