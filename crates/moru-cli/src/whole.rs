//! A job run to its end from the command line, for `translate` and for
//! `review --all`: its models, what it says on the way and what came of it.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Args;
use moru_core::glossary::GlossaryStore;
use moru_core::scene::Scene;
use moru_llm::{AssistantMessage, Request};
use moru_translate::budget::{self, Estimate, Price, Work};
use moru_translate::model::BoxFuture;
use moru_translate::{
    Crew, JobControl, JobDir, JobRecord, LaneEvent, LaneFile, LaneOutcome, MockScript, PackFacts,
    Pictures, ReviewDepth, Role, ScriptedModel, Stage, TranslationModel, TransportPolicy, WholeRun,
    run_whole_job,
};

/// What both commands take.
#[derive(Args)]
pub struct RunArgs {
    /// Who reads the translation over and redoes what was refused,
    /// `provider/model` (default: the translating model).
    #[arg(long)]
    pub review_model: Option<String>,
    /// Answer with a scripted model instead of a provider (JSON script:
    /// `{"turns": [...], "then": "echo"}`).
    #[arg(long)]
    pub mock: Option<PathBuf>,
    /// Do not fetch vanilla terms or the fonts for words in pictures. Model
    /// calls are unaffected.
    #[arg(long)]
    pub offline: bool,
    /// Progress as JSON lines on stdout instead of text on stderr.
    #[arg(long)]
    pub json: bool,
}

impl RunArgs {
    pub fn fetches_nothing(&self) -> bool {
        self.offline || self.mock.is_some()
    }
}

pub fn model_id(id: &str, option: &str) -> Result<String, String> {
    let id = moru_llm::registry::full_name(id);
    if id.contains('/') {
        Ok(id)
    } else {
        Err(format!("{option} must be provider/model, not `{id}`"))
    }
}

pub fn depth(name: &str) -> Result<ReviewDepth, String> {
    ReviewDepth::parse(name).ok_or_else(|| "use off, flagged or full".to_owned())
}

/// One script plays every model of a job, and each of its turns is used
/// once.
struct Player {
    id: String,
    script: Arc<ScriptedModel>,
}

impl TranslationModel for Player {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn complete<'a>(&'a self, request: &'a Request) -> BoxFuture<'a, AssistantMessage> {
        self.script.complete(request)
    }
}

struct Models {
    translator: Box<dyn TranslationModel>,
    terms: Option<Box<dyn TranslationModel>>,
    reviewer: Option<Box<dyn TranslationModel>>,
    merger: Option<Box<dyn TranslationModel>>,
    pictures: Option<Box<dyn TranslationModel>>,
    /// The providers that answer, and the sign-ins they use.
    providers: BTreeSet<String>,
    store: Option<moru_llm::AuthStore>,
}

/// Claude Code runs in process groups of its own, which the terminal's Ctrl-C
/// does not reach.
#[cfg(unix)]
async fn stop_with_the_terminal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut interrupt), Ok(mut terminate), Ok(mut hangup)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return;
    };
    let code = tokio::select! {
        _ = interrupt.recv() => 130,
        _ = terminate.recv() => 143,
        _ = hangup.recv() => 129,
    };
    moru_llm::claude_code::stop_all();
    std::process::exit(code);
}

fn models(record: &JobRecord, mock: Option<&Path>) -> Result<Models, String> {
    let script = mock
        .map(|path| {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let script: MockScript = serde_json::from_str(&text)
                .map_err(|e| format!("{} is not a mock script: {e}", path.display()))?;
            Ok::<_, String>(Arc::new(ScriptedModel::from_script(&record.model, script)))
        })
        .transpose()?;
    let store = moru_llm::AuthStore::open()
        .ok()
        .filter(|_| script.is_none());
    let mut providers = BTreeSet::new();
    let mut payers = BTreeSet::new();
    let mut model = |id: &String| -> Result<Box<dyn TranslationModel>, String> {
        if let Some(script) = &script {
            return Ok(Box::new(Player {
                id: id.clone(),
                script: script.clone(),
            }));
        }
        let (provider, name) = id
            .split_once('/')
            .ok_or("the model must be provider/model")?;
        let mut builder = moru_llm::client(provider, name);
        if let Some(store) = &store {
            builder = builder.auth(store);
        }
        let client = builder.build().map_err(|e| e.to_string())?;
        // Said once, however much of the job it does.
        if let Some(payer) = client.claude_code().map(crate::auth::who_pays)
            && payers.insert(payer.clone())
        {
            eprintln!("{payer}");
        }
        providers.insert(provider.to_owned());
        Ok(Box::new(client))
    };
    let options = &record.options;
    let translator = model(&record.model)?;
    let terms = options.terms_model.as_ref().map(&mut model).transpose()?;
    let reviewer = options.review_model.as_ref().map(&mut model).transpose()?;
    let merger = options.merge_model.as_ref().map(&mut model).transpose()?;
    let pictures = options.pictures_model.as_ref();
    let pictures = pictures.map(&mut model).transpose()?;
    Ok(Models {
        translator,
        terms,
        reviewer,
        merger,
        pictures,
        providers,
        store,
    })
}

/// What a run needs beside the job.
pub struct Inputs<'a> {
    pub data: &'a Path,
    pub files: &'a [LaneFile],
    /// A map's own; none for a pack.
    pub scenes: &'a [Scene],
    pub pictures: Pictures<'a>,
    pub pack: Option<&'a PackFacts>,
    /// Read what was reviewed before once more.
    pub again: bool,
}

/// What the run is expected to take, for the person who waits for it and
/// pays.
pub fn expect(job: &JobDir, inputs: &Inputs<'_>) -> Result<Estimate, String> {
    let memory = moru_runtime::job_memory(inputs.data, job, inputs.files)?;
    let mut work = Work::left(
        job,
        inputs.files,
        inputs.scenes,
        memory.as_ref(),
        inputs.again,
    )
    .map_err(|e| e.to_string())?;
    let Pictures { drawn, store, .. } = inputs.pictures;
    work.pictures = moru_translate::pictures::unread(Some(job), drawn, store);
    let options = &job.record.options;
    let of = |own: &Option<String>| own.clone().unwrap_or_else(|| job.record.model.clone());
    Ok(budget::estimate(&work, options, |role| {
        let id = match role {
            Role::Translate => job.record.model.clone(),
            Role::Terms => of(&options.terms_model),
            Role::Pictures => options
                .pictures_model
                .clone()
                .unwrap_or_else(|| of(&options.terms_model)),
            Role::Review => of(&options.review_model),
            Role::Merge => options
                .merge_model
                .clone()
                .unwrap_or_else(|| of(&options.review_model)),
        };
        let (provider, name) = id.split_once('/')?;
        let model = moru_llm::catalog().model(provider, name)?;
        Some(Price {
            rates: moru_llm::cost::call_token_cost(&model.cost, 0, None),
            thinking: 0,
        })
    }))
}

/// `about` a run, on one line.
pub fn summed(expected: &Estimate) -> String {
    let (soon, late) = expected.minutes;
    let time = format!("{:.0} to {:.0} minutes", soon.max(1.0), late.max(1.0));
    let calls = expected.calls;
    match expected.usd {
        Some((usd, most)) => format!("{calls} calls, {time}, ${usd:.2} (at most ${most:.2})"),
        None => format!("{calls} calls, {time}"),
    }
}

/// Run `job` from wherever it stands to its end.
pub fn run(job: &mut JobDir, inputs: &Inputs<'_>, args: &RunArgs) -> Result<LaneOutcome, String> {
    let err = |e: moru_translate::job::JobError| e.to_string();
    let models = models(&job.record, args.mock.as_deref())?;
    let glossary = moru_runtime::prepare_job_glossary_controlled(
        inputs.data,
        job,
        args.fetches_nothing(),
        inputs.files,
        || false,
    )?
    .expect("nothing stops it");
    let memory = (!job.record.options.no_tm)
        .then(|| moru_runtime::open_memory(inputs.data))
        .transpose()?;
    let store = GlossaryStore::new(inputs.data.join("glossaries"));
    let control = JobControl::new();
    let json_lines = args.json;
    let events = move |event: &LaneEvent| say(event, json_lines);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("starting the async runtime: {e}"))?;
    #[cfg(unix)]
    if models.providers.contains(moru_llm::claude_code::PROVIDER) {
        runtime.spawn(stop_with_the_terminal());
    }
    let whole = WholeRun {
        files: inputs.files,
        scenes: inputs.scenes,
        pictures: inputs.pictures,
        pack: inputs.pack,
        again: inputs.again,
        glossary,
        store: Some(&store),
        memory,
        control: &control,
        events: &events,
        transport: TransportPolicy::default(),
    };
    let crew = Crew {
        translator: models.translator.as_ref(),
        terms: models.terms.as_deref(),
        reviewer: models.reviewer.as_deref(),
        merger: models.merger.as_deref(),
        pictures: models.pictures.as_deref(),
    };
    let outcome = runtime
        .block_on(run_whole_job(job, whole, crew))
        .map_err(err)?;
    for provider in &models.providers {
        if let Some(why) = models
            .store
            .as_ref()
            .and_then(|store| store.unsaved(provider))
        {
            eprintln!(
                "the renewed {provider} sign-in could not be saved ({why}): run `moru auth login {provider}` before the next run"
            );
        }
    }
    Ok(outcome)
}

/// One step of a run, for the person or for a program that reads along.
fn say(event: &LaneEvent, json_lines: bool) {
    if json_lines {
        let line = serde_json::to_string(event).expect("an event serializes");
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{line}");
        return;
    }
    let mut stderr = std::io::stderr().lock();
    let _ = match event {
        LaneEvent::Preparing {
            phase,
            done: Some(done),
            total: Some(total),
        } => {
            writeln!(stderr, "{phase}: {done}/{total}")
        }
        LaneEvent::Preparing { phase, .. } => writeln!(stderr, "{phase}"),
        LaneEvent::Plan { total, settled } => {
            writeln!(stderr, "{settled}/{total} entries already settled")
        }
        LaneEvent::Progress { file, done, total } => writeln!(stderr, "{done}/{total} {file}"),
        // The files say how far this one is.
        LaneEvent::Stage {
            stage: Stage::Translate,
            ..
        } => Ok(()),
        LaneEvent::Stage { stage, done, total } => {
            let stage = serde_json::to_value(stage).expect("a stage serializes");
            writeln!(stderr, "{}: {done}/{total}", stage.as_str().unwrap_or("?"))
        }
        LaneEvent::Brief { brief } if !brief.told.is_empty() => writeln!(stderr, "{}", brief.told),
        LaneEvent::Named {
            source,
            target,
            why,
            ..
        } => match why {
            Some(why) => writeln!(stderr, "named {source}: {target} ({why})"),
            None => writeln!(stderr, "named {source}: {target}"),
        },
        LaneEvent::EntryFailed { file, key, errors } => {
            writeln!(stderr, "failed {file} {key}: {}", errors.join("; "))
        }
        LaneEvent::Corrected {
            file,
            key,
            after,
            reason,
            ..
        } => match reason {
            Some(reason) => writeln!(stderr, "corrected {file} {key}: {after} ({reason})"),
            None => writeln!(stderr, "corrected {file} {key}: {after}"),
        },
        LaneEvent::Paused { pause } => writeln!(stderr, "paused: {:?}", pause.reason),
        _ => Ok(()),
    };
}
