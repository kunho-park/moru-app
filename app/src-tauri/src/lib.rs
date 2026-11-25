//! Backend shared by the packaged webview and the fixture-only QA host.

mod chat;
mod jobs;
mod models;
mod picture_models;
mod pictures;
mod web;
mod worlds;

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use moru_translate::{JobControl, JobDir, JobRecord, JobState, Pause, UsageTotals};
use moru_web_client::DesktopToken;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub use chat::{ChatEvent, ChatResult};
pub use jobs::{ExportResult, JobEvent, JobResult, ScanSummary};
pub use models::CatalogEntry;
pub use pictures::{PictureMode, PictureOriginal, PicturePreview, PictureRegion};
pub use web::{Account, Publication};
pub use worlds::{WorldChange, WorldProposal, WorldScan};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy)]
pub enum FolderPurpose {
    Modpack,
    World,
    Export,
}

/// Trusted shell operations, never supplied by command input.
pub trait Shell: Send + Sync + 'static {
    fn pick_folder(&self, purpose: FolderPurpose) -> Result<Option<PathBuf>, String>;
    fn confirm(&self, title: &str, message: &str) -> Result<bool, String>;
    fn open_browser(&self, url: &Url) -> Result<(), String>;
}

pub enum Environment {
    Native {
        example: PathBuf,
    },
    /// The portable host owns a disposable copy of the fixture and app data.
    Portable {
        fixture: PathBuf,
        model_origin: Option<Url>,
        web_origin: Option<Url>,
    },
}

impl Environment {
    fn portable(&self) -> bool {
        matches!(self, Self::Portable { .. })
    }

    fn example(&self) -> &Path {
        match self {
            Self::Native { example } => example,
            Self::Portable { fixture, .. } => fixture,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub lead_model: String,
    pub translate_model: String,
    pub review_model: String,
    pub terms_model: String,
    pub summarize_model: String,
    pub review_merge_model: String,
    pub auto_upload: bool,
    pub report_errors: bool,
    pub report_untranslatable: bool,
    pub ui_locale: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lead_model: String::new(),
            translate_model: String::new(),
            review_model: String::new(),
            terms_model: String::new(),
            summarize_model: String::new(),
            review_merge_model: String::new(),
            auto_upload: true,
            report_errors: true,
            report_untranslatable: true,
            ui_locale: "ko".into(),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Preferences {
    settings: Settings,
    installation_id: Uuid,
}

#[derive(Clone)]
struct Selection {
    path: PathBuf,
    is_example: bool,
}

#[derive(Serialize)]
pub struct WorkspaceState {
    version: &'static str,
    preview: bool,
    web_origin: Option<String>,
    jobs: Vec<Job>,
    selected_folder: Option<String>,
    selected_is_example: bool,
    settings: Settings,
    account: Option<Account>,
}

#[derive(Serialize)]
pub struct Job {
    id: String,
    modpack: String,
    source: String,
    target: String,
    model: String,
    api_price_known: bool,
    state: JobState,
    pause: Option<Pause>,
    usage: UsageTotals,
    created_ms: u64,
    updated_ms: u64,
    is_example: bool,
    publication: Option<Publication>,
}

#[derive(Clone)]
pub struct Workbench(Arc<Inner>);

struct Inner {
    data: PathBuf,
    environment: Environment,
    shell: Arc<dyn Shell>,
    preferences: Mutex<Preferences>,
    selected: Mutex<Option<Selection>>,
    world_source: Mutex<Option<worlds::WorldSelection>>,
    pictures: Mutex<pictures::PictureDesk>,
    local_account: Mutex<Option<(Account, DesktopToken)>>,
    operations: Mutex<HashMap<String, Option<JobControl>>>,
    scanner: Mutex<()>,
    dialogs: Arc<tokio::sync::Mutex<()>>,
    model_transport: reqwest::Client,
}

impl Workbench {
    pub fn new(
        data: PathBuf,
        environment: Environment,
        shell: Arc<dyn Shell>,
    ) -> Result<Self, String> {
        if let Environment::Portable {
            model_origin,
            web_origin,
            ..
        } = &environment
            && [model_origin.as_ref(), web_origin.as_ref()]
                .into_iter()
                .flatten()
                .any(|url| !valid_loopback_url(url))
        {
            return Err("The portable backend only accepts literal loopback origins.".into());
        }
        fs::create_dir_all(data.join("jobs")).map_err(detail)?;
        let data = data.canonicalize().map_err(detail)?;
        let preferences_path = data.join("workbench.json");
        let preferences = match read_json(&preferences_path)? {
            Some(preferences) => preferences,
            None => {
                let preferences = Preferences {
                    installation_id: Uuid::new_v4(),
                    ..Default::default()
                };
                write_json(&preferences_path, &preferences)?;
                preferences
            }
        };
        Ok(Self(Arc::new(Inner {
            data,
            environment,
            shell,
            preferences: Mutex::new(preferences),
            selected: Mutex::new(None),
            world_source: Mutex::new(None),
            pictures: Mutex::new(Default::default()),
            local_account: Mutex::new(None),
            operations: Mutex::new(HashMap::new()),
            scanner: Mutex::new(()),
            dialogs: Arc::new(tokio::sync::Mutex::new(())),
            model_transport: models::transport()?,
        })))
    }

    pub async fn workspace_state(&self) -> Result<WorkspaceState, String> {
        let this = self.clone();
        blocking(move || {
            let mut jobs = Vec::new();
            for entry in fs::read_dir(this.jobs_dir()).map_err(detail)? {
                let entry = entry.map_err(detail)?;
                let Some(id) = entry
                    .file_name()
                    .into_string()
                    .ok()
                    .filter(|id| safe_id(id))
                else {
                    continue;
                };
                if entry.file_type().map_err(detail)?.is_dir()
                    && entry.path().join("job.json").is_file()
                {
                    jobs.push(this.view(&this.open_job(&id)?, true)?);
                }
            }
            jobs.sort_unstable_by(|a, b| {
                b.updated_ms
                    .cmp(&a.updated_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            let selection = lock(&this.0.selected).clone();
            Ok(WorkspaceState {
                version: VERSION,
                preview: this.0.environment.portable() || cfg!(feature = "preview"),
                web_origin: this.web_origin().map(str::to_owned),
                jobs,
                selected_folder: selection.as_ref().map(|item| path_text(&item.path)),
                selected_is_example: selection.is_some_and(|item| item.is_example),
                settings: this.settings(),
                account: this.cached_account()?,
            })
        })
        .await
    }

    pub async fn choose_folder(&self) -> Result<Option<String>, String> {
        let Some(path) = self.pick(FolderPurpose::Modpack).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let path = canonical_dir(&path)?;
            let is_example = match &this.0.environment {
                Environment::Native { example } => example
                    .canonicalize()
                    .is_ok_and(|root| path.starts_with(root)),
                Environment::Portable { fixture, .. } => {
                    if path != *fixture {
                        return Err("The QA host can only open its configured fixture.".into());
                    }
                    false
                }
            };
            this.select(path, is_example).map(Some)
        })
        .await
    }

    pub async fn choose_example(&self) -> Result<String, String> {
        self.approve(
            "예제 모드팩",
            "내 모드팩 대신 모루의 예제 모드팩을 열어요.".into(),
        )
        .await?;
        let this = self.clone();
        blocking(move || {
            let example = canonical_dir(this.0.environment.example())?;
            this.select(example, true)
        })
        .await
    }

    fn select(&self, path: PathBuf, is_example: bool) -> Result<String, String> {
        let visible = path
            .to_str()
            .ok_or("The folder path must be valid Unicode.")?
            .to_owned();
        *lock(&self.0.selected) = Some(Selection { path, is_example });
        *lock(&self.0.pictures) = Default::default();
        Ok(visible)
    }

    fn selection(&self) -> Result<Selection, String> {
        lock(&self.0.selected)
            .clone()
            .ok_or_else(|| "Choose a modpack folder first.".into())
    }

    pub async fn save_settings(&self, settings: Settings) -> Result<Settings, String> {
        for model in [
            &settings.lead_model,
            &settings.translate_model,
            &settings.review_model,
            &settings.terms_model,
            &settings.summarize_model,
            &settings.review_merge_model,
        ] {
            if !model.is_empty() {
                self.resolve_model(model)?;
            }
        }
        if !matches!(settings.ui_locale.as_str(), "ko" | "en" | "ja" | "zh-CN") {
            return Err("Unsupported app language.".into());
        }
        let this = self.clone();
        blocking(move || {
            let mut current = lock(&this.0.preferences);
            let next = Preferences {
                settings,
                installation_id: current.installation_id,
            };
            write_json(&this.0.data.join("workbench.json"), &next)?;
            *current = next;
            Ok(current.settings.clone())
        })
        .await
    }

    fn settings(&self) -> Settings {
        lock(&self.0.preferences).settings.clone()
    }

    fn jobs_dir(&self) -> PathBuf {
        self.0.data.join("jobs")
    }

    fn open_job(&self, id: &str) -> Result<JobDir, String> {
        if !safe_id(id) {
            return Err("Invalid job ID.".into());
        }
        let root = self.jobs_dir();
        let path = root.join(id);
        if !fs::symlink_metadata(&path)
            .map_err(detail)?
            .file_type()
            .is_dir()
        {
            return Err("The job is not an app-owned directory.".into());
        }
        let job = JobDir::open(&root, id).map_err(detail)?;
        if job.record.id != id {
            return Err("The job record does not match its ID.".into());
        }
        if let Environment::Portable { fixture, .. } = &self.0.environment
            && Path::new(&job.record.modpack) != fixture
        {
            return Err("The job did not use the configured QA fixture.".into());
        }
        Ok(job)
    }

    fn view(&self, job: &JobDir, show_interrupted: bool) -> Result<Job, String> {
        let JobRecord {
            id,
            modpack,
            source,
            target,
            model,
            state,
            pause,
            usage,
            created_ms,
            updated_ms,
            ..
        } = &job.record;
        let state = if show_interrupted
            && *state == JobState::Running
            && !lock(&self.0.operations)
                .get(id)
                .is_some_and(Option::is_some)
        {
            // The process is no longer running this journal. Resume replays it.
            JobState::Paused
        } else {
            *state
        };
        Ok(Job {
            id: id.clone(),
            modpack: modpack.clone(),
            source: source.clone(),
            target: target.clone(),
            model: model.clone(),
            state,
            pause: pause.clone(),
            usage: *usage,
            created_ms: *created_ms,
            api_price_known: models::catalog_price_known(model),
            updated_ms: *updated_ms,
            is_example: self.is_example(job),
            publication: self.receipt(job)?,
        })
    }

    fn is_example(&self, job: &JobDir) -> bool {
        job.dir.join("example").is_file()
            || matches!(&self.0.environment, Environment::Native { example }
            if example.canonicalize().is_ok_and(|root| Path::new(&job.record.modpack).starts_with(root)))
    }

    fn lease(&self, key: &str, control: Option<JobControl>) -> Result<Lease, String> {
        use std::collections::hash_map::Entry;
        match lock(&self.0.operations).entry(key.to_owned()) {
            Entry::Occupied(_) => {
                Err("Another operation is still using this job or session.".into())
            }
            Entry::Vacant(entry) => {
                entry.insert(control);
                Ok(Lease {
                    inner: self.0.clone(),
                    key: key.to_owned(),
                })
            }
        }
    }

    async fn approve(&self, title: &'static str, message: String) -> Result<(), String> {
        let gate = self
            .0
            .dialogs
            .clone()
            .try_lock_owned()
            .map_err(|_| "Another native dialog is open.")?;
        let shell = self.0.shell.clone();
        blocking(move || {
            let _gate = gate;
            shell
                .confirm(title, &message)?
                .then_some(())
                .ok_or_else(|| "Cancelled by the user.".into())
        })
        .await
    }

    async fn pick(&self, purpose: FolderPurpose) -> Result<Option<PathBuf>, String> {
        let gate = self
            .0
            .dialogs
            .clone()
            .try_lock_owned()
            .map_err(|_| "Another native dialog is open.")?;
        let shell = self.0.shell.clone();
        blocking(move || {
            let _gate = gate;
            shell.pick_folder(purpose)
        })
        .await
    }
}

struct Lease {
    inner: Arc<Inner>,
    key: String,
}

impl Lease {
    fn signals(&self, next: Option<JobControl>) {
        if let Some(control) = lock(&self.inner.operations).get_mut(&self.key) {
            *control = next;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.inner.operations).remove(&self.key);
    }
}

fn keychain_entry(name: &str) -> String {
    let namespace = if cfg!(feature = "preview") {
        "moru-preview"
    } else {
        "moru-desktop"
    };
    format!("{namespace}:{name}")
}

async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(run).await.map_err(detail)?
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn detail(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn canonical_dir(path: &Path) -> Result<PathBuf, String> {
    let path = path.canonicalize().map_err(detail)?;
    if !path.is_dir() {
        return Err("Choose a directory, not a file.".into());
    }
    Ok(path)
}

fn safe_id(value: &str) -> bool {
    (1..=120).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        && !value.starts_with('-')
        && !value.ends_with('-')
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(detail(error)),
    };
    serde_json::from_reader(BufReader::new(file))
        .map(Some)
        .map_err(detail)
}

fn write_json<T: Serialize>(path: &Path, data: &T) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing app data directory.")?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(detail)?;
    serde_json::to_writer(file.as_file_mut(), data).map_err(detail)?;
    file.write_all(b"\n").map_err(detail)?;
    file.as_file().sync_all().map_err(detail)?;
    file.persist(path).map_err(detail)?;
    Ok(())
}

/// Accept only a literal loopback IPv4 origin, never proxy/DNS aliases or paths.
#[cfg(feature = "portable")]
pub fn loopback_origin(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(detail)?;
    if !value.starts_with("http://127.0.0.1:") || !valid_loopback_url(&url) {
        return Err("Expected a literal http://127.0.0.1:<port> origin.".into());
    }
    Ok(url)
}

fn valid_loopback_url(url: &Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some_and(|port| port > 0)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
}
