//! What a run may cost, how long it takes and who pays, for the button that
//! starts it. The run holds to the same figures ([`super::budget`]).

use moru_translate::TmMemory;
use moru_translate::budget::Work;
use moru_translate::previous::Previous;
use moru_translate::prompt::style_directives;

use super::budget::{Before, Chains, Member};
use super::order::RunCrew;
use super::*;
use crate::models::{AiConnection, AiState};
use crate::models::{free_api, in_use, is_local_provider, plan::is_plan};

/// Who pays for a run's calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Pays {
    /// This computer or a free route.
    Nothing,
    /// A subscription's quota.
    Plan,
    Money,
}

/// What a button that starts a run says about it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Quote {
    /// Lines that still get a translation, and how many of them the memory
    /// has: those cost nothing.
    pub(crate) lines: usize,
    pub(crate) remembered: usize,
    pub(crate) pays: Pays,
    /// What going on from here likely costs.
    pub(crate) expected_usd: Option<f64>,
    /// The cap a click on it approves, over everything the job spends:
    /// `spent_usd` is in it.
    pub(crate) cap_usd: Option<f64>,
    pub(crate) spent_usd: f64,
    /// A model it may call whose price nobody knows: no figure and no cap
    /// hold for the total.
    pub(crate) unpriced: Option<String>,
    /// As expected, and under a provider that slows it down; none for one in
    /// batches, which takes as long as the provider likes.
    pub(crate) minutes: Option<(f64, f64)>,
    /// More than a chat may spend unseen: the person sees it on a button
    /// first.
    pub(crate) asks_first: bool,
    /// One of its models sees. Without one the pictures stay as they are.
    pub(crate) sees: bool,
}

/// One preset as the start screen offers it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Offer {
    pub(crate) preset: Preset,
    #[serde(flatten)]
    pub(crate) crew: RunCrew,
    /// A model that reads pictures surer than the crew's.
    pub(crate) better_reader: Option<String>,
    pub(crate) quote: Quote,
    /// In batches at the batch price, where the translator's route has them.
    pub(crate) slow: Option<Quote>,
}

/// Another AI that can go on with a job, and what is left at its price.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobAi {
    #[serde(flatten)]
    pub(crate) ai: AiConnection,
    pub(crate) crew: RunCrew,
    pub(crate) quote: Quote,
}

impl Workbench {
    /// The crew of `preset` with the models `settings` name, or the ones of
    /// the AI they name.
    pub(super) fn run_crew(&self, settings: &Settings, preset: Preset) -> Option<RunCrew> {
        let pair = self.model_pair(in_use(settings));
        RunCrew::of(settings, pair.as_ref(), preset)
    }

    /// What translating `scan` comes to with each preset, without the rows
    /// `previous` keeps. Two that would run the same way are offered once,
    /// as the first of them.
    pub(super) fn offers(
        &self,
        scan: &Scan,
        pair: &LangPair,
        previous: Option<&Previous>,
    ) -> Vec<Offer> {
        let settings = self.settings();
        let limit = settings.translation.budget_usd;
        let memory = self.remembered(scan, pair, previous, &settings);
        let mut work = Work::of(
            &scan.files,
            &scan.scenes,
            pair,
            memory.as_ref(),
            |file, key, text| {
                previous.is_some_and(|previous| previous.get(file, key, text).is_some())
            },
        );
        let mut offers: Vec<Offer> = Vec::new();
        for preset in Preset::ALL {
            let Some(crew) = self.run_crew(&settings, preset) else {
                continue;
            };
            if offers.iter().any(|offer| offer.crew == crew) {
                continue;
            }
            work.pictures = self.unread(None, &crew.pictures, scan);
            let quote = |slow| {
                let options = crew.options(&settings, Some(slow));
                let chains = self.chains(&crew.translate, &options).ok()?;
                (chains.slow == slow)
                    .then(|| chains.quote(&work, &options, limit, &Before::default()))
            };
            let Some(streamed) = quote(false) else {
                continue;
            };
            offers.push(Offer {
                preset,
                quote: streamed,
                slow: quote(true),
                better_reader: self.better_reader(&crew.pictures),
                crew,
            });
        }
        offers
    }

    /// What going on with a job costs from here: the lines its journal, its
    /// review and an earlier version leave, under `scope` when it is given.
    /// With `review` it is one that finished, read over by today's reviewers.
    pub async fn job_quote(
        &self,
        id: String,
        scope: Option<Scope>,
        review: bool,
    ) -> Result<Quote, String> {
        let this = self.clone();
        blocking(move || {
            let mut job = this.open_job(&id)?;
            if let Some(scope) = scope {
                job.record.options.scope = Some(scope.normalized());
            }
            if review {
                this.review_with(&this.settings(), None, &mut job.record)?;
            }
            let scan = this.scan_job(&job, job.record.options.scope.as_ref())?;
            this.quote_rest(&job, &scan, review || reads_again(&job))
        })
        .await
    }

    /// Who else on this computer can go on with a job that stopped. Nobody
    /// while the provider still works on batches it was sent: their answers
    /// are paid for.
    pub async fn job_ais(&self, id: String) -> Result<Vec<JobAi>, String> {
        let mut ready = self.ai_connections().await?;
        let this = self.clone();
        blocking(move || {
            let job = this.open_job(&id)?;
            let its_own = |ai: &AiConnection| {
                let model = job.record.model.split_once('/');
                model.is_some_and(|(provider, _)| provider == ai.provider)
            };
            ready.retain(|ai| ai.state == AiState::Ready && ai.models.is_some() && !its_own(ai));
            if ready.is_empty() || !job.checkpoint.open_remote().map_err(detail)?.is_empty() {
                return Ok(Vec::new());
            }
            let scan = this.scan_job(&job, job.record.options.scope.as_ref())?;
            let mut work = this.work_left(&job, &scan, reads_again(&job))?;
            let limit = this.settings().translation.budget_usd;
            let before = Before::of(&job);
            let quoted = ready.into_iter().filter_map(|ai| {
                let mut record = job.record.clone();
                this.hand_over(&mut record, &ai.provider).ok()?;
                let chains = this.chains(&record.model, &record.options).ok()?;
                work.pictures = this.unread(Some(&job), record.pictures_reader(), &scan);
                Some(JobAi {
                    crew: RunCrew::of_job(&record),
                    quote: chains.quote(&work, &record.options, limit, &before),
                    ai,
                })
            });
            Ok(quoted.collect())
        })
        .await
    }

    /// `record` with `provider`'s models for all that is left. The person's
    /// own models are for the AI they use, and another one has its pair.
    pub(super) fn hand_over(&self, record: &mut JobRecord, provider: &str) -> Result<(), String> {
        let mut settings = self.settings();
        if in_use(&settings) != provider {
            settings = self.settings_with(provider)?;
        }
        self.run_crew(&settings, settings.preset)
            .ok_or("ai-unknown: This AI lists no model for a translation.")?
            .take_over(&settings, record);
        Ok(())
    }

    /// What is left of `job` in `scan`, and what it asks. `again`: its
    /// reviewers read all of it once more.
    pub(super) fn quote_rest(
        &self,
        job: &JobDir,
        scan: &Scan,
        again: bool,
    ) -> Result<Quote, String> {
        let options = &job.record.options;
        let chains = self.chains(&job.record.model, options)?;
        let mut work = self.work_left(job, scan, again)?;
        work.pictures = self.unread(Some(job), job.record.pictures_reader(), scan);
        let limit = self.settings().translation.budget_usd;
        Ok(chains.quote(&work, options, limit, &Before::of(job)))
    }

    /// What is left of `job` in `scan`, without its pictures.
    pub(super) fn work_left(&self, job: &JobDir, scan: &Scan, again: bool) -> Result<Work, String> {
        let previous = Previous::load(&job.dir).map_err(detail)?;
        let installed = installed(scan, previous.as_ref());
        let names = installed.as_deref().unwrap_or(&scan.files);
        let memory = moru_runtime::job_memory(&self.0.data, job, names.iter().chain(&scan.left))?;
        Work::left(job, &scan.files, &scan.scenes, memory.as_ref(), again).map_err(detail)
    }

    /// The memory as a run over `scan` would ask it. Unreadable, it answers
    /// nothing: the run says why.
    fn remembered(
        &self,
        scan: &Scan,
        pair: &LangPair,
        previous: Option<&Previous>,
        settings: &Settings,
    ) -> Option<TmMemory> {
        let options = &settings.translation;
        if options.no_tm {
            return None;
        }
        let installed = installed(scan, previous);
        let names = installed.as_deref().unwrap_or(&scan.files);
        let style = style_directives(&pair.target, options.speech_level, options.term_style);
        moru_runtime::pack_memory(
            &self.0.data,
            pair,
            scan.version.as_deref(),
            &style,
            names.iter().chain(&scan.left),
        )
        .map_err(|error| moru_core::warn!("a quote without the memory: {error}"))
        .ok()
        .flatten()
    }

    /// Pictures of `scan` that `reader`, a model, would have to look at.
    fn unread(&self, job: Option<&JobDir>, reader: &str, scan: &Scan) -> usize {
        let store = moru_runtime::pictures::readings_dir(&self.0.data, reader);
        moru_translate::pictures::unread(job, &scan.pictures, Some(&store))
    }
}

/// The files of `scan` with what an earlier version keeps installed, as a run
/// sees them: their names bind the other lines.
pub(super) fn installed(scan: &Scan, previous: Option<&Previous>) -> Option<Vec<LaneFile>> {
    let previous = previous.filter(|previous| previous.reused() > 0)?;
    Some(previous.as_installed(&scan.files))
}

pub(super) fn pays_for(model: &moru_llm::Model) -> Pays {
    if is_local_provider(&model.provider) || free_api(model) {
        Pays::Nothing
    } else if is_plan(model) {
        Pays::Plan
    } else {
        Pays::Money
    }
}

/// `models` as one chain, each at the reasoning level `settings` gives it.
pub(super) fn chain_of(models: Vec<moru_llm::Model>, settings: &Settings) -> Chains {
    let members = models
        .into_iter()
        .map(|model| -> Member {
            let id = format!("{}/{}", model.provider, model.id);
            let effort = settings.model_efforts.get(&id).copied();
            (model, effort)
        })
        .collect();
    Chains::of_one(members)
}
