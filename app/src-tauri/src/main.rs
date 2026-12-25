#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod window;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moru_cli::desktop::ToolSpec;
use moru_core::raster::Candidate;
use moru_desktop::Job;
use moru_desktop::ScopePreview;
use moru_desktop::ToolReply;
use moru_desktop::{
    Account, CatalogEntry, ChatEvent, ChatResult, Environment, ExportResult, FolderPurpose,
    JobDeletion, Publication, ScanSummary, Settings, Shell, Workbench, WorkspaceState,
};
use moru_desktop::{AiConnection, Play, SharedPack, Storage, TakeEvent};
use moru_desktop::{
    ChatGptAccount, ChatGptProfile, ProviderPage, ToolEvent, ToolPick, ToolPickKind, ToolResult,
    ToolStream,
};
use moru_desktop::{ClaudeAccount, CodexAccount, CodexStep};
use moru_desktop::{Connections, PresetChoice, PresetResult, Role};
use moru_desktop::{DropEvent, LauncherId, LauncherList};
use moru_desktop::{
    FinishStep, JobAi, JobFacts, JobScope, JobsEvent, Order, Quote, ReviewPlaces, Sample, SeenPrice,
};
use moru_desktop::{MapCopy, MapPack, MapPicture, SharedMap};
use moru_desktop::{PictureMode, PictureOriginal, PicturePreview, PictureRegion};
use moru_desktop::{UpdateView, Updates};
use moru_translate::Scope;
use moru_translate::TermMessage;
use moru_translate::review::{
    ManualEdit, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow, ReviewTerm, RowId,
};
use tauri::ipc::{Channel, InvokeResponseBody, JavaScriptChannelId};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, State, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use url::Url;
use uuid::Uuid;

struct NativeShell(AppHandle);

impl Shell for NativeShell {
    fn pick_folder(&self, purpose: FolderPurpose, title: &str) -> Result<Option<PathBuf>, String> {
        let mut dialog = self.0.dialog().file().set_title(title);
        if matches!(purpose, FolderPurpose::Map | FolderPurpose::MapCopy)
            && let Some(saves) = saves(&self.0)
        {
            dialog = dialog.set_directory(saves);
        }
        dialog
            .blocking_pick_folder()
            .map(|path| path.into_path().map_err(|error| error.to_string()))
            .transpose()
    }

    fn pick_tool_path(&self, kind: ToolPickKind, title: &str) -> Result<Option<PathBuf>, String> {
        let dialog = self.0.dialog().file().set_title(title);
        let picked = match kind {
            ToolPickKind::File => dialog.blocking_pick_file(),
            ToolPickKind::Zip => dialog
                .add_filter("ZIP", &["zip", "mrpack"])
                .blocking_pick_file(),
            ToolPickKind::Folder | ToolPickKind::OutputFolder => dialog.blocking_pick_folder(),
            ToolPickKind::SaveFile => dialog.blocking_save_file(),
        };
        picked
            .map(|p| p.into_path().map_err(|e| e.to_string()))
            .transpose()
    }

    fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
        let window = self
            .0
            .get_webview_window("main")
            .ok_or("The workbench window is closed.")?;
        Ok(self
            .0
            .dialog()
            .message(message)
            .title(title)
            .parent(&window)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show())
    }

    fn open_browser(&self, url: &Url) -> Result<(), String> {
        self.0
            .opener()
            .open_url(url.as_str(), None::<&str>)
            .map_err(|error| error.to_string())
    }

    fn notify(&self, title: &str, body: &str, job: &str) {
        if window::watched(&self.0) {
            return;
        }
        if let Err(error) = self
            .0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .extra("job", job)
            .show()
        {
            moru_core::warn!("a notification was not shown: {error}");
        }
    }

    #[cfg(windows)]
    fn open_directory(&self, path: &Path) -> Result<(), String> {
        // Open the directory itself, not a selection in its parent. Resolve
        // Explorer from machine configuration, never PATH, cwd or a user env var.
        let root = windows_registry::LOCAL_MACHINE
            .open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .and_then(|key| key.get_string("SystemRoot"))
            .map(PathBuf::from)
            .map_err(|error| error.to_string())?;
        if !root.is_absolute() || !path.is_absolute() {
            return Err("Expected an absolute folder path.".into());
        }
        std::process::Command::new(root.join("explorer.exe"))
            .arg(dunce::simplified(path))
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(windows))]
    fn open_directory(&self, path: &Path) -> Result<(), String> {
        let path = dunce::simplified(path)
            .to_str()
            .ok_or("The folder name must be Unicode.")?;
        #[cfg(target_os = "macos")]
        let application = Some("Finder");
        #[cfg(not(target_os = "macos"))]
        let application = None::<&str>;
        self.0
            .opener()
            .open_path(path, application)
            .map_err(|error| error.to_string())
    }
}

/// The vanilla launcher's world folder, where most people keep their maps.
fn saves(app: &AppHandle) -> Option<PathBuf> {
    let paths = app.path();
    let game = if cfg!(target_os = "linux") {
        paths.home_dir().ok()?.join(".minecraft")
    } else if cfg!(target_os = "macos") {
        paths.data_dir().ok()?.join("minecraft")
    } else {
        paths.data_dir().ok()?.join(".minecraft")
    };
    Some(game.join("saves")).filter(|saves| saves.is_dir())
}

struct DesktopState(Result<Workbench, String>);

impl DesktopState {
    fn ready(&self) -> Result<&Workbench, String> {
        self.0.as_ref().map_err(Clone::clone)
    }
}

macro_rules! commands {
    ($( $name:ident($($arg:ident : $ty:ty),*) -> $result:ty; )+) => {$ (
        #[tauri::command]
        async fn $name(backend: State<'_, DesktopState>, $($arg: $ty),*) -> Result<$result, String> {
            backend.ready()?.$name($($arg),*).await
        }
    )+};
}

commands! {
    workspace_state() -> WorkspaceState;
    choose_folder() -> Option<String>;
    choose_example() -> String;
    list_launchers() -> LauncherList;
    choose_launcher_root(launcher: LauncherId, reset: bool) -> LauncherList;
    select_launcher_instance(id: String) -> String;
    picture_list() -> Arc<Vec<Candidate>>;
    picture_open(path:String) -> PictureOriginal;
    picture_analyze(id:Uuid,model:String,source:String,target:String) -> Vec<PictureRegion>;
    picture_preview(id:Uuid,regions:Vec<PictureRegion>,mode:PictureMode,model:String,target:String,overlay:Option<String>) -> PicturePreview;
    picture_save(id:Uuid,token:Uuid) -> Option<String>;
    choose_map(zip:bool) -> Option<String>;
    choose_map_pack(zip:bool) -> Option<moru_core::world::MapPack>;
    choose_dropped_map_pack(token: Uuid) -> Option<moru_core::world::MapPack>;
    clear_map_pack() -> ();
    open_dropped(token: Uuid) -> String;
    export_map(id:String,zip:bool) -> Option<MapCopy>;
    export_map_pack(id:String) -> Option<MapPack>;
    map_picture(id:String,picture:String) -> MapPicture;
    patch_settings(patch: serde_json::Map<String, serde_json::Value>) -> Settings;
    set_provider_key(provider: String, key: String) -> ();
    set_custom_server(url: String, key: Option<String>) -> Settings;
    chatgpt_account() -> ChatGptAccount;
    chatgpt_profiles() -> Vec<ChatGptProfile>;
    chatgpt_login(attempt_id:Uuid,profile:Option<String>,new_account:Option<bool>) -> ChatGptAccount;
    chatgpt_cancel(attempt_id:Uuid) -> ChatGptAccount;
    chatgpt_logout() -> ChatGptAccount;
    codex_account() -> CodexAccount;
    codex_cancel(attempt_id:Uuid) -> CodexAccount;
    codex_logout() -> CodexAccount;
    claude_account() -> ClaudeAccount;
    claude_cancel(attempt_id:Uuid) -> ClaudeAccount;
    claude_choose(reset:bool) -> ClaudeAccount;
    open_provider_page(page:ProviderPage) -> ();
    toolbox_pick(id:String,field:String,as_folder:Option<bool>) -> Option<ToolPick>;
    toolbox_save(run_id:String,stream:ToolStream) -> Option<String>;
    open_tool_report_folder(report_id:String,stream:ToolStream) -> ();
    model_catalog(provider: String, query: String) -> Vec<CatalogEntry>;
    selected_instance() -> Option<moru_desktop::InstanceMetadata>;
    pack_language() -> Option<String>;
    model_facts(ids:Vec<String>) -> Vec<CatalogEntry>;
    model_connections() -> Connections;
    apply_model_preset(preset: PresetChoice, roles: Option<Vec<Role>>) -> PresetResult;
    save_model_preset(name: String) -> Settings;
    delete_model_preset(name: String) -> Settings;
    review_rows(id: String, filter: ReviewFilter) -> Vec<ReviewRow>;
    review_replace(id: String, filter: ReviewFilter, find: String, replacement: String, rows: Option<Vec<RowId>>) -> ReviewPreview;
    review_edit(id: String, edits: Vec<ManualEdit>) -> ReviewPreview;
    review_commit(id: String, preview: ReviewPreview, rows: Vec<RowId>) -> ReviewBatch;
    review_batches(id: String) -> Vec<ReviewBatch>;
    job_term_messages(id: String) -> Vec<TermMessage>;
    term_candidates(id: String, terms: Vec<String>) -> Vec<moru_desktop::TermCandidates>;
    send_term_proposals() -> Vec<moru_desktop::ProposalUpdate>;
    review_undo(id: String, batch: u64) -> ReviewBatch;
    review_terms(id:String,query:String) -> Vec<ReviewTerm>;
    review_term_replace(id:String,term:ReviewTerm,find:String,rows:Option<Vec<RowId>>) -> ReviewPreview;
    export_job(id: String, options: Option<moru_runtime::ManualExportOptions>) -> Option<ExportResult>;
    export_manifest(id: String) -> Option<ExportResult>;
    refresh_export(id: String) -> Option<ExportResult>;
    open_export_folder(id:String) -> ();
    apply_state(id:String) -> moru_desktop::ApplyState;
    apply_to_instance(id:String,game_closed:bool,language:bool) -> moru_desktop::ApplyOutcome;
    undo_apply(id:String,game_closed:bool) -> moru_desktop::UndoOutcome;
    open_instance_folder(id:Option<String>) -> ();
    rename_job(id:String,name:String) -> Job;
    delete_jobs(ids:Vec<String>) -> JobDeletion;
    save_job_log(id:String) -> bool;
    await_mod_share(id: String) -> Option<Publication>;
    login_web(attempt_id:String) -> Option<Account>;
    cancel_web_login(attempt_id:String) -> ();
    logout_web() -> ();
    join_community() -> ();
    open_pack(id: String) -> ();
    existing_translation(folder: String, target: String) -> Option<moru_desktop::ExistingTranslation>;
    open_existing(pack_id: String, url: String) -> ();
    previous_translation(folder: String, source: String, target: String) -> Option<ScopePreview>;
    chat_reply(call: Uuid, reply: ToolReply) -> ();
    chat_cancel(turn: Uuid) -> ();
    scope_preview(source: String, target: String, scope: Scope, shared: Option<String>) -> ScopePreview;
    job_scope(id: String) -> JobScope;
    set_job_scope(id: String, scope: Scope) -> Job;
    set_auto_resume(id: String, on: Option<bool>) -> Job;
    start_job(source: String, target: String, order: Order) -> Job;
    resume_job(id: String, order: Order) -> Job;
    review_job(id: String, order: Order) -> Job;
    job_quote(id: String, scope: Option<Scope>, review: bool) -> Quote;
    job_ais(id: String) -> Vec<JobAi>;
    review_places(id: String, files: Vec<String>) -> ReviewPlaces;
    job_facts(id: String) -> JobFacts;
    job_samples(id: String) -> Vec<Sample>;
    retranslate_quote(id: String, rows: Vec<RowId>) -> Quote;
    take_step(id: String, step: FinishStep, game_closed: bool) -> Job;
    relocate_job(id: String) -> Option<Job>;
    shared_map(source: String, target: String) -> Option<SharedMap>;
    take_map(id: String, url: String, source: String, target: String) -> Job;
    ai_connections() -> Vec<AiConnection>;
    use_ai(provider: String) -> Settings;
    play_options(id: String) -> Option<Play>;
    play(id: String) -> ();
    storage() -> Storage;
    clear_cache() -> Storage;
    open_data_folder() -> ();
    open_logs() -> ();
}

/// Tells the window what is dragged over it.
#[tauri::command]
fn watch_drops(
    backend: State<'_, DesktopState>,
    on_event: Channel<DropEvent>,
) -> Result<(), String> {
    backend.ready()?.watch_drops(move |event| {
        let _ = on_event.send(event);
    });
    Ok(())
}

/// Tells the window about every job until another window asks.
#[tauri::command]
async fn watch_jobs(backend: State<'_, DesktopState>, on_event: Channel) -> Result<(), String> {
    backend
        .ready()?
        .watch_jobs(move |event: JobsEvent<'_>| send_json(&on_event, &event))
        .await
}

#[tauri::command]
async fn scan_selected(
    backend: State<'_, DesktopState>,
    webview: tauri::Webview,
    source: String,
    target: String,
    on_event: Option<JavaScriptChannelId>,
) -> Result<ScanSummary, String> {
    backend
        .ready()?
        .scan_selected(source, target, listener(webview, on_event))
        .await
}

#[tauri::command]
fn cancel_scan(backend: State<'_, DesktopState>) -> Result<(), String> {
    backend.ready()?.cancel_scan();
    Ok(())
}

#[tauri::command]
async fn shared_packs(
    backend: State<'_, DesktopState>,
    target: String,
    on_event: Channel<SharedPack>,
) -> Result<(), String> {
    backend
        .ready()?
        .shared_packs(target, move |pack| {
            let _ = on_event.send(pack);
        })
        .await
}

#[tauri::command]
async fn take_existing(
    backend: State<'_, DesktopState>,
    pack_id: String,
    source: String,
    target: String,
    on_event: Channel<TakeEvent>,
) -> Result<Job, String> {
    backend
        .ready()?
        .take_existing(pack_id, source, target, move |event| {
            let _ = on_event.send(event);
        })
        .await
}

#[tauri::command]
async fn codex_login(
    backend: State<'_, DesktopState>,
    attempt_id: Uuid,
    device: Option<bool>,
    on_event: Channel<CodexStep>,
) -> Result<CodexAccount, String> {
    backend
        .ready()?
        .codex_login(attempt_id, device, move |step| {
            let _ = on_event.send(step);
        })
        .await
}

#[tauri::command]
async fn claude_login(
    backend: State<'_, DesktopState>,
    webview: tauri::Webview,
    attempt_id: Uuid,
    on_event: Option<JavaScriptChannelId>,
) -> Result<ClaudeAccount, String> {
    backend
        .ready()?
        .claude_login(attempt_id, listener(webview, on_event))
        .await
}

#[tauri::command]
fn toolbox_catalog(backend: State<'_, DesktopState>) -> Result<&'static [ToolSpec], String> {
    Ok(backend.ready()?.toolbox_catalog())
}
#[tauri::command]
fn toolbox_cancel(backend: State<'_, DesktopState>, run_id: String) -> Result<(), String> {
    backend.ready()?.toolbox_cancel(run_id)
}
#[tauri::command]
async fn toolbox_run(
    backend: State<'_, DesktopState>,
    run_id: String,
    id: String,
    values: serde_json::Map<String, serde_json::Value>,
    stdin: Option<String>,
    on_event: Channel<ToolEvent>,
) -> Result<ToolResult, String> {
    backend
        .ready()?
        .toolbox_run(run_id, id, values, stdin, move |event| {
            let _ = on_event.send(event);
        })
        .await
}

fn send_json(channel: &Channel, event: &impl serde::Serialize) {
    if let Ok(body) = serde_json::to_string(event) {
        // The window may close; don't discard an already paid batch or its checkpoint.
        let _ = channel.send(InvokeResponseBody::Json(body));
    }
}

/// Events reach a caller that listens; one without a listener gets the result only.
fn listener<T: serde::Serialize>(
    webview: tauri::Webview,
    on_event: Option<JavaScriptChannelId>,
) -> impl Fn(T) + Send + Sync {
    let channel: Option<Channel> = on_event.map(|id| id.channel_on(webview));
    move |event| {
        if let Some(channel) = &channel
            && let Ok(body) = serde_json::to_string(&event)
        {
            let _ = channel.send(InvokeResponseBody::Json(body));
        }
    }
}

#[tauri::command]
async fn review_retranslate(
    backend: State<'_, DesktopState>,
    webview: tauri::Webview,
    id: String,
    rows: Vec<RowId>,
    price: SeenPrice,
    on_event: Option<JavaScriptChannelId>,
) -> Result<ReviewPreview, String> {
    backend
        .ready()?
        .review_retranslate(id, rows, price, listener(webview, on_event))
        .await
}

#[tauri::command]
fn pause_job(backend: State<'_, DesktopState>, id: String) -> Result<(), String> {
    backend.ready()?.pause_job(&id)
}

#[tauri::command]
fn cancel_job(backend: State<'_, DesktopState>, id: String) -> Result<(), String> {
    backend.ready()?.cancel_job(&id)
}

#[tauri::command]
fn set_job_concurrency(
    backend: State<'_, DesktopState>,
    id: String,
    limit: usize,
) -> Result<(), String> {
    backend.ready()?.set_job_concurrency(&id, limit)
}

#[tauri::command]
async fn chat(
    backend: State<'_, DesktopState>,
    text: String,
    id: Option<String>,
    state: Option<serde_json::Value>,
    turn: Option<Uuid>,
    on_event: Channel<ChatEvent>,
) -> Result<ChatResult, String> {
    backend
        .ready()?
        .chat(text, id, state, turn, move |event| {
            let _ = on_event.send(event);
        })
        .await
}

#[tauri::command]
fn update_watch(updates: State<'_, Updates>, on_event: Channel<UpdateView>) -> Option<UpdateView> {
    updates.watch(on_event)
}

#[tauri::command]
async fn update_install(updates: State<'_, Updates>) -> Result<UpdateView, String> {
    updates.install().await
}

fn bundled_url(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            (url.scheme(), url.host_str()),
            ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
        )
}

fn main() -> std::process::ExitCode {
    if let Some(code) = moru_desktop::worker_entrypoint() {
        return code;
    }
    let context = tauri::generate_context!();
    // Only a release build carries the updater's key and feed.
    let updates = moru_desktop::updates_configured(&context.config().plugins.0);
    let mut builder = tauri::Builder::default()
        // The first of all: a second moru ends here and shows the first one.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            window::bring_back(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());
    if updates {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .setup(move |app| {
            let preview = cfg!(feature = "preview");
            let expected_id = if preview {
                moru_desktop::PREVIEW_APP_ID
            } else {
                moru_desktop::APP_ID
            };
            if app.config().identifier != expected_id {
                return Err(
                    io::Error::other("Desktop feature and bundle identity do not match").into(),
                );
            }
            let backend = (|| {
                let data = app
                    .path()
                    .app_local_data_dir()
                    .map_err(|error| error.to_string())?;
                let example = if moru_desktop::bundled() {
                    app.path()
                        .resource_dir()
                        .map_err(|error| error.to_string())?
                        .join("tutorial")
                } else {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../resources/tutorial")
                };
                let shell = Arc::new(NativeShell(app.handle().clone()));
                Workbench::new(data, Environment::Native { example }, shell)
            })();
            let workbench = backend.as_ref().ok().cloned();
            if let Some(workbench) = workbench.clone() {
                workbench.keep_log();
                // Jobs go on by themselves from here, whatever the window does.
                tauri::async_runtime::spawn(workbench.keep_going());
            }
            app.manage(DesktopState(backend));
            let handle = app.handle().clone();
            let listening = app.notification().on_action(move |action| {
                window::bring_back(&handle);
                let told = action.notification();
                let job = told.and_then(|told| told.extra().get("job")?.as_str());
                if let (Some(job), Ok(workbench)) = (job, handle.state::<DesktopState>().ready()) {
                    workbench.open_in_window(job);
                }
            });
            if let Err(error) = listening {
                moru_core::warn!("a click on a notification will open nothing: {error}");
            }
            app.manage(if updates {
                Updates::start(app.handle(), workbench)
            } else {
                Updates::off()
            });

            let config = app
                .config()
                .app
                .windows
                .first()
                .ok_or_else(|| io::Error::other("Missing workbench window configuration"))?;
            let dev = (!moru_desktop::bundled())
                .then(|| Url::parse("http://127.0.0.1:5190").expect("fixed dev origin"));
            let builder = WebviewWindowBuilder::from_config(app, config)?;
            #[cfg(target_os = "windows")]
            let builder = builder.decorations(false);
            builder
                .title(if preview { "moru Preview" } else { "moru" })
                .on_navigation(move |url| {
                    bundled_url(url)
                        || dev
                            .as_ref()
                            .is_some_and(|origin| url.origin() == origin.origin())
                })
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .on_page_load(|window, page| {
                    if matches!(page.event(), PageLoadEvent::Finished) {
                        let _ = window.show();
                    }
                })
                .build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let Ok(workbench) = window.state::<DesktopState>().ready() {
                window::on_event(window, event, workbench);
            }
        })
        .invoke_handler(tauri::generate_handler![
            workspace_state,
            choose_folder,
            choose_example,
            list_launchers,
            choose_launcher_root,
            select_launcher_instance,
            scan_selected,
            patch_settings,
            set_provider_key,
            set_custom_server,
            chatgpt_account,
            chatgpt_profiles,
            chatgpt_login,
            chatgpt_cancel,
            chatgpt_logout,
            codex_account,
            codex_login,
            codex_cancel,
            codex_logout,
            claude_account,
            claude_login,
            claude_cancel,
            claude_choose,
            open_provider_page,
            toolbox_catalog,
            toolbox_pick,
            toolbox_run,
            toolbox_cancel,
            toolbox_save,
            open_tool_report_folder,
            picture_list,
            picture_open,
            picture_analyze,
            picture_preview,
            picture_save,
            choose_map,
            choose_map_pack,
            choose_dropped_map_pack,
            clear_map_pack,
            open_dropped,
            export_map,
            export_map_pack,
            map_picture,
            model_catalog,
            selected_instance,
            pack_language,
            model_facts,
            model_connections,
            apply_model_preset,
            save_model_preset,
            delete_model_preset,
            start_job,
            resume_job,
            pause_job,
            cancel_job,
            set_job_concurrency,
            review_rows,
            review_replace,
            review_edit,
            review_retranslate,
            review_commit,
            review_batches,
            job_term_messages,
            term_candidates,
            send_term_proposals,
            review_undo,
            review_terms,
            review_term_replace,
            export_job,
            export_manifest,
            refresh_export,
            open_export_folder,
            apply_state,
            apply_to_instance,
            undo_apply,
            open_instance_folder,
            rename_job,
            delete_jobs,
            save_job_log,
            await_mod_share,
            login_web,
            cancel_web_login,
            logout_web,
            join_community,
            open_pack,
            existing_translation,
            open_existing,
            previous_translation,
            chat,
            chat_reply,
            chat_cancel,
            update_watch,
            update_install,
            scope_preview,
            job_scope,
            set_job_scope,
            set_auto_resume,
            cancel_scan,
            shared_packs,
            take_existing,
            review_job,
            job_quote,
            job_ais,
            review_places,
            job_facts,
            job_samples,
            retranslate_quote,
            take_step,
            relocate_job,
            shared_map,
            take_map,
            ai_connections,
            use_ai,
            play_options,
            play,
            storage,
            clear_cache,
            open_data_folder,
            open_logs,
            watch_jobs,
            watch_drops,
        ])
        .build(context)
        .expect("starting the moru desktop window")
        .run(|_app, event| match event {
            // Its answers have nowhere to go any more.
            tauri::RunEvent::Exit => moru_llm::claude_code::stop_all(),
            // The Dock icon stays while the window is closed.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => window::bring_back(_app),
            _ => {}
        });
    std::process::ExitCode::SUCCESS
}
