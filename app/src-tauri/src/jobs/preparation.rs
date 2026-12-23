use moru_core::glossary::GlossaryStore;
use moru_core::jar::HardcodedMod;
use moru_core::scanner::ScanPhase;
use moru_runtime::JobGlossary;
use moru_translate::budget::Metered;
use moru_translate::model::fallback::{ChainRole, FallbackModel};
use moru_translate::model::probe::Probe;
use moru_translate::previous::{self, Previous};
use moru_translate::run::TermsRun;
use moru_translate::terms::LedgerEntry;
use moru_translate::terms::curate::{CurateRun, curate_job};
use moru_translate::{Pause, PauseReason, TranslationModel, UsageTotals};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::order::{Approved, LIMIT_UNHELD, NEEDS_APPROVAL, Order, PRICE_UNSEEN};
use super::*;
use crate::existing::taken_refusal;
use crate::models::ApprovedClient;
use crate::translation_defaults::MAX_CONCURRENT;

pub(super) mod community;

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
        let this = self.clone();
        blocking(move || {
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
            let map = selection.metadata.map;
            let options = JobOptions {
                map,
                scope: order.scope.clone().map(Scope::normalized),
                apply: settings.auto_apply && !selection.is_example,
                auto_publish: settings.auto_upload
                    && !selection.is_example
                    && this.web_origin().is_some(),
                ..crew.options(&settings, order.slow)
            };
            this.check_price(&crew.translate, &options, &order.price)?;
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
            approved.save(&job.dir)?;
            job.record.state = JobState::Running;
            job.save().map_err(detail)?;
            drop((lease, starting));
            this.go_next();
            this.view(&job, true)
        })
        .await
    }

    /// Go on with a job that stopped, or that has more to do under
    /// `order.scope`. What the order leaves out stays as the job has it; a
    /// price that was shown is the new cap, and without one the old cap
    /// holds.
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
            let lease = this.lease(&id, None)?;
            let mut job = this.open_job(&id)?;
            if this.is_mock(&job) {
                return Err("Resume this test job in the toolbox with its original model script; no provider was called.".into());
            }
            if let Some(refusal) = taken_refusal(&job) {
                return Err(refusal.into());
            }
            let finished = job.record.state == JobState::Completed;
            if job.record.state == JobState::Cancelled || (review && !finished) {
                return Err("Only a job that stopped or finished can go on.".into());
            }
            let before = Approved::load(&job.dir);
            let share = order.share.unwrap_or_else(|| this.shares(&job));
            let options = &mut job.record.options;
            if let Some(scope) = order.scope.clone() {
                options.scope = Some(scope.normalized());
            }
            options.apply = order.apply.unwrap_or(options.apply);
            options.auto_publish = share;
            if review {
                let settings = this.settings();
                let crew = this
                    .run_crew(&settings, order.preset.unwrap_or(settings.preset))
                    .ok_or("ai-missing: Choose the AI that reviews first.")?;
                crew.review_with(&settings, &job.record.model, options);
            }
            let approved = this.again(&job, &order, before)?;
            Approved {
                again: finished || approved.again,
                ..approved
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
        let shown = order.price.cap_usd.is_some() || order.price.unpriced;
        if shown || !self.bills(&record.model, &record.options) {
            self.check_price(&record.model, &record.options, &order.price)?;
            return Ok(Approved {
                again: before.is_some_and(|before| before.again),
                ..Approved::new(order.price, scope)
            });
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
            && order.review.is_none_or(|depth| Some(depth) == settings.review)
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
    fn check_price(
        &self,
        model: &str,
        options: &JobOptions,
        price: &SeenPrice,
    ) -> Result<(), String> {
        if !self.bills(model, options) {
            return Ok(());
        }
        if price.cap_usd.is_none() && !price.unpriced {
            return Err(PRICE_UNSEEN.into());
        }
        let limited = self.settings().translation.budget_usd.is_some();
        if limited && self.unrated(model, options).is_some() {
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

    /// Stop a job no run has now.
    fn stop_waiting(&self, id: &str, state: JobState) -> Result<(), String> {
        self.call_off(id);
        let lease = self.lease(id, None)?;
        let mut job = self.open_job(id)?;
        if !matches!(job.record.state, JobState::Running | JobState::Paused) {
            return Ok(());
        }
        let again = Approved::load(&job.dir).is_some_and(|approved| approved.again);
        job.record.state = match state {
            // What was finished before stays finished.
            JobState::Cancelled if again => JobState::Completed,
            state => state,
        };
        job.record.pause = (state == JobState::Paused).then(|| Pause {
            reason: PauseReason::User,
            resume_at_ms: None,
            detail: String::new(),
        });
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
        let lease = wb.lease(id, Some((token, control.clone())))?;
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
        let settings = self.wb.settings();
        let outcome = (|| {
            (self.emit)(JobEvent::Started {
                event: "job",
                job: &self.wb.view(&job, false)?,
                control_id: &self.control_id,
            });
            self.translate(&mut job, &settings)
        })();
        // A try nobody asked for gives way until it lets go of the job.
        if !self.control.is_trying() {
            self.lease.signals(None);
        }
        let again = Approved::load(&job.dir).is_some_and(|approved| approved.again);
        let stop = if self.control.is_trying() {
            // Nothing got through: the job is as it was.
            None
        } else if self.control.is_cancelled() {
            // What was finished before this run stays finished.
            Some(if again {
                JobState::Completed
            } else {
                JobState::Cancelled
            })
        } else if self.control.is_paused() {
            Some(JobState::Paused)
        } else {
            None
        };
        if let Some(state) = stop
            && job.record.state != state
        {
            let pause = (state == JobState::Paused).then(|| Pause {
                reason: PauseReason::User,
                resume_at_ms: None,
                detail: String::new(),
            });
            // A brand new job has no entries to replay until the lane opens its journal.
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
            // A ceiling moved before the lane started still counts for resume.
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
        if job.record.state == JobState::Completed {
            if let Err(error) = self.wb.propose_finished(&job) {
                eprintln!("warning: the job's terms will not be offered to moru.gg: {error}");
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

/// What a finished run knows besides its rows.
#[derive(Default)]
pub(super) struct Translated {
    pub(super) stats: Stats,
    /// Source files it could not read.
    pub(super) unsupported: Vec<String>,
    /// Mods whose classes hold display text.
    pub(super) hardcoded: Vec<HardcodedMod>,
}
impl<'a> Run<'a> {
    fn translate(
        &self,
        job: &mut JobDir,
        settings: &Settings,
    ) -> Result<Option<Translated>, String> {
        // Whatever was translated stays as good as the pack it is for.
        let began = job.checkpoint.exists() || job.dir.join("glossary.json").exists();
        self.phase("scan");
        if self.stopped() {
            return Ok(None);
        }
        self.wb.check_bound_instance(job)?;
        let folder = PathBuf::from(&job.record.modpack);
        let pair = LangPair::new(&job.record.source, &job.record.target);
        let stop = || self.stopped();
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
        let Some(mut scan) = self.wb.scan_current(
            &folder,
            &pair,
            job.record.options.scope.as_ref(),
            Some(&self.control),
            &progress,
        )?
        else {
            return Ok(None);
        };
        if stop() {
            return Ok(None);
        }
        if began && other_version(job, scan.version.as_deref()) {
            return Err(VERSION_CHANGED.into());
        }
        if !began && job.record.options.scope.is_none() {
            let scope = self.wb.first_scope(&folder, &pair, &scan);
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
        require_files(&scan)?;
        if job.record.options.map != scan.map.is_some() {
            return Err(VERSION_CHANGED.into());
        }
        job.record.options.left_out.clone_from(&scan.left_out);
        job.record
            .options
            .minecraft_version
            .clone_from(&scan.version);
        job.save().map_err(detail)?;
        self.phase("model");
        if stop() {
            return Ok(None);
        }
        let facts = self.wb.resolve_model(&job.record.model)?;
        let Some(previous) = self.previous(job, &scan, &folder, &pair)? else {
            return Ok(None);
        };
        scan.leave_out(&previous, &pair.target);
        // The term work sees kept rows as installed: their names bind the new
        // rows through the harvest, and curation never settles them again.
        let installed = (previous.reused() > 0).then(|| previous.as_installed(&scan.files));
        let term_files = installed.as_deref().unwrap_or(&scan.files);
        // Names already translated in what is left out still bind.
        let named_files = term_files.iter().chain(&scan.left);
        // A saved glossary means curation already ran; questions may still come.
        let options = &job.record.options;
        let Some(terms) = TermWork::for_job(
            &scan,
            &pair.target,
            options,
            &job.record.model,
            TermWork::curates(job),
            |id| self.wb.resolve_model(id),
            stop,
        )?
        else {
            return Ok(None);
        };
        let named = RunFallbacks::resolve(self.wb, options, &terms);
        // What the job may spend in all, from what its journal says it spent.
        let priced = facts.clone();
        let models = budget::RunModels::of_job(&priced, options, &pair, &terms, &named);
        let run_budget = budget::run_budget(
            job,
            &scan,
            &previous,
            &models,
            settings.translation.budget_usd,
        );
        // The run holds to what was approved, whatever this scan says it may
        // cost; the window shows when that is more.
        let mut approved = Approved::load(&job.dir).ok_or(NEEDS_APPROVAL)?;
        if !approved.covers_scope(job) {
            return Err(NEEDS_APPROVAL.into());
        }
        let before = approved.over_usd;
        let run_budget = approved.hold(run_budget)?;
        if approved.over_usd != before {
            approved.save(&job.dir)?;
        }
        if stop() {
            return Ok(None);
        }
        // Every call of the run, curation included, holds to the approved cap.
        self.control.set_budget(run_budget.budget());
        budget::keep(job, &run_budget)?;
        self.wb.check_job_source(job)?;
        self.phase("model");
        let Some(model) = self.interruptible(
            self.wb
                .connect_model_with_effort(facts, job.record.options.reasoning_effort),
        )?
        else {
            return Ok(None);
        };
        let Some(stand_ins) = self.connect_stand_ins(&named.translate)? else {
            return Ok(None);
        };
        let model = self.probe(self.chain(ChainRole::Translate, model, stand_ins));
        // The term model only when it is another one; `None` asks the
        // translation model.
        let term_model = match job.record.options.terms_model.clone() {
            Some(id) if id != job.record.model => {
                let facts = self.wb.resolve_model(&id)?;
                let Some(client) = self.interruptible(
                    self.wb
                        .connect_model_with_effort(facts, job.record.options.terms_effort),
                )?
                else {
                    return Ok(None);
                };
                let Some(stand_ins) = self.connect_stand_ins(&named.terms)? else {
                    return Ok(None);
                };
                Some(self.probe(self.chain(ChainRole::Terms, client, stand_ins)))
            }
            _ => None,
        };
        let terms_model: &dyn TranslationModel = match &term_model {
            Some(chain) => chain,
            None => &model,
        };
        self.phase("glossary");
        // The run that builds the job's glossary takes in what moru.gg has
        // settled since; a saved glossary stays as it was.
        if !job.dir.join("glossary.json").exists() {
            community::refresh(self.wb, &pair, &self.control, &self.runtime);
        }
        let Some(prepared) = moru_runtime::prepare_job_glossary_controlled(
            &self.wb.0.data,
            job,
            self.wb.0.environment.portable() || cfg!(feature = "preview"),
            named_files,
            stop,
        )?
        else {
            return Ok(None);
        };
        // Curation finishes before the glossary is saved and the memory is
        // keyed by it; a resumed job keeps what it saved.
        let mut spent = UsageTotals::default();
        let terms = match prepared {
            JobGlossary::Saved(terms) => terms,
            JobGlossary::Fresh { terms, version } => {
                let mut curated = Vec::new();
                if job.record.options.curate_terms {
                    let store = GlossaryStore::new(self.wb.0.data.join("glossaries"));
                    let curation = self
                        .runtime
                        .block_on(curate_job(
                            job,
                            &terms,
                            CurateRun {
                                files: term_files,
                                model: terms_model,
                                control: &self.control,
                                events: &|event| (self.emit)(JobEvent::Lane(event)),
                                store: Some(&store),
                                transport: TransportPolicy::default(),
                            },
                        ))
                        .map_err(detail)?;
                    let Some(curation) = curation else {
                        budget::note_left(job, &scan, &previous, &models, &self.control)?;
                        return Ok(None);
                    };
                    spent = curation.usage;
                    curated = curation.entries.iter().map(LedgerEntry::rule).collect();
                }
                let Some(terms) = moru_runtime::save_job_glossary_controlled(
                    job,
                    terms,
                    version.as_deref(),
                    curated,
                    stop,
                )?
                else {
                    return Ok(None);
                };
                terms
            }
        };
        let memory = if job.record.options.no_tm {
            None
        } else {
            self.phase("memory");
            if stop() {
                return Ok(None);
            }
            let Some(memory) = TmMemory::new_controlled(
                moru_runtime::open_memory(&self.wb.0.data)?,
                terms.rules(),
                stop,
            ) else {
                return Ok(None);
            };
            Some(memory)
        };
        if stop() {
            return Ok(None);
        }
        let outcome = self
            .runtime
            .block_on(moru_translate::run_job_with_terms(
                job,
                JobRun {
                    files: &scan.files,
                    model: &model,
                    terms: &terms,
                    memory: memory.as_ref(),
                    control: &self.control,
                    events: &|event| (self.emit)(JobEvent::Lane(event)),
                    transport: TransportPolicy::default(),
                },
                TermsRun {
                    model: term_model
                        .as_ref()
                        .map(|client| client as &dyn TranslationModel),
                    spent,
                },
            ))
            .map_err(detail)?;
        budget::note_left(job, &scan, &previous, &models, &self.control)?;
        Ok(Some(Translated {
            stats: outcome.stats,
            unsupported: scan.unsupported,
            hardcoded: scan.hardcoded,
        }))
    }

    /// The rows this job keeps from an earlier version's translation: decided
    /// once, before the job asks to spend anything, and kept with the job so
    /// a resume keeps exactly those. `None` once the job stops.
    fn previous(
        &self,
        job: &JobDir,
        scan: &Scan,
        folder: &Path,
        pair: &LangPair,
    ) -> Result<Option<Previous>, String> {
        if let Some(saved) = Previous::load(&job.dir).map_err(detail)? {
            return Ok(Some(saved));
        }
        // The memory answers for the lines of a map's earlier version.
        if !job.record.options.reuse_previous || job.record.options.map || self.wb.is_example(job) {
            return Ok(Some(Previous::default()));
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
            return Ok(None);
        };
        let naming = previous::naming(&job.record.modpack, pair, scan.version.as_deref());
        // Over the whole pack, so what is put back later keeps its rows too.
        let Some(decided) =
            Previous::decide(&sources, scan.everything(), &naming, || self.stopped())
        else {
            return Ok(None);
        };
        decided.save(&job.dir).map_err(detail)?;
        Ok(Some(decided))
    }

    /// The approved stand-ins that connect; one without its key or sign-in
    /// now is left out rather than stopping the run. `None` once it stops.
    fn connect_stand_ins(
        &self,
        stand_ins: &[(moru_llm::Model, Option<moru_llm::Effort>)],
    ) -> Result<Option<Vec<ApprovedClient>>, String> {
        let mut clients = Vec::with_capacity(stand_ins.len());
        for (model, effort) in stand_ins {
            match self.interruptible(self.wb.connect_model_with_effort(model.clone(), *effort)) {
                Ok(Some(client)) => clients.push(client),
                Ok(None) => return Ok(None),
                Err(_) => {}
            }
        }
        Ok(Some(clients))
    }

    /// `chain`, asked with one call first when the run goes on by itself.
    fn probe(&self, chain: FallbackModel) -> Probe<FallbackModel> {
        Probe::new(chain, self.control.clone())
    }

    /// A role's model and its stand-ins, each attempt metered on its own.
    fn chain(
        &self,
        role: ChainRole,
        primary: ApprovedClient,
        stand_ins: Vec<ApprovedClient>,
    ) -> FallbackModel {
        let metered = |client: ApprovedClient| -> Box<dyn TranslationModel> {
            Box::new(Metered::new(
                client,
                self.control.budget(),
                self.control.meter(),
            ))
        };
        FallbackModel::new(
            role,
            metered(primary),
            stand_ins.into_iter().map(metered).collect(),
            TransportPolicy::default().capacity_give_up,
        )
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
