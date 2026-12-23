use moru_core::glossary::GlossaryStore;
use moru_core::jar::HardcodedMod;
use moru_core::scanner::ScanPhase;
use moru_runtime::JobGlossary;
use moru_translate::budget::Metered;
use moru_translate::job::Fallback;
use moru_translate::model::fallback::{ChainRole, FallbackModel};
use moru_translate::model::probe::Probe;
use moru_translate::previous::{self, Previous};
use moru_translate::run::TermsRun;
use moru_translate::terms::LedgerEntry;
use moru_translate::terms::curate::{CurateRun, curate_job};
use moru_translate::{Pause, PauseReason, TranslationModel, UsageTotals};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::auto::{Approved, NEEDS_APPROVAL};
use super::*;
use crate::locations::identity::pack_identity;
use crate::models::{ApprovedClient, Role, fallbacks};
use crate::translation_defaults::MAX_CONCURRENT;

pub(super) mod community;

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
    /// `slow`: the start row's 느긋하게 choice for this job; `None` takes the
    /// settings default. `scope`: what the person left out; `None` leaves out
    /// what the pack's latest job did ([`Workbench::first_scope`]).
    pub async fn start_job(
        &self,
        source: String,
        target: String,
        allow_upload: bool,
        slow: Option<bool>,
        scope: Option<Scope>,
        emit: impl for<'e> Fn(JobEvent<'e>) + Send + Sync + 'static,
    ) -> Result<JobResult, String> {
        let pair = pair(source, target)?;
        let selection = self.selection()?;
        let wb = self.clone();
        blocking(move || {
            // The run scans for itself.
            *lock(&wb.0.scanned) = None;
            let id = Uuid::new_v4().simple().to_string();
            let mut run = Run::new(&wb, &id, JobControl::new(), &emit)?;
            let settings = wb.settings();
            let map = selection.metadata.map;
            let upload = allow_upload && settings.auto_upload && !selection.is_example && !map;
            let now = now_ms();
            let mut job = JobDir::create(
                &wb.jobs_dir(),
                JobRecord {
                    id,
                    modpack: path_text(&selection.path),
                    source: pair.source,
                    target: pair.target,
                    model: settings.translate_model.clone(),
                    // A crash, pause or closed dialog before approval cannot grant sharing.
                    options: JobOptions {
                        map,
                        scope: scope.map(Scope::normalized),
                        ..new_job_options(&settings, slow)
                    },
                    // Fail closed until its instance permission and example marker are durable.
                    state: JobState::Cancelled,
                    pause: None,
                    usage: Default::default(),
                    created_ms: now,
                    updated_ms: now,
                },
            )
            .map_err(detail)?;
            run.lease.hold(&wb.jobs_dir(), false)?;
            wb.bind_job_instance(&job, &selection)?;
            if selection.is_example {
                fs::write(job.dir.join("example"), b"").map_err(detail)?;
            }
            job.record.state = JobState::Running;
            job.save().map_err(detail)?;
            run.execute(job, settings, upload, false)
        })
        .await
    }

    pub async fn resume_job(
        &self,
        id: String,
        allow_upload: bool,
        emit: impl for<'e> Fn(JobEvent<'e>) + Send + Sync + 'static,
    ) -> Result<JobResult, String> {
        let wb = self.clone();
        blocking(move || {
            let run = Run::new(&wb, &id, JobControl::new(), &emit)?;
            let mut job = wb.open_job(&id)?;
            if wb.is_mock(&job) {
                return Err("Resume this test job in the toolbox with its original model script; no provider was called.".into());
            }
            if !matches!(job.record.state, JobState::Paused | JobState::Running) {
                return Err("Only paused or interrupted jobs can be resumed.".into());
            }
            let settings = wb.settings();
            // Persist withdrawal before the first event, rescan, dialog, or model lookup.
            let upload = keep_upload(&wb, &mut job, &settings, allow_upload);
            job.record.state = JobState::Running;
            job.record.pause = None;
            job.record.updated_ms = now_ms();
            job.save().map_err(detail)?;
            wb.forget_tries(&job)?;
            run.execute(job, settings, upload, true)
        }).await
    }

    pub fn pause_job(&self, id: &str) -> Result<(), String> {
        self.signal_run(id, JobControl::pause)
    }

    pub fn cancel_job(&self, id: &str) -> Result<(), String> {
        self.signal_run(id, JobControl::cancel)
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

/// Whether a resumed job is still published when it completes; the
/// permission it started with may only be withdrawn.
pub(super) fn keep_upload(
    wb: &Workbench,
    job: &mut JobDir,
    settings: &Settings,
    allowed: bool,
) -> bool {
    let upload = &mut job.record.options.auto_publish;
    *upload &= allowed && settings.auto_upload;
    let upload = *upload && !wb.is_example(job);
    job.record.options.auto_publish = upload;
    upload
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

    pub(super) fn execute(
        mut self,
        mut job: JobDir,
        settings: Settings,
        upload: bool,
        resume: bool,
    ) -> Result<JobResult, String> {
        let outcome = (|| {
            (self.emit)(JobEvent::Started {
                event: "job",
                job: &self.wb.view(&job, false)?,
                control_id: &self.control_id,
            });
            self.translate(&mut job, &settings, upload, resume)
        })();
        // A try nobody asked for gives way until it lets go of the job.
        if !self.control.is_trying() {
            self.lease.signals(None);
        }
        let stop = if self.control.is_trying() {
            // Nothing got through: the job is as it was.
            None
        } else if self.control.is_cancelled() {
            Some(JobState::Cancelled)
        } else if self.control.is_paused() || outcome.is_err() {
            Some(JobState::Paused)
        } else {
            None
        };
        if let Some(state) = stop
            && job.record.state != state
        {
            let pause = (state == JobState::Paused && self.control.is_paused()).then(|| Pause {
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
        let (stats, unsupported_files, hardcoded, shared_jars) = outcome?.unwrap_or_default();
        let (
            mut export,
            mut export_error,
            mut publication,
            mut publication_error,
            mut report_warning,
        ) = (None, None, None, None, None);
        if job.record.state == JobState::Completed {
            // The window sends the job's terms once the run returns.
            if let Err(error) = self.wb.propose_finished(&job) {
                eprintln!("warning: the job's terms will not be offered to moru.gg: {error}");
            }
            // A map's copy can be gigabytes: it is made where the person wants it.
            if !job.record.options.map {
                self.phase("export");
                match self.wb.export_into(&job, &job.dir.join("exports")) {
                    Ok(files) => export = Some(files),
                    Err(error) => export_error = Some(error),
                }
            }
            let sharing_enabled = || {
                job.record.options.auto_publish && lock(&self.wb.0.preferences).settings.auto_upload
            };
            if sharing_enabled() {
                self.phase("publish");
                let published = self.runtime.block_on(self.wb.publish_approved(
                    &job,
                    shared_jars.as_ref(),
                    &mut self.lease,
                ));
                match published {
                    Ok(receipt) => {
                        // The receipt shows now; mod packs may still be uploading.
                        (self.emit)(JobEvent::Published {
                            event: "publication",
                            publication: &receipt,
                        });
                        publication = Some(receipt);
                    }
                    Err(error) => publication_error = Some(error),
                }
                if sharing_enabled() {
                    report_warning = self
                        .runtime
                        .block_on(self.wb.report_run(
                            &job,
                            &settings,
                            stats.failed_entries,
                            unsupported_files.len(),
                            &hardcoded,
                        ))
                        .err();
                }
            }
        }
        Ok(JobResult {
            job: self.wb.view(&job, false)?,
            stats,
            unsupported_files,
            export,
            export_error,
            publication,
            publication_error,
            report_warning,
            hardcoded: hardcoded::views(&hardcoded),
        })
    }
}

/// What a finished translate step returns: its stats, the source files it
/// could not read, the mods whose classes hold display text, and the jars
/// its approval named for per-mod sharing.
type Translated = (
    Stats,
    Vec<String>,
    Vec<HardcodedMod>,
    Option<std::collections::BTreeSet<String>>,
);

impl<'a> Run<'a> {
    fn translate(
        &self,
        job: &mut JobDir,
        settings: &Settings,
        upload: bool,
        resume: bool,
    ) -> Result<Option<Translated>, String> {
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
        if resume
            && job.record.options.minecraft_version != scan.version
            && (job.record.options.minecraft_version.is_some()
                || job.dir.join("glossary.json").exists())
        {
            return Err(
                "The Minecraft version has changed. Start a new translation for this pack version."
                    .into(),
            );
        }
        if !resume && job.record.options.scope.is_none() {
            let scope = self.wb.first_scope(&folder, &pair, &scan);
            scan.rescope(Some(&scope));
            job.record.options.scope = Some(scope);
        }
        require_files(&scan)?;
        if job.record.options.map != scan.map.is_some() {
            return Err(
                "The source changed between a modpack and a map. Start a new translation.".into(),
            );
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
        // The name the launcher list shows and a publication carries. A pack
        // without one, such as a vanilla game folder, is published only under
        // the job's own name: its folders say nothing about it, or name its
        // owner. A map is never published.
        let map = scan.map.as_ref().map(|map| map.name.clone());
        let name = pack_identity(&folder)
            .name
            .or_else(|| self.wb.given_name(job))
            .filter(|_| map.is_none());
        let upload = upload && name.is_some();
        if name.is_none() && job.record.options.auto_publish {
            job.record.options.auto_publish = false;
            job.save().map_err(detail)?;
        }
        let place = map
            .or(name)
            .or_else(|| Some(folder.file_name()?.to_str()?.to_owned()))
            .unwrap_or_else(|| path_text(&folder));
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
        self.phase("approval");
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
        // A run nobody asked for just now holds to what was approved last.
        let approved = if self.control.is_trying() {
            Some(Approved::load(job).ok_or(NEEDS_APPROVAL)?)
        } else {
            None
        };
        // A publishing run names the mods it shares, and shares only those;
        // failures only name fewer.
        let shared_jars = if let Some(approved) = &approved {
            approved.jars.clone().filter(|_| upload)
        } else if upload {
            let Some(jars) = self.interruptible(async {
                Ok(self
                    .wb
                    .mod_share_plan(&folder, &scan.files)
                    .await
                    .unwrap_or_default())
            })?
            else {
                return Ok(None);
            };
            jars
        } else {
            None
        };
        let mods = shared_jars.as_ref().map(std::collections::BTreeSet::len);
        let run_budget = if let Some(approved) = &approved {
            approved.hold(job, run_budget, upload)?
        } else {
            if self
                .interruptible(self.wb.approve_run(
                    &pair,
                    &place,
                    &facts,
                    &scan,
                    upload,
                    settings,
                    resume,
                    &terms,
                    &named,
                    &run_budget,
                    mods,
                    models.slow.is_some(),
                ))?
                .is_none()
            {
                return Ok(None);
            }
            Approved::new(job, &run_budget, upload, shared_jars.as_ref()).save(job)?;
            run_budget
        };
        if stop() {
            return Ok(None);
        }
        // Every call of the run, curation included, holds to the approved cap.
        self.control.set_budget(run_budget.budget());
        budget::keep(job, &run_budget)?;
        self.wb.check_job_source(job)?;
        if !resume && upload {
            job.record.options.auto_publish = true;
            job.save().map_err(detail)?;
        }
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
        Ok(Some((
            outcome.stats,
            scan.unsupported,
            scan.hardcoded,
            shared_jars,
        )))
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

/// The options a new job starts with: today's settings, the reasoning
/// levels, the term model and every model's stand-ins; `slow` is the start
/// row's 느긋하게 choice, `None` the settings default. The start row's
/// estimate reads the same ones ([`Workbench::start_estimate`]).
pub(super) fn new_job_options(settings: &Settings, slow: Option<bool>) -> JobOptions {
    JobOptions {
        reasoning_effort: settings
            .model_efforts
            .get(&settings.translate_model)
            .copied(),
        compact_short_batches: settings.compact_short_batches,
        // Empty: the translation model curates and answers.
        terms_model: (!settings.terms_model.is_empty()).then(|| settings.terms_model.clone()),
        terms_effort: settings.model_efforts.get(&settings.terms_model).copied(),
        fallbacks: frozen(settings, Role::TranslateModel),
        // A term model of its own brings its own chain.
        terms_fallbacks: if settings.terms_model.is_empty()
            || settings.terms_model == settings.translate_model
        {
            Vec::new()
        } else {
            frozen(settings, Role::TermsModel)
        },
        // Only a route with a batch endpoint goes slow.
        slow: slow.unwrap_or(settings.translation.slow)
            && crate::models::batch_route(&settings.translate_model),
        ..settings.translation.job_options()
    }
}

/// A role's fallbacks as a new job keeps them, each at its chosen reasoning
/// level.
fn frozen(settings: &Settings, role: Role) -> Vec<Fallback> {
    fallbacks(settings, role)
        .iter()
        .map(|model| Fallback {
            model: model.clone(),
            effort: settings.model_efforts.get(model).copied(),
        })
        .collect()
}

pub(super) fn verify_source(job: &JobDir) -> Result<(), String> {
    let path = Path::new(&job.record.modpack);
    check_source(path)?;
    if minecraft_version::detect(path) != job.record.options.minecraft_version {
        return Err(
            "The Minecraft version has changed. Start a new translation for this pack version."
                .into(),
        );
    }
    Ok(())
}
