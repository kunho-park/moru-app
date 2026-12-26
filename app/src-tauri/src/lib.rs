//! Backend shared by the packaged webview and the fixture-only QA host.

mod apply;
mod chat;
mod chatgpt;
mod claude_code;
mod codex;
mod existing;
mod jobs;
mod launchers;
mod locations;
mod logs;
mod maps;
mod models;
mod opening;
mod pictures;
mod play;
mod preferences;
mod prompts;
mod review_actions;
mod signin;
mod slow;
mod storage;
mod taken;
mod toolbox;
mod translation_defaults;
mod updater;
mod web;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use moru_core::world::MapSource;
use moru_llm::Effort;
use moru_translate::{
    JobBudget, JobControl, JobDir, JobRecord, JobState, Pause, Preset, Quality, ReviewDepth, Scope,
    UsageTotals,
};
use moru_web_client::DesktopToken;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub use apply::{Applied, ApplyOutcome, ApplyState, GameState, UndoOutcome};
pub use chat::{ChatEvent, ChatResult, ToolReply};
pub use chatgpt::{ChatGptAccount, ChatGptProfile};
pub use claude_code::{ClaudeAccount, ClaudePays, ClaudeState, ClaudeStep};
pub use codex::{CodexAccount, CodexStep};
pub use existing::ExistingTranslation;
pub use jobs::{
    ExportResult, FinishStep, JobAi, JobDeletion, JobEvent, JobFacts, JobResult, JobScope,
    JobsEvent, Order, PreviousPreview, Quote, ReviewPlaces, Sample, ScanEvent, ScanSummary,
    ScopePreview, SeenPrice,
};
pub use launchers::{LauncherId, LauncherInstance, LauncherList, LauncherRoot};
pub use locations::InstanceMetadata;
pub use maps::{MapCopy, MapPack, SharedMap};
pub use models::{
    AiConnection, AiKind, AiState, CatalogEntry, Connections, ModelPair, PresetChoice,
    PresetResult, Role,
};
pub use moru_core::world::look::RowLook;
pub use moru_runtime::looks::Draft;
pub use opening::{DropEvent, FromZip};
pub use pictures::Picture;
pub use play::Play;
use preferences::Preferences;
pub use storage::Storage;
pub use taken::{SharedPack, TakeEvent, Taken};
pub use toolbox::{ToolEvent, ToolPick, ToolResult, ToolStream};
pub use translation_defaults::TranslationDefaults;
#[cfg(feature = "native")]
pub use updater::Updates;
pub use updater::{UpdateView, updates_configured};
pub use web::{Account, Candidate, ProposalSummary, ProposalUpdate, Publication, TermCandidates};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 1.4.0 (Electron) owns `gg.moru.desktop`; an id of our own keeps both installed.
pub const APP_ID: &str = "gg.moru.workbench";
pub const PREVIEW_APP_ID: &str = "gg.moru.desktop.preview";

/// The installed app reads its tutorial pack and golden files beside the
/// executable, `tauri dev` from the source tree. Ask Tauri: `tauri build`
/// turns on Tauri's own `custom-protocol`, never this crate's feature of that
/// name.
#[inline]
pub const fn bundled() -> bool {
    #[cfg(feature = "native")]
    {
        // Settled at compile time, so the source-tree paths are not shipped.
        const BUNDLED: bool = !tauri::is_dev();
        BUNDLED
    }
    #[cfg(not(feature = "native"))]
    {
        false
    }
}

#[derive(Clone, Copy)]
pub enum FolderPurpose {
    Modpack,
    /// A Minecraft world folder to translate.
    Map,
    Export,
    /// Where the translated copy of a map goes.
    MapCopy,
    /// Where the resource pack of its lines goes.
    MapPack,
    /// The resource pack a map is played with.
    ResourcePack,
    LauncherRoot(LauncherId),
}

/// The child accepts moru procedures only; no shell or path to an executable comes from IPC.
pub fn worker_entrypoint() -> Option<std::process::ExitCode> {
    let mut args = std::env::args_os().skip(1);
    (args.next().as_deref() == Some(std::ffi::OsStr::new("--moru-tool-worker")))
        .then(|| moru_cli::desktop::run_worker(args.collect()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPickKind {
    File,
    Folder,
    OutputFolder,
    SaveFile,
    /// The zip a map is shared as.
    Zip,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderPage {
    AnthropicConsole,
    ChatgptUsage,
    /// How to install or update Claude Code.
    ClaudeCodeInstall,
    /// Where a [`CodexStep::Device`] code is entered.
    CodexDevice,
    // Where a provider's API account is topped up, as its own docs or
    // errors link it: `<provider>_billing`.
    AnthropicBilling,
    DeepseekBilling,
    GoogleBilling,
    GroqBilling,
    HuggingfaceBilling,
    OpenaiBilling,
    OpenrouterBilling,
    TogetherBilling,
    XaiBilling,
    ZaiBilling,
}

impl ProviderPage {
    fn url(self, locale: &str) -> &'static str {
        match self {
            Self::ClaudeCodeInstall => match locale {
                "ko" => "https://code.claude.com/docs/ko/setup",
                "ja" => "https://code.claude.com/docs/ja/setup",
                "zh-CN" => "https://code.claude.com/docs/zh-CN/setup",
                _ => moru_llm::claude_code::INSTALL_PAGE,
            },
            Self::AnthropicConsole => "https://platform.claude.com/settings/keys",
            Self::ChatgptUsage => "https://chatgpt.com/settings/usage",
            Self::CodexDevice => "https://auth.openai.com/codex/device",
            Self::AnthropicBilling => "https://platform.claude.com/spending/billing",
            Self::DeepseekBilling => "https://platform.deepseek.com/top_up",
            Self::GoogleBilling => "https://aistudio.google.com/billing",
            Self::GroqBilling => "https://console.groq.com/settings/billing",
            Self::HuggingfaceBilling => "https://huggingface.co/settings/billing",
            Self::OpenaiBilling => "https://platform.openai.com/account/billing",
            Self::OpenrouterBilling => "https://openrouter.ai/settings/credits",
            Self::TogetherBilling => {
                "https://api.together.ai/settings/organization/~current/billing"
            }
            Self::XaiBilling => "https://console.x.ai/team/default/billing",
            Self::ZaiBilling => "https://z.ai/manage-apikey/billing",
        }
    }
}

/// Trusted shell operations, never supplied by command input.
pub trait Shell: Send + Sync + 'static {
    fn pick_folder(&self, purpose: FolderPurpose, title: &str) -> Result<Option<PathBuf>, String>;
    fn pick_tool_path(&self, kind: ToolPickKind, title: &str) -> Result<Option<PathBuf>, String>;
    fn confirm(&self, title: &str, message: &str) -> Result<bool, String>;
    fn open_browser(&self, url: &Url) -> Result<(), String>;
    fn open_directory(&self, _path: &Path) -> Result<(), String> {
        Err("Opening folders is not available in this host.".into())
    }
    /// Tell a person who looks elsewhere about job `id`; one who has the
    /// window in front of them sees it there.
    fn notify(&self, _title: &str, _body: &str, _id: &str) {}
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

    fn golden_dir(&self) -> PathBuf {
        if let Self::Native { example } = self
            && bundled()
        {
            example.with_file_name("golden")
        } else {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
    System,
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
    /// Who reads what is drawn into pictures; empty follows the preset.
    pub pictures_model: String,
    /// Up to two models each role moves to, in order, when its own model's
    /// route fails.
    pub fallbacks: BTreeMap<models::Role, Vec<String>>,
    /// Saved role assignments, by the name the person gave them.
    pub presets: BTreeMap<String, models::SavedPreset>,
    /// A role's own compaction point in tokens; absent compacts at half the
    /// window, up to 100K.
    pub compaction: BTreeMap<models::Role, u64>,
    /// Explicit choices only, keyed by the full provider/model identifier.
    pub model_efforts: BTreeMap<String, Effort>,
    /// Paid chat models the person allowed once, by provider/model. Only the
    /// native prompt adds one; settings can only remove them.
    pub approved_chat_models: BTreeSet<String>,
    /// An OpenAI-compatible server the person named, as its base URL
    /// (`https://host/v1`); its models are `custom/<model>`. Only
    /// `set_custom_server` changes it.
    pub custom_server: String,
    /// The Claude Code the person picked; empty finds one. Only
    /// `claude_choose` changes it.
    pub claude_path: String,
    pub compact_short_batches: bool,
    /// What new jobs translate with.
    pub translation: TranslationDefaults,
    /// The AI new jobs use, by its provider's id; the role models a person
    /// named come first. Empty until one is chosen.
    pub ai: String,
    /// The recipe new jobs follow.
    pub preset: Preset,
    /// How much reviewers read, when it is not the preset's own.
    pub review: Option<ReviewDepth>,
    /// A finished translation goes into the game it came from.
    pub auto_apply: bool,
    /// Before translating, ask moru.gg whether the pack is translated already.
    pub check_existing: bool,
    pub auto_upload: bool,
    /// Signed in, a publication also shares each identified mod's own pack.
    pub share_mods: bool,
    pub report_errors: bool,
    pub report_untranslatable: bool,
    /// Offer moru.gg's shared glossary the job's recurring terms and the
    /// readings set in review.
    pub propose_terms: bool,
    pub ui_locale: String,
    /// None follows the window's own default.
    pub theme: Option<Theme>,
    /// The language packs are translated into; empty follows the window's.
    pub target: String,
    /// Tell a person who looks elsewhere that a job is done or needs them.
    pub notify: bool,
    /// What the window shows once and has shown: `intro`, `first_setup`,
    /// `older_jobs`. Its own storage has these too, but no other window can
    /// read that.
    pub seen: BTreeSet<String>,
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
            pictures_model: String::new(),
            fallbacks: BTreeMap::new(),
            presets: BTreeMap::new(),
            compaction: BTreeMap::new(),
            model_efforts: BTreeMap::new(),
            approved_chat_models: BTreeSet::new(),
            custom_server: String::new(),
            claude_path: String::new(),
            compact_short_batches: true,
            translation: TranslationDefaults::default(),
            ai: String::new(),
            preset: Preset::default(),
            review: None,
            auto_apply: true,
            check_existing: true,
            auto_upload: true,
            share_mods: true,
            report_errors: true,
            report_untranslatable: true,
            propose_terms: true,
            ui_locale: "ko".into(),
            theme: None,
            target: String::new(),
            notify: true,
            seen: BTreeSet::new(),
        }
    }
}

#[derive(Clone)]
struct Selection {
    path: PathBuf,
    /// The resource pack the person chose for the map.
    map_pack: Option<PathBuf>,
    is_example: bool,
    grant: locations::DirectoryGrant,
    metadata: InstanceMetadata,
}

impl Selection {
    fn source(&self) -> MapSource<'_> {
        MapSource {
            save: &self.path,
            pack: self.map_pack.as_deref(),
        }
    }
}

#[derive(Serialize)]
pub struct WorkspaceState {
    version: &'static str,
    preview: bool,
    web_origin: Option<String>,
    jobs: Vec<Job>,
    selected_folder: Option<String>,
    selected_instance: Option<InstanceMetadata>,
    selected_is_example: bool,
    settings: Settings,
    account: Option<Account>,
    /// Whether jobs go on with the window closed.
    runs_without_window: bool,
    /// Whether the window hears of what is dropped on it.
    takes_drops: bool,
}

#[derive(Clone, Serialize)]
pub struct Job {
    id: String,
    modpack: String,
    display_name: Option<String>,
    instance: Option<InstanceMetadata>,
    export_directory: Option<String>,
    export_automatic: bool,
    can_open_instance: bool,
    source: String,
    target: String,
    model: String,
    reasoning_effort: Option<Effort>,
    /// The job's ceiling on provider calls at once.
    max_concurrent: usize,
    api_price_known: bool,
    state: JobState,
    pause: Option<Pause>,
    usage: UsageTotals,
    /// The cap of a paid job that has not finished, and what is left once it
    /// stopped there.
    budget: Option<JobBudget>,
    created_ms: u64,
    updated_ms: u64,
    is_example: bool,
    is_mock: bool,
    /// Translates a Minecraft map: its result is a copy of it.
    is_map: bool,
    /// Started slow (느긋하게): its lane calls go to the batch endpoint.
    slow: bool,
    auto_publish: bool,
    publication: Option<Publication>,
    /// Its translation is in its instance: it is deleted only after undo.
    applied: bool,
    /// Terms offered to moru.gg's shared glossary and what it took.
    term_proposals: Option<ProposalSummary>,
    /// What the job leaves out; none in jobs from before there was a choice.
    scope: Option<Scope>,
    left_out: jobs::LeftView,
    /// Where it stands, and whether it goes on by itself.
    now: jobs::Now,
    goes_on: bool,
    /// Who translates, settles terms, reviews and merges.
    crew: jobs::RunCrew,
    /// What its run may cost, when that is more than was agreed to. It keeps
    /// to the cap.
    over_usd: Option<f64>,
    /// What became of its rows.
    quality: Option<Quality>,
    /// Its files, the game and moru.gg, once it is finished.
    after: Option<jobs::AfterView>,
    /// Where the translation came from, when it was not made here.
    taken: Option<Taken>,
    /// It goes into the game it came from by itself.
    apply: bool,
    /// It was finished, and its reviewers read all of it once more.
    again: bool,
    /// What it took of the limits of the plans that translated it.
    plan_use: Vec<jobs::PlanUse>,
    /// Pictures that stay as they are because no model could read them.
    pictures_unread: usize,
}

/// Each lease's key, with the control of one that is a run.
type Operations = HashMap<String, Option<(Uuid, JobControl)>>;

#[derive(Clone)]
pub struct Workbench(Arc<Inner>);

struct Inner {
    data: PathBuf,
    environment: Environment,
    shell: Arc<dyn Shell>,
    preferences: Mutex<Preferences>,
    selected: Mutex<Option<Selection>>,
    /// The start page's last scan.
    scanned: Mutex<Option<jobs::Scanned>>,
    map_patch: maps::KeptPatch,
    gallery: pictures::Kept,
    looks: maps::KeptLooks,
    keeper: jobs::Keeper,
    finishing: jobs::Finishing,
    logs: logs::Logs,
    /// Held while a job is made, so two clicks make one.
    starting: Mutex<()>,
    /// Held while a pack is laid out of its file.
    unpacking: Mutex<()>,
    drops: opening::Drops,
    launcher_gate: Mutex<launchers::MetadataCache>,
    local_account: Mutex<Option<(Account, DesktopToken)>>,
    web_login: web::WebLoginAttempts,
    operations: Mutex<Operations>,
    /// A lease was let go.
    released: Condvar,
    proposals: web::Proposals,
    candidates: web::Candidates,
    /// Closed while an update installs; counts what leases can't name.
    restart: updater::RestartGate,
    /// Mod packs still uploading after their publication returned.
    mod_shares: web::ModShares,
    scanner: tokio::sync::Mutex<()>,
    dialogs: Arc<tokio::sync::Mutex<()>>,
    model_transport: reqwest::Client,
    chatgpt: chatgpt::ChatGpt,
    codex: codex::Codex,
    claude: claude_code::Claude,
    /// Whether it was signed in when it was last asked.
    claude_ready: AtomicBool,
    /// The look at a pack the window waits for.
    scanning: Mutex<Option<JobControl>>,
    /// What the last look for an AI found.
    ai: models::Kept,
    toolbox: toolbox::ToolboxState,
    /// Chat tool calls the window is running, and turns it may stop.
    chats: chat::Chats,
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
        jobs::sweep_deleted(&data.join("jobs"));
        let preferences_path = data.join("workbench.json");
        let preferences = match Preferences::read(&preferences_path)? {
            Some(preferences) => preferences,
            None => {
                let preferences = Preferences {
                    settings: Settings {
                        ui_locale: preferences::first_language().into(),
                        ..Default::default()
                    },
                    installation_id: Uuid::new_v4(),
                    ..Default::default()
                };
                preferences.write(&preferences_path)?;
                preferences
            }
        };
        let model_transport = models::transport()?;
        let chatgpt = chatgpt::ChatGpt::new(
            !environment.portable(),
            data.clone(),
            model_transport.clone(),
        );
        let codex = codex::Codex::new(!environment.portable(), &data, model_transport.clone());
        let claude = claude_code::Claude::new(
            claude_code::OFFERED && !environment.portable(),
            &data,
            &preferences.settings.claude_path,
        );
        Ok(Self(Arc::new(Inner {
            logs: logs::Logs::new(&data),
            data,
            environment,
            shell,
            preferences: Mutex::new(preferences),
            selected: Mutex::new(None),
            scanned: Mutex::new(None),
            map_patch: Mutex::default(),
            gallery: Mutex::default(),
            looks: Mutex::default(),
            keeper: Default::default(),
            finishing: Default::default(),
            starting: Mutex::new(()),
            unpacking: Mutex::new(()),
            drops: Default::default(),
            launcher_gate: Mutex::new(Default::default()),
            local_account: Mutex::new(None),
            web_login: Default::default(),
            operations: Mutex::new(HashMap::new()),
            released: Condvar::new(),
            proposals: Default::default(),
            candidates: Default::default(),
            restart: Default::default(),
            mod_shares: Default::default(),
            scanner: tokio::sync::Mutex::new(()),
            dialogs: Arc::new(tokio::sync::Mutex::new(())),
            model_transport,
            chatgpt,
            codex,
            claude,
            claude_ready: AtomicBool::default(),
            scanning: Mutex::default(),
            ai: Default::default(),
            toolbox: Default::default(),
            chats: Default::default(),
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
                    match this.open_job(&id) {
                        Ok(job) => jobs.push(this.view(&job, true)?),
                        // Deleted while the list was read.
                        Err(_)
                            if fs::symlink_metadata(entry.path())
                                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) => {}
                        Err(error) => return Err(error),
                    }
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
                selected_instance: selection.as_ref().map(|item| item.metadata.clone()),
                selected_is_example: selection.is_some_and(|item| item.is_example),
                settings: this.settings(),
                account: this.cached_account()?,
                runs_without_window: !this.0.environment.portable(),
                takes_drops: !this.0.environment.portable(),
            })
        })
        .await
    }

    pub async fn chatgpt_account(&self) -> Result<ChatGptAccount, String> {
        Ok(self.0.chatgpt.account().await?)
    }

    pub async fn chatgpt_profiles(&self) -> Result<Vec<ChatGptProfile>, String> {
        Ok(self.0.chatgpt.profiles().await?)
    }

    pub async fn chatgpt_login(
        &self,
        attempt_id: Uuid,
        profile: Option<String>,
        new_account: Option<bool>,
    ) -> Result<ChatGptAccount, String> {
        let account = self
            .0
            .chatgpt
            .login(
                self.0.shell.clone(),
                attempt_id,
                profile,
                new_account.unwrap_or(false),
            )
            .await?;
        self.signed_in().await;
        Ok(account)
    }

    /// What waited for a sign-in goes on.
    async fn signed_in(&self) {
        let this = self.clone();
        let _ = blocking(move || {
            this.account_changed();
            Ok(())
        })
        .await;
    }

    pub async fn chatgpt_cancel(&self, attempt_id: Uuid) -> Result<ChatGptAccount, String> {
        Ok(self.0.chatgpt.cancel(attempt_id).await?)
    }

    pub async fn chatgpt_logout(&self) -> Result<ChatGptAccount, String> {
        Ok(self.0.chatgpt.logout().await?)
    }

    pub async fn codex_account(&self) -> Result<CodexAccount, String> {
        Ok(self.0.codex.account().await?)
    }

    /// Sign in with ChatGPT the way Codex does: in the browser, or with a
    /// code when `device` asks for one or the browser cannot come back.
    pub async fn codex_login(
        &self,
        attempt_id: Uuid,
        device: Option<bool>,
        step: impl Fn(CodexStep) + Send + Sync + 'static,
    ) -> Result<CodexAccount, String> {
        let shell = self.0.shell.clone();
        let account = self
            .0
            .codex
            .login(
                move |url| shell.open_browser(&url),
                Some(attempt_id),
                device.unwrap_or(false),
                step,
            )
            .await?;
        self.signed_in().await;
        Ok(account)
    }

    pub async fn codex_cancel(&self, attempt_id: Uuid) -> Result<CodexAccount, String> {
        Ok(self.0.codex.cancel(attempt_id).await?)
    }

    pub async fn codex_logout(&self) -> Result<CodexAccount, String> {
        Ok(self.0.codex.logout().await?)
    }

    /// Looks for Claude Code on this computer and asks it who is signed in.
    pub async fn claude_account(&self) -> Result<ClaudeAccount, String> {
        Ok(self.ask_claude().await)
    }

    /// People sign in from a terminal too: what waited for it goes on.
    pub(crate) async fn ask_claude(&self) -> ClaudeAccount {
        let account = self.0.claude.account().await;
        let ready = account.state == ClaudeState::Ready;
        if self.0.claude_ready.swap(ready, Ordering::Relaxed) != ready && ready {
            self.signed_in().await;
        }
        account
    }

    /// Sign in with Claude Code's own sign-in, in the browser it opens.
    pub async fn claude_login(
        &self,
        attempt_id: Uuid,
        step: impl Fn(ClaudeStep) + Send + Sync + 'static,
    ) -> Result<ClaudeAccount, String> {
        let account = self.0.claude.login(Some(attempt_id), step).await?;
        self.signed_in().await;
        Ok(account)
    }

    pub async fn claude_cancel(&self, attempt_id: Uuid) -> Result<ClaudeAccount, String> {
        Ok(self.0.claude.cancel(attempt_id).await?)
    }

    /// Use the program the person points at, or look for one again.
    pub async fn claude_choose(&self, reset: bool) -> Result<ClaudeAccount, String> {
        if !self.0.claude.configured() {
            return self.claude_account().await;
        }
        let path = if reset {
            None
        } else {
            let title = prompts::Lang::of(&self.settings().ui_locale).pick([
                "Claude Code 실행 파일 선택",
                "Choose the Claude Code program",
                "Claude Code の実行ファイルを選択",
                "选择 Claude Code 程序",
            ]);
            let gate = self
                .0
                .dialogs
                .clone()
                .try_lock_owned()
                .map_err(|_| "Another native dialog is open.")?;
            let (shell, title) = (self.0.shell.clone(), title.to_owned());
            let picked = blocking(move || {
                let _gate = gate;
                shell.pick_tool_path(ToolPickKind::File, &title)
            });
            let Some(path) = picked.await? else {
                return self.claude_account().await;
            };
            Some(path)
        };
        let (kept, account) = self.0.claude.choose(path).await?;
        let this = self.clone();
        blocking(move || this.change_settings(|settings| settings.claude_path = kept)).await?;
        self.signed_in().await;
        Ok(account)
    }

    pub async fn open_provider_page(&self, page: ProviderPage) -> Result<(), String> {
        let url =
            Url::parse(page.url(&self.settings().ui_locale)).expect("fixed provider HTTPS URL");
        let shell = self.0.shell.clone();
        blocking(move || shell.open_browser(&url)).await
    }

    pub async fn choose_folder(&self) -> Result<Option<String>, String> {
        let Some(path) = self.pick(FolderPurpose::Modpack).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || this.open_path(&path).map(Some)).await
    }

    pub async fn choose_example(&self) -> Result<String, String> {
        let this = self.clone();
        blocking(move || {
            let example = canonical_dir(this.0.environment.example())?;
            this.select(example, true)
        })
        .await
    }

    fn select(&self, path: PathBuf, is_example: bool) -> Result<String, String> {
        self.select_with(path, is_example, None)
    }

    /// `metadata`: what a launcher listing already read for this folder.
    fn select_with(
        &self,
        path: PathBuf,
        is_example: bool,
        metadata: Option<InstanceMetadata>,
    ) -> Result<String, String> {
        let visible = path
            .to_str()
            .ok_or("The folder path must be valid Unicode.")?
            .to_owned();
        let grant = locations::DirectoryGrant::source(&path)?;
        let metadata = InstanceMetadata {
            zip: self.zip_of(&path),
            ..metadata.unwrap_or_else(|| grant.metadata())
        };
        *lock(&self.0.selected) = Some(Selection {
            path,
            map_pack: None,
            is_example,
            grant,
            metadata,
        });
        *lock(&self.0.scanned) = None;
        Ok(visible)
    }

    pub async fn selected_instance(&self) -> Result<Option<InstanceMetadata>, String> {
        Ok(lock(&self.0.selected)
            .as_ref()
            .map(|item| item.metadata.clone()))
    }

    /// The language the open pack or map is written in, where its files say.
    pub async fn pack_language(&self) -> Result<Option<String>, String> {
        let selection = self.selection()?;
        blocking(move || Ok(moru_core::languages::main_language(&selection.path))).await
    }

    fn selection(&self) -> Result<Selection, String> {
        lock(&self.0.selected)
            .clone()
            .ok_or_else(|| "Choose a modpack folder first.".into())
    }

    /// `patch` holds what the person changed and nothing else: the window's
    /// copy of the rest may be older than what a start or the chat has kept.
    pub async fn patch_settings(
        &self,
        patch: serde_json::Map<String, serde_json::Value>,
    ) -> Result<Settings, String> {
        let settings = self.settings();
        if patch.is_empty() {
            return Ok(settings);
        }
        self.check_settings(&settings.patched(&patch)?).await?;
        self.keep_settings(move |current| current.patched(&patch))
            .await
    }

    pub(crate) async fn save_settings(&self, settings: Settings) -> Result<Settings, String> {
        self.check_settings(&settings).await?;
        self.keep_settings(move |_| Ok(settings)).await
    }

    async fn check_settings(&self, settings: &Settings) -> Result<(), String> {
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
        let reads = &settings.pictures_model;
        if !reads.is_empty()
            && *reads != self.settings().pictures_model
            && !self.resolve_model(reads)?.accepts_images()
        {
            return Err("pictures-blind: This model reads only text.".into());
        }
        self.validate_model_efforts(settings).await?;
        self.validate_roles(settings, &self.settings())?;
        models::check_saved_presets(&settings.presets)?;
        if !matches!(settings.ui_locale.as_str(), "ko" | "en" | "ja" | "zh-CN") {
            return Err("Unsupported app language.".into());
        }
        settings.translation.validate()
    }

    async fn keep_settings(
        &self,
        change: impl FnOnce(&Settings) -> Result<Settings, String> + Send + 'static,
    ) -> Result<Settings, String> {
        let this = self.clone();
        blocking(move || {
            let (mut withdrawn, mut stays_paused) = (false, false);
            let saved = this.change_preferences(|preferences| {
                let current = &preferences.settings;
                let mut settings = change(current)?;
                settings.fallbacks.retain(|_, chain| !chain.is_empty());
                // Revoking is always allowed; granting is the chat prompt's job.
                settings
                    .approved_chat_models
                    .retain(|id| current.approved_chat_models.contains(id));
                settings.custom_server = current.custom_server.clone();
                settings.claude_path = current.claude_path.clone();
                withdrawn = current.auto_upload && !settings.auto_upload;
                stays_paused = current.translation.auto_resume && !settings.translation.auto_resume;
                preferences.settings = settings;
                if withdrawn {
                    preferences.private_before_ms = moru_translate::job::now_ms();
                }
                Ok(())
            })?;
            if stays_paused {
                this.call_off_tries();
            }
            if withdrawn {
                this.withdraw_sharing();
            }
            Ok(saved)
        })
        .await
    }

    /// Apply one change to the latest settings and keep it on disk.
    fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
        self.change_preferences(|preferences| {
            change(&mut preferences.settings);
            Ok(())
        })
    }

    fn change_preferences(
        &self,
        change: impl FnOnce(&mut Preferences) -> Result<(), String>,
    ) -> Result<Settings, String> {
        let mut current = lock(&self.0.preferences);
        let mut next = Preferences {
            settings: current.settings.clone(),
            ..*current
        };
        change(&mut next)?;
        next.write(&self.0.data.join("workbench.json"))?;
        *current = next;
        Ok(current.settings.clone())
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
        let job = JobDir {
            checkpoint: moru_translate::job::Checkpoint::new(
                path.join(moru_translate::job::CHECKPOINT_FILE),
            ),
            record: locations::read_job_record(&path)?,
            dir: path,
        };
        if job.record.id != id {
            return Err("The job record does not match its ID.".into());
        }
        if !self.may_read(Path::new(&job.record.modpack)) {
            return Err("The job did not use the configured QA fixture.".into());
        }
        Ok(job)
    }

    /// Whether a pack is this host's to read: the QA host has its fixture, what
    /// is in it (a map in one file) and what came out of it.
    fn may_read(&self, pack: &Path) -> bool {
        match &self.0.environment {
            Environment::Native { .. } => true,
            Environment::Portable { fixture, .. } => {
                pack.starts_with(fixture)
                    || self.portable_launcher_instance(pack)
                    || self.zip_of(pack).is_some()
            }
        }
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
        let location = self.job_locations(job);
        let (now, goes_on) = self.now(job);
        Ok(Job {
            id: id.clone(),
            modpack: modpack.clone(),
            display_name: location.display_name,
            instance: location.instance,
            export_directory: location.export_directory,
            export_automatic: location.export_automatic,
            can_open_instance: location.can_open_instance,
            source: source.clone(),
            target: target.clone(),
            model: model.clone(),
            reasoning_effort: job.record.options.reasoning_effort,
            max_concurrent: job.record.options.max_concurrent,
            state,
            pause: pause.clone(),
            usage: *usage,
            budget: matches!(state, JobState::Paused | JobState::Running)
                .then(|| job.budget())
                .flatten(),
            created_ms: *created_ms,
            api_price_known: self.price_known(model),
            updated_ms: *updated_ms,
            is_example: self.is_example(job),
            is_mock: self.is_mock(job),
            is_map: job.record.options.map,
            // A route without a batch endpoint streams whatever the option.
            slow: job.record.options.slow && models::batch_route(model),
            auto_publish: self.shares(job),
            publication: self.receipt(job)?,
            applied: self.has_apply(job),
            term_proposals: self.term_proposals(job),
            scope: job.record.options.scope.clone(),
            left_out: (&job.record.options.left_out).into(),
            now,
            goes_on,
            crew: jobs::RunCrew::of_job(&job.record),
            over_usd: jobs::over_usd(job),
            // Unreadable, the result is shown without it.
            quality: Quality::load(job).ok().flatten(),
            taken: taken::taken(job),
            apply: job.record.options.apply,
            again: jobs::reads_again(job),
            after: self.after_view(job),
            plan_use: jobs::plan_use(job),
            pictures_unread: moru_runtime::pictures::left_alone(job),
        })
    }

    fn is_mock(&self, job: &JobDir) -> bool {
        job.dir.join("toolbox-mock").is_file()
    }

    fn is_example(&self, job: &JobDir) -> bool {
        job.dir.join("example").is_file()
            || matches!(&self.0.environment, Environment::Native { example }
            if example.canonicalize().is_ok_and(|root| Path::new(&job.record.modpack).starts_with(root)))
    }

    fn lease(&self, key: &str, control: Option<(Uuid, JobControl)>) -> Result<Lease, String> {
        self.try_lease(key, control, false).map_err(String::from)
    }

    /// The lease for a look at a job, once whatever else looks at it is
    /// through. `None` while its translation only goes where it is used: that
    /// changes no row.
    fn lease_to_look(&self, id: &str) -> Result<Option<Lease>, String> {
        match self.lease_in_turn(id, None, || self.finishing(id)) {
            Ok(lease) => Ok(Some(lease)),
            Err(_) if self.finishing(id) => Ok(None),
            Err(held) => Err(held.into()),
        }
    }

    /// The lease for what a person does with a job: whoever only reads it,
    /// this window too, is through in a moment. What it is on its way to can
    /// take minutes, and nobody waits for that.
    fn lease_to_change(&self, id: &str) -> Result<Lease, String> {
        self.lease_in_turn(id, None, || self.finishing(id))
            .map_err(String::from)
    }

    /// The same from where nothing may block, for a run of `control` too.
    async fn lease_for_change(
        &self,
        id: &str,
        control: Option<(Uuid, JobControl)>,
    ) -> Result<Lease, String> {
        let (this, id) = (self.clone(), id.to_owned());
        blocking(move || {
            this.lease_in_turn(&id, control, || this.finishing(&id))
                .map_err(String::from)
        })
        .await
    }

    /// The lease, after whatever else has it for a short while, or who keeps
    /// it: a run, or anything else `for_long`.
    fn lease_in_turn(
        &self,
        id: &str,
        control: Option<(Uuid, JobControl)>,
        for_long: impl Fn() -> bool,
    ) -> Result<Lease, Held> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match self.try_lease(id, control.clone(), false) {
                Err(Held::Here { runs: false }) if Instant::now() < until && !for_long() => {
                    let operations = lock(&self.0.operations);
                    let soon = Duration::from_millis(200);
                    let _ = self
                        .0
                        .released
                        .wait_timeout_while(operations, soon, |held| held.contains_key(id));
                }
                other => return other,
            }
        }
    }

    /// The lease, or who has it. A job's lease also takes the job's lock,
    /// which every app on the same data honours; see `Lease::hold` for
    /// `strict`.
    fn try_lease(
        &self,
        key: &str,
        control: Option<(Uuid, JobControl)>,
        strict: bool,
    ) -> Result<Lease, Held> {
        use std::collections::hash_map::Entry;
        let mut operations = lock(&self.0.operations);
        // Under the lock `begin_restart` closes the gate with.
        if self.0.restart.closed() {
            return Err(Held::Failed("moru is restarting to update.".into()));
        }
        if control
            .as_ref()
            .is_some_and(|(_, control)| control.is_trying())
        {
            // A run nobody asked for never goes beside another.
            if operations.values().any(Option::is_some) {
                return Err(Held::Here { runs: true });
            }
        } else {
            operations = self.go_first(operations, key, control.is_some());
        }
        match operations.entry(key.to_owned()) {
            Entry::Occupied(entry) => {
                return Err(Held::Here {
                    runs: entry.get().is_some(),
                });
            }
            Entry::Vacant(entry) => {
                entry.insert(control);
            }
        }
        drop(operations);
        let mut lease = Lease {
            inner: self.0.clone(),
            key: key.to_owned(),
            job: None,
        };
        // A new job has no folder yet: its run locks the job once it does.
        let dir = self.jobs_dir().join(key);
        if safe_id(key)
            && fs::symlink_metadata(&dir)
                .is_ok_and(|info| info.is_dir() && !moru_core::golden::is_link(&info))
        {
            lease.hold(&self.jobs_dir(), strict)?;
        }
        Ok(lease)
    }

    /// What the person does goes before a run nobody asked for, while that
    /// only tries: it gives up when it holds `key`, or when this is a `run`
    /// too, and has let go of `key` on return.
    fn go_first<'a>(
        &self,
        operations: MutexGuard<'a, Operations>,
        key: &str,
        run: bool,
    ) -> MutexGuard<'a, Operations> {
        let mut in_the_way = false;
        for (held, control) in &*operations {
            if let Some((_, control)) = control
                && (run || held == key)
                && control.give_way()
            {
                in_the_way |= held == key;
            }
        }
        if !in_the_way {
            return operations;
        }
        // Its call is dropped at once; only a scan takes a moment to stop.
        self.0
            .released
            .wait_timeout_while(operations, Duration::from_secs(5), |operations| {
                operations.contains_key(key)
            })
            .unwrap_or_else(|error| error.into_inner())
            .0
    }

    /// Native yes/no prompt, only before saved data is deleted or something
    /// no button showed the price of is paid for: a short question and its
    /// numbers, never an explanation.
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
        let title = self.title(match purpose {
            FolderPurpose::Modpack => [
                "모드팩 폴더 선택",
                "Choose a modpack folder",
                "Modpack のフォルダーを選択",
                "选择整合包文件夹",
            ],
            FolderPurpose::Map => [
                "번역할 맵의 월드 폴더 선택",
                "Choose a map's world folder",
                "マップのワールドフォルダーを選択",
                "选择地图的世界文件夹",
            ],
            FolderPurpose::Export => [
                "저장할 폴더 선택",
                "Choose where to save",
                "保存先のフォルダーを選択",
                "选择保存位置",
            ],
            FolderPurpose::MapCopy => [
                "번역한 맵을 저장할 폴더 선택",
                "Choose where to save the translated map",
                "翻訳したマップの保存先を選択",
                "选择译后地图的保存位置",
            ],
            FolderPurpose::MapPack => [
                "리소스팩을 저장할 폴더 선택",
                "Choose where to save the resource pack",
                "リソースパックの保存先を選択",
                "选择资源包的保存位置",
            ],
            FolderPurpose::ResourcePack => [
                "맵의 리소스팩 폴더 선택",
                "Choose the folder of the map's resource pack",
                "マップのリソースパックのフォルダーを選択",
                "选择地图资源包的文件夹",
            ],
            FolderPurpose::LauncherRoot(_) => [
                "런처의 인스턴스 폴더 선택",
                "Choose the launcher's instances folder",
                "ランチャーのインスタンスフォルダーを選択",
                "选择启动器的实例文件夹",
            ],
        });
        let shell = self.0.shell.clone();
        blocking(move || {
            let _gate = gate;
            shell.pick_folder(purpose, title)
        })
        .await
    }
}

/// Who has a lease that could not be taken.
enum Held {
    /// Other work in this app; `runs` when it can be paused or stopped: a
    /// translation or a retranslation.
    Here { runs: bool },
    /// Another app on the same data holds the job's lock.
    Elsewhere,
    /// The job's lock could not be opened.
    Failed(String),
}

impl From<Held> for String {
    fn from(held: Held) -> Self {
        match held {
            Held::Here { .. } | Held::Elsewhere => {
                "Another operation is still using this job or session.".into()
            }
            Held::Failed(error) => error,
        }
    }
}

struct Lease {
    inner: Arc<Inner>,
    key: String,
    /// The job's lock while the job has a folder.
    job: Option<jobs::lock::JobLock>,
}

impl Lease {
    /// This lease for work that outlives its holder, such as mod packs still
    /// uploading after a publication returned: the job and its lock stay
    /// held until the returned lease drops, and this one releases nothing.
    fn hand_over(&mut self) -> Lease {
        Lease {
            inner: self.inner.clone(),
            key: std::mem::take(&mut self.key),
            job: self.job.take(),
        }
    }

    fn signals(&self, next: Option<JobControl>) {
        if let Some(control) = lock(&self.inner.operations).get_mut(&self.key) {
            *control = next.map(|next| (Uuid::new_v4(), next));
        }
    }

    /// Lock the job, named by this lease, under `jobs`; a new job's run does
    /// once its folder exists. Unless `strict`, a lock that cannot be opened
    /// (a read-only folder, a filesystem without locks) leaves the job to
    /// this app's lease alone; deletion is strict, so it never takes a job it
    /// could not lock.
    fn hold(&mut self, jobs: &Path, strict: bool) -> Result<(), Held> {
        match jobs::lock::JobLock::try_take(jobs, &self.key) {
            Ok(Some(job)) => {
                self.job = Some(job);
                Ok(())
            }
            Ok(None) => Err(Held::Elsewhere),
            Err(_) if !strict => Ok(()),
            Err(error) => Err(Held::Failed(detail(error))),
        }
    }

    /// The job is gone: remove its lock file, still holding it.
    fn remove_lock(&mut self) {
        if let Some(job) = self.job.take() {
            job.remove();
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // The lock first: whoever takes the lease next can take the lock too.
        self.job = None;
        // A lease handed over has no key left to release.
        if !self.key.is_empty() {
            lock(&self.inner.operations).remove(&self.key);
            self.inner.released.notify_all();
        }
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
