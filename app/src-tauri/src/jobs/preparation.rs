use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use moru_core::glossary::GlossaryStore;
use moru_core::jar::HardcodedMod;
use moru_runtime::pictures::readings_dir;
use moru_translate::budget::Metered;
use moru_translate::model::fallback::{ChainRole, FallbackModel};
use moru_translate::model::probe::Probe;
use moru_translate::previous::{self, Previous};
use moru_translate::{
    Crew, LaneEvent, PackFacts, PauseReason, Pictures, Role, Stage, Stop, WholeRun,
};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::budget::{Chains, Member};
use super::order::{Approved, LIMIT_UNHELD, NEEDS_APPROVAL, Order, PRICE_UNSEEN, Was, by_hand};
use super::plan_use::Meters;
use super::quotes::{Pays, installed};
use super::*;
use crate::locations::identity::pack_identity;
use crate::maps::keep_shared;
use crate::models::ApprovedClient;
use crate::taken::made_here;
use crate::translation_defaults::MAX_CONCURRENT;

pub(super) mod community;

const BATCHES_OUT: &str =
    "batches-out: The provider still works on batches it was sent. They are paid for.";
const VERSION_CHANGED: &str =
    "version-changed: The pack is another version now. Start a new translation for it.";

/// A lease controls one invocation, not every future resume of the same journal.
pub(super) struct Run<'a> {
    wb: &'a Workbench,
    lease: Lease,
    control: JobControl,
    control_id: String,
    emit: Emit<'a>,
    runtime: Handle,
}

impl Workbench {
    /// Translate the selected pack as `order` says: the click that sent it is
    /// the approval for all of it. The job is kept with that before anything
    /// else happens, so it goes on after a crash too; its run says the rest
    /// ([`Workbench::watch_jobs`]). A pack that is on its way already is not
    /// started twice.
    pub async fn start_job(
        &self,
        source: String,
        target: String,
        order: Order,
    ) -> Result<Job, String> {
        let pair = pair(source, target)?;
        let selection = self.selection()?;
        let keep = match &order.keep {
            Some(id) if selection.metadata.map => Some(self.map_patch(id).await?),
            _ => None,
        };
        let this = self.clone();
        blocking(move || {
            if let Some(scope) = &order.scope
                && scope.way == MapWay::Pack
            {
                let check = |scan: &Scan| require_files(scan, Some(scope));
                this.with_scan(selection.source(), &pair, check)??;
            }
            // The run scans for itself.
            *lock(&this.0.scanned) = None;
            let starting = lock(&this.0.starting);
            if let Some(job) = this.under_way(&selection.path, &pair) {
                return this.view(&job, true);
            }
            let settings = this.remember(&order)?;
            let crew = this
                .run_crew(&settings, settings.preset)
                .ok_or("ai-missing: Choose the AI that translates first.")?;
            let (map, zip) = (selection.metadata.map, selection.metadata.zip);
            let options = JobOptions {
                map,
                map_pack: selection.map_pack.as_deref().map(path_text),
                scope: order.scope.clone().map(Scope::normalized),
                // Out of a file there is no game it belongs to, and half a
                // pack is not shared as the whole of it.
                apply: settings.auto_apply && !selection.is_example && zip.is_none(),
                auto_publish: settings.auto_upload
                    && !selection.is_example
                    && zip.is_none_or(|zip| zip.missing_mods == 0)
                    && this.web_origin().is_some(),
                ..crew.options(&settings, order.slow)
            };
            this.check_price(&this.chains(&crew.translate, &options)?, &order.price)?;
            let approved = Approved::new(order.price, options.scope.as_ref());
            let now = now_ms();
            let id = Uuid::new_v4().simple().to_string();
            let mut lease = this.lease(&id, None)?;
            let mut job = JobDir::create(
                &this.jobs_dir(),
                JobRecord {
                    id,
                    modpack: path_text(&selection.path),
                    source: pair.source,
                    target: pair.target,
                    model: crew.translate,
                    options,
                    // Until what it may do is on disk, nothing picks it up.
                    state: JobState::Cancelled,
                    pause: None,
                    usage: Default::default(),
                    created_ms: now,
                    updated_ms: now,
                },
            )
            .map_err(detail)?;
            lease.hold(&this.jobs_dir(), false)?;
            this.bind_job_instance(&job, &selection)?;
            if selection.is_example {
                fs::write(job.dir.join("example"), b"").map_err(detail)?;
            }
            if let Some(patch) = keep {
                Workbench::start_from(&job, &patch)?;
            }
            approved.save(&job.dir)?;
            job.record.state = JobState::Running;
            job.save().map_err(detail)?;
            drop((lease, starting));
            this.go_next();
            this.view(&job, true)
        })
        .await
    }

    /// Go on with a job that stopped, whoever stopped it, or that has more to
    /// do under `order.scope`, with `order.ai` when another AI takes over.
    /// What the order leaves out stays as the job has it; a price that was
    /// shown is the new cap, and without one the old cap holds.
    pub async fn resume_job(&self, id: String, order: Order) -> Result<Job, String> {
        self.go_again(id, order, false).await
    }

    /// Read a finished translation over again, by today's reviewers: one from
    /// before moru did, or one whose review the cap cut short.
    pub async fn review_job(&self, id: String, order: Order) -> Result<Job, String> {
        self.go_again(id, order, true).await
    }

    async fn go_again(&self, id: String, order: Order, review: bool) -> Result<Job, String> {
        let this = self.clone();
        blocking(move || {
            this.call_off(&id);
            let lease = this.lease_to_change(&id)?;
            let mut job = this.open_job(&id)?;
            if this.is_mock(&job) {
                return Err("Resume this test job in the toolbox with its original model script; no provider was called.".into());
            }
            made_here(&job)?;
            let finished = job.record.state == JobState::Completed;
            if review && !finished {
                return Err("Only a finished translation can be read over.".into());
            }
            if let Some(provider) = &order.ai {
                if !job.checkpoint.open_remote().map_err(detail)?.is_empty() {
                    return Err(BATCHES_OUT.into());
                }
                this.hand_over(&mut job.record, provider)?;
            }
            let before = Approved::load(&job.dir);
            let mut was = before.as_ref().map_or(Was::Unfinished, |before| before.was);
            if finished {
                was = Was::Whole;
            }
            let share = order.share.unwrap_or_else(|| this.shares(&job));
            let options = &mut job.record.options;
            if let Some(scope) = order.scope.clone() {
                let scope = scope.normalized();
                if finished && !options.scope.as_ref().unwrap_or(&Scope::default()).within(&scope) {
                    was = Was::Wider;
                }
                options.scope = Some(scope);
            }
            let zip = this.zip_of(Path::new(&job.record.modpack));
            options.apply = order.apply.unwrap_or(options.apply) && zip.is_none();
            options.auto_publish = share && zip.is_none_or(|zip| zip.missing_mods == 0);
            if review {
                this.review_with(&this.settings(), order.preset, &mut job.record)?;
            }
            Approved {
                was,
                again: review,
                ..this.again(&job, &order, before)?
            }
            .save(&job.dir)?;
            job.record.state = JobState::Running;
            job.record.pause = None;
            job.record.updated_ms = now_ms();
            job.save().map_err(detail)?;
            this.forget_tries(&job)?;
            drop(lease);
            this.go_next();
            this.view(&job, true)
        })
        .await
    }

    /// Have every line of a finished job read over by the reviewers of
    /// `preset`, or of the person's usual one.
    pub(super) fn review_with(
        &self,
        settings: &Settings,
        preset: Option<Preset>,
        record: &mut JobRecord,
    ) -> Result<(), String> {
        let crew = self
            .run_crew(settings, preset.unwrap_or(settings.preset))
            .ok_or("ai-missing: Choose the AI that reviews first.")?;
        crew.review_with(settings, &record.model, &mut record.options);
        Ok(())
    }

    /// What a run started again may do: up to the price just shown, else what
    /// the job was approved for before.
    fn again(
        &self,
        job: &JobDir,
        order: &Order,
        before: Option<Approved>,
    ) -> Result<Approved, String> {
        let record = &job.record;
        let scope = record.options.scope.as_ref();
        let chains = self.chains(&record.model, &record.options)?;
        let shown = order.price.cap_usd.is_some() || order.price.unpriced;
        // What was agreed to for one AI says nothing about another.
        if shown || chains.pays() != Pays::Money || order.ai.is_some() {
            self.check_price(&chains, &order.price)?;
            return Ok(Approved::new(order.price, scope));
        }
        let reached = record
            .pause
            .as_ref()
            .is_some_and(|pause| pause.reason == PauseReason::Budget);
        let kept = before
            .or_else(|| {
                // 2.0 asked natively and kept only the cap it showed.
                let budget = job.budget()?;
                let price = SeenPrice {
                    cap_usd: Some(budget.cap_usd),
                    unpriced: budget.priced_only,
                };
                Some(Approved::new(price, scope))
            })
            .filter(|approved| !reached && approved.covers_scope(job))
            .ok_or(PRICE_UNSEEN)?;
        Ok(Approved {
            at_ms: now_ms(),
            ..kept
        })
    }

    /// The job translating `folder` into the pair's language now, or next.
    fn under_way(&self, folder: &Path, pair: &LangPair) -> Option<JobDir> {
        self.job_ids()
            .into_iter()
            .filter_map(|id| self.open_job(&id).ok())
            .find(|job| {
                job.record.state == JobState::Running
                    && Path::new(&job.record.modpack) == folder
                    && job.record.source == pair.source
                    && job.record.target == pair.target
                    && matches!(self.now(job).0, Now::Running | Now::Queued)
            })
    }

    /// The person's choices are their usual ones from now on.
    fn remember(&self, order: &Order) -> Result<Settings, String> {
        let settings = self.settings();
        let changed = |new: Option<bool>, old: bool| new.is_some_and(|new| new != old);
        if order.preset.is_none_or(|preset| preset == settings.preset)
            && order
                .review
                .is_none_or(|depth| Some(depth) == settings.review)
            && !changed(order.apply, settings.auto_apply)
            && !changed(order.share, settings.auto_upload)
            && !changed(order.slow, settings.translation.slow)
        {
            return Ok(settings);
        }
        self.change_settings(|settings| {
            settings.preset = order.preset.unwrap_or(settings.preset);
            settings.review = order.review.or(settings.review);
            settings.auto_apply = order.apply.unwrap_or(settings.auto_apply);
            settings.auto_upload = order.share.unwrap_or(settings.auto_upload);
            settings.translation.slow = order.slow.unwrap_or(settings.translation.slow);
        })
    }

    /// Refuses a run that could bill money at a price nobody was shown, or
    /// past the person's own limit.
    fn check_price(&self, chains: &Chains, price: &SeenPrice) -> Result<(), String> {
        if chains.pays() != Pays::Money {
            return Ok(());
        }
        if price.cap_usd.is_none() && !price.unpriced {
            return Err(PRICE_UNSEEN.into());
        }
        let limited = self.settings().translation.budget_usd.is_some();
        if limited && chains.unpriced().is_some() {
            return Err(LIMIT_UNHELD.into());
        }
        Ok(())
    }

    /// The person asked for a run: whatever only tried gives way to it.
    fn go_next(&self) {
        for (_, control) in lock(&self.0.operations).values().flatten() {
            control.give_way();
        }
        self.0.keeper.runs.notify_one();
    }

    /// `id` is a job's, whether it runs or waits, or one run's control id.
    pub fn pause_job(&self, id: &str) -> Result<(), String> {
        self.stop_job(id, JobState::Paused, JobControl::pause)
    }

    pub fn cancel_job(&self, id: &str) -> Result<(), String> {
        self.stop_job(id, JobState::Cancelled, JobControl::cancel)
    }

    fn stop_job(
        &self,
        id: &str,
        state: JobState,
        signal: impl FnOnce(&JobControl),
    ) -> Result<(), String> {
        if id.contains(':') {
            return self.signal_run(id, signal);
        }
        {
            let operations = lock(&self.0.operations);
            if let Some(Some((_, control))) = operations.get(id)
                && !control.is_trying()
            {
                signal(control);
                return Ok(());
            }
        }
        self.stop_waiting(id, state)
    }

    /// Stop a job no run has now, for now or for good.
    fn stop_waiting(&self, id: &str, state: JobState) -> Result<(), String> {
        self.call_off(id);
        let lease = self.lease_to_change(id)?;
        let mut job = self.open_job(id)?;
        if !matches!(job.record.state, JobState::Running | JobState::Paused) {
            return Ok(());
        }
        (job.record.state, job.record.pause) = match state {
            JobState::Paused => (state, Some(by_hand())),
            _ => Approved::load(&job.dir)
                .map_or(Was::Unfinished, |approved| approved.was)
                .called_off(),
        };
        job.record.updated_ms = now_ms();
        job.save().map_err(detail)?;
        self.forget_tries(&job)?;
        drop(lease);
        self.tell_job(id);
        Ok(())
    }

    /// How many provider calls a running job makes at once, from its next
    /// request on. The job keeps the value for resume.
    pub fn set_job_concurrency(&self, id: &str, limit: usize) -> Result<(), String> {
        if !(1..=MAX_CONCURRENT).contains(&limit) {
            return Err(format!("Choose 1 to {MAX_CONCURRENT} requests at once."));
        }
        self.signal_run(id, |control| control.set_concurrency(limit))
    }

    fn signal_run(&self, id: &str, signal: impl FnOnce(&JobControl)) -> Result<(), String> {
        let inactive = "This run is no longer accepting controls.";
        let (id, token) = id.split_once(':').ok_or(inactive)?;
        let token = Uuid::parse_str(token).map_err(|_| inactive)?;
        let operations = lock(&self.0.operations);
        let (_, control) = operations
            .get(id)
            .and_then(Option::as_ref)
            .filter(|(active, _)| *active == token)
            .ok_or(inactive)?;
        // Hold the lock through the signal: clearing admission is an atomic final cutoff.
        signal(control);
        Ok(())
    }
}

impl<'a> Run<'a> {
    pub(super) fn new(
        wb: &'a Workbench,
        id: &str,
        control: JobControl,
        emit: Emit<'a>,
    ) -> Result<Self, String> {
        let token = Uuid::new_v4();
        let lease = wb
            .lease_in_turn(id, Some((token, control.clone())), || false)
            .map_err(String::from)?;
        Ok(Self {
            wb,
            lease,
            control,
            control_id: format!("{id}:{token}"),
            emit,
            runtime: Handle::current(),
        })
    }

    fn stopped(&self) -> bool {
        self.control.is_stopping()
    }

    fn phase(&self, phase: &'static str) {
        (self.emit)(JobEvent::Preparing {
            event: "preparing",
            phase,
            done: None,
            total: None,
        });
    }

    /// Drop an interrupted catalog request or dialog, not a checkpoint/glossary writer.
    fn interruptible<T>(
        &self,
        future: impl Future<Output = Result<T, String>>,
    ) -> Result<Option<T>, String> {
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = self.control.stopped() => Ok(None),
                result = future => result.map(Some),
            }
        })
    }

    /// One run of the job. An error leaves it as it is on disk: the keeper
    /// decides when it goes on.
    pub(super) fn execute(self, mut job: JobDir) -> Result<JobResult, String> {
        let outcome = (|| {
            (self.emit)(JobEvent::Started {
                event: "job",
                job: &self.wb.view(&job, false)?,
                control_id: &self.control_id,
            });
            self.translate(&mut job)
        })();
        // A try nobody asked for gives way until it lets go of the job.
        if !self.control.is_trying() {
            self.lease.signals(None);
        }
        let stop = if self.control.is_trying() {
            // Nothing got through: the job is as it was.
            None
        } else if self.control.is_cancelled() {
            let approved = Approved::load(&job.dir);
            Some(
                approved
                    .map_or(Was::Unfinished, |approved| approved.was)
                    .called_off(),
            )
        } else if self.control.is_paused() {
            Some((JobState::Paused, Some(by_hand())))
        } else {
            None
        };
        if let Some((state, pause)) = stop
            && job.record.state != state
        {
            // A brand new job has no entries to replay until its run opens the journal.
            // Do not overwrite a previous run's result, paid rows, or cumulative usage.
            if !job.checkpoint.exists() {
                job.checkpoint
                    .start(moru_translate::run::checkpoint_header(&job.record))
                    .map_err(detail)?;
            }
            job.checkpoint
                .record_end(
                    state.as_str(),
                    pause.as_ref().map(|p| p.reason.as_str()),
                    None,
                )
                .map_err(detail)?;
            // A ceiling moved before the first call still counts for resume.
            if let Some(limit) = self.control.concurrency() {
                job.record.options.max_concurrent = limit;
            }
            job.record.state = state;
            job.record.pause = pause;
            job.record.updated_ms = now_ms();
            job.save().map_err(detail)?;
            if let Some(pause) = &job.record.pause {
                (self.emit)(JobEvent::Lane(&LaneEvent::Paused {
                    pause: pause.clone(),
                }));
            }
        }
        let translated = outcome?.unwrap_or_default();
        // One that was called off while it was only read over is finished too,
        // and nothing about it is new.
        if translated.completed {
            if let Err(error) = self.wb.propose_finished(&job) {
                moru_core::warn!("the job's terms will not be offered to moru.gg: {error}");
            }
            self.wb.begin_after(&job, &translated)?;
        }
        Ok(JobResult {
            job: self.wb.view(&job, false)?,
            stats: translated.stats,
            unsupported_files: translated.unsupported,
            hardcoded: hardcoded::views(&translated.hardcoded),
        })
    }
}

/// What a run knows besides its rows.
#[derive(Default)]
pub(super) struct Translated {
    completed: bool,
    pub(super) stats: Stats,
    /// Source files it could not read.
    pub(super) unsupported: Vec<String>,
    /// Mods whose classes hold display text.
    pub(super) hardcoded: Vec<HardcodedMod>,
}

/// A role's models, asked with one call first when nobody asked for the run.
type Chain = Probe<FallbackModel>;

/// Models that connected, one client for every role that has them.
type Clients = HashMap<(String, Option<moru_llm::Effort>), Option<Arc<ApprovedClient>>>;

impl Run<'_> {
    /// Translate and review the job's pack. `None` when the run stopped
    /// before its engine began.
    fn translate(&self, job: &mut JobDir) -> Result<Option<Translated>, String> {
        let stop = || self.stopped();
        let folder = PathBuf::from(&job.record.modpack);
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let Some(mut scan) = self.scan(job, &folder, &pair)? else {
            return Ok(None);
        };
        self.phase("model");
        if stop() || !self.keep_previous(job, &scan, &folder, &pair)? {
            return Ok(None);
        }
        // The run holds to what was approved, whatever this scan says it may
        // cost; the window shows when that is more.
        let mut approved = Approved::load(&job.dir).ok_or(NEEDS_APPROVAL)?;
        if !approved.covers_scope(job) {
            return Err(NEEDS_APPROVAL.into());
        }
        let quote = self.wb.quote_rest(job, &scan, approved.again)?;
        let before = approved.over_usd;
        let cap = approved.hold(&quote)?;
        if approved.over_usd != before {
            approved.save(&job.dir)?;
        }
        if stop() {
            return Ok(None);
        }
        self.control.set_budget(Budget::new(cap, quote.spent_usd));
        budget::keep(job, cap, quote.unpriced.is_some())?;
        self.wb.check_job_source(job)?;
        let chains = self.wb.chains(&job.record.model, &job.record.options)?;
        let mut clients = Clients::new();
        let mut crew = Vec::with_capacity(5);
        for role in [
            Role::Translate,
            Role::Terms,
            Role::Review,
            Role::Merge,
            Role::Pictures,
        ] {
            let chain = match chains.of(role) {
                [] => None,
                _ if role == Role::Pictures && scan.pictures.is_empty() => None,
                members => match self.connect(role, members, &mut clients)? {
                    None => return Ok(None),
                    chain => chain,
                },
            };
            crew.push(chain);
        }
        let model = |at: usize| {
            crew[at]
                .as_ref()
                .map(|chain| chain as &dyn TranslationModel)
        };
        self.phase("glossary");
        // The run that builds the job's glossary takes in what moru.gg has
        // settled since; a saved glossary stays as it was.
        if !job.dir.join("glossary.json").exists() {
            community::refresh(self.wb, &pair, &self.control, &self.runtime);
        }
        // A row an earlier version keeps counts as installed, and what is
        // left out does too: their names bind the new rows.
        let previous = Previous::load(&job.dir).map_err(detail)?;
        let installed = installed(&scan, previous.as_ref());
        let named = installed.as_deref().unwrap_or(&scan.files);
        let Some(glossary) = moru_runtime::prepare_job_glossary_controlled(
            &self.wb.0.data,
            job,
            self.wb.0.environment.portable() || cfg!(feature = "preview"),
            named.iter().chain(&scan.left),
            stop,
        )?
        else {
            return Ok(None);
        };
        let memory = if job.record.options.no_tm {
            None
        } else {
            Some(moru_runtime::open_memory(&self.wb.0.data)?)
        };
        if stop() {
            return Ok(None);
        }
        let identity = pack_identity(&folder);
        let facts = PackFacts {
            name: self.wb.export_name(job).name,
            summary: identity.summary,
            loader: identity.loader,
            mods: scan
                .mods
                .iter()
                .filter_map(|jar| jar.name.clone())
                .collect(),
        };
        let store = GlossaryStore::new(self.wb.0.data.join("glossaries"));
        // What somebody painted already is not read again.
        let painted = moru_runtime::pictures::painted(job)?;
        scan.pictures.retain(|drawn| !painted.contains(&drawn.id));
        let dir = job.dir.clone();
        let again = AtomicBool::new(Approved::load(&dir).is_some_and(|approved| approved.again));
        let meters = Meters::new(chains.plans(), now_ms());
        let fonts = self.wb.fonts();
        let redraw = moru_runtime::pictures::redraws(fonts.data, fonts.offline);
        let outcome = self
            .runtime
            .block_on(moru_translate::run_whole_job(
                job,
                WholeRun {
                    files: &scan.files,
                    scenes: &scan.scenes,
                    pictures: Pictures {
                        drawn: &scan.pictures,
                        store: Some(&readings_dir(&self.wb.0.data)),
                        redraw: Some(&redraw),
                    },
                    pack: Some(&facts),
                    again: again.load(Ordering::Relaxed),
                    glossary,
                    store: Some(&store),
                    memory,
                    control: &self.control,
                    events: &|event| {
                        if matches!(event, LaneEvent::Usage { .. }) {
                            meters.look();
                        }
                        let reads = matches!(
                            event,
                            LaneEvent::Stage {
                                stage: Stage::Review,
                                ..
                            }
                        );
                        if reads
                            && again.swap(false, Ordering::Relaxed)
                            && let Some(approved) = Approved::load(&dir)
                        {
                            let _ = Approved {
                                again: false,
                                ..approved
                            }
                            .save(&dir);
                        }
                        (self.emit)(JobEvent::Lane(event))
                    },
                    transport: TransportPolicy::default(),
                },
                Crew {
                    translator: model(0).expect("a job has its model"),
                    terms: model(1),
                    reviewer: model(2),
                    merger: model(3),
                    pictures: model(4),
                },
            ))
            .map_err(detail);
        if let Err(error) = meters.keep(&dir) {
            moru_core::warn!("what the job took of the plan was not kept: {error}");
        }
        let outcome = outcome?;
        budget::note_reached(job, &self.control)?;
        Ok(Some(Translated {
            completed: outcome.stop == Stop::Completed,
            stats: outcome.stats,
            unsupported: scan.unsupported,
            hardcoded: scan.hardcoded,
        }))
    }

    /// The pack as it is now, without what the job leaves out; `None` once
    /// the run stops.
    fn scan(
        &self,
        job: &mut JobDir,
        folder: &Path,
        pair: &LangPair,
    ) -> Result<Option<Scan>, String> {
        // Whatever was translated stays as good as the pack it is for.
        let began = job.checkpoint.exists() || job.dir.join("glossary.json").exists();
        self.phase("scan");
        if self.stopped() {
            return Ok(None);
        }
        self.wb.check_bound_instance(job)?;
        let progress = |progress: ScanProgress| {
            if progress.phase == ScanPhase::Read {
                (self.emit)(JobEvent::Preparing {
                    event: "preparing",
                    phase: "scan",
                    done: Some(progress.done),
                    total: progress.total,
                });
            } else if progress.done == 0 {
                self.phase("scan");
            }
        };
        let scope = job.record.options.scope.as_ref();
        let source = job.record.map_source();
        let Some(mut scan) =
            self.wb
                .scan_current(source, pair, scope, Some(&self.control), &progress)?
        else {
            return Ok(None);
        };
        if self.stopped() {
            return Ok(None);
        }
        if began && other_version(job, scan.version.as_deref()) {
            return Err(VERSION_CHANGED.into());
        }
        if !began && scope.is_none() {
            let scope = self.wb.first_scope(folder, pair, &scan);
            scan.rescope(Some(&scope));
            // The start page showed the price without what that leaves out.
            if let Some(approved) = Approved::load(&job.dir) {
                Approved {
                    scope: scope.clone(),
                    ..approved
                }
                .save(&job.dir)?;
            }
            job.record.options.scope = Some(scope);
        }
        require_files(&scan, job.record.options.scope.as_ref())?;
        if job.record.options.map != scan.map.is_some() {
            return Err(VERSION_CHANGED.into());
        }
        let options = &mut job.record.options;
        options.left_out.clone_from(&scan.left_out);
        options.minecraft_version.clone_from(&scan.version);
        job.save().map_err(detail)?;
        keep_places(&job.dir, &scan);
        Ok(Some(scan))
    }

    /// Decide which rows the job keeps from an earlier version's translation:
    /// once, before it asks to spend anything, and kept with it so a resume
    /// keeps exactly those. `false` once the run stops.
    fn keep_previous(
        &self,
        job: &JobDir,
        scan: &Scan,
        folder: &Path,
        pair: &LangPair,
    ) -> Result<bool, String> {
        if self.wb.is_example(job) || Previous::load(&job.dir).map_err(detail)?.is_some() {
            return Ok(true);
        }
        // The memory answers for the lines of a map's earlier version.
        if job.record.options.map {
            if let Some(previous) = keep_shared(job, scan, pair)? {
                previous.save(&job.dir).map_err(detail)?;
            }
            return Ok(true);
        }
        if !job.record.options.reuse_previous {
            return Ok(true);
        }
        self.phase("previous");
        // An older version's folder may need a scan of its own.
        let progress = |progress: ScanProgress| {
            let read = progress.phase == ScanPhase::Read;
            if read || progress.done == 0 {
                (self.emit)(JobEvent::Preparing {
                    event: "preparing",
                    phase: "previous",
                    done: read.then_some(progress.done),
                    total: progress.total.filter(|_| read),
                });
            }
        };
        let Some(sources) = self.wb.previous_sources(
            folder,
            pair,
            Some(&job.record.id),
            &self.runtime,
            Some(&self.control),
            &progress,
        )?
        else {
            return Ok(false);
        };
        let naming = previous::naming(&job.record.modpack, pair, scan.version.as_deref());
        // Over the whole pack, so what is put back later keeps its rows too.
        let Some(decided) =
            Previous::decide(&sources, scan.everything(), &naming, || self.stopped())
        else {
            return Ok(false);
        };
        decided.save(&job.dir).map_err(detail)?;
        Ok(true)
    }

    /// `members` as `role`'s chain, each attempt held to the cap and counted
    /// for the role. The first has to connect; one that stands in for it is
    /// left out without its key or sign-in. `None` once the run stops.
    fn connect(
        &self,
        role: Role,
        members: &[Member],
        clients: &mut Clients,
    ) -> Result<Option<Chain>, String> {
        let mut chain: Vec<Box<dyn TranslationModel>> = Vec::with_capacity(members.len());
        for (at, (model, effort)) in members.iter().enumerate() {
            let key = (format!("{}/{}", model.provider, model.id), *effort);
            let known = clients.get(&key).cloned();
            let client = match known {
                Some(client) => client,
                None => {
                    let connecting = self.wb.connect_model_with_effort(model.clone(), *effort);
                    let client = match self.interruptible(connecting) {
                        Ok(None) => return Ok(None),
                        Ok(Some(client)) => Some(Arc::new(client)),
                        Err(error) if at == 0 => return Err(error),
                        Err(_) => None,
                    };
                    clients.insert(key, client.clone());
                    client
                }
            };
            if let Some(client) = client {
                let meter = self.control.meter().for_role(role);
                chain.push(Box::new(Metered::new(client, self.control.budget(), meter)));
            }
        }
        let mut chain = chain.into_iter();
        let role = match role {
            Role::Translate => ChainRole::Translate,
            Role::Terms | Role::Pictures => ChainRole::Terms,
            Role::Review => ChainRole::Review,
            Role::Merge => ChainRole::ReviewMerge,
        };
        let chain = FallbackModel::new(
            role,
            chain.next().expect("a chain has its model"),
            chain.collect(),
            TransportPolicy::default().capacity_give_up,
        );
        Ok(Some(Probe::new(chain, self.control.clone())))
    }
}

pub(super) fn verify_source(job: &JobDir) -> Result<(), String> {
    let path = Path::new(&job.record.modpack);
    check_source(path)?;
    if other_version(job, minecraft_version::detect(path).as_deref()) {
        return Err(VERSION_CHANGED.into());
    }
    Ok(())
}

/// Whether `now` is another version than the job's. A job from before the
/// pack said one goes by whatever it says since.
fn other_version(job: &JobDir, now: Option<&str>) -> bool {
    let made_for = job.record.options.minecraft_version.as_deref();
    made_for.is_some() && made_for != now
}
