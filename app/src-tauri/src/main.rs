#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use moru_core::raster::Candidate;
use moru_desktop::{
    Account, CatalogEntry, ChatEvent, ChatResult, Environment, ExportResult, FolderPurpose,
    JobEvent, JobResult, Publication, ScanSummary, Settings, Shell, Workbench, WorkspaceState,
};
use moru_desktop::{
    PictureMode, PictureOriginal, PicturePreview, PictureRegion, WorldChange, WorldProposal,
    WorldScan,
};
use moru_translate::review::{
    ManualEdit, ReviewBatch, ReviewFilter, ReviewPreview, ReviewRow, RowId,
};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, State, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;
use url::Url;
use uuid::Uuid;

struct NativeShell(AppHandle);

impl Shell for NativeShell {
    fn pick_folder(&self, purpose: FolderPurpose) -> Result<Option<PathBuf>, String> {
        let title = match purpose {
            FolderPurpose::Modpack => "모드팩 폴더 선택",
            FolderPurpose::World => "복사해 번역할 Minecraft 월드 선택",
            FolderPurpose::Export => "내보낼 폴더 선택",
        };
        self.0
            .dialog()
            .file()
            .set_title(title)
            .blocking_pick_folder()
            .map(|path| path.into_path().map_err(|error| error.to_string()))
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
    scan_selected(source: String, target: String) -> ScanSummary;
    picture_list() -> Arc<Vec<Candidate>>;
    picture_open(path:String) -> PictureOriginal;
    picture_analyze(id:Uuid,model:String,source:String,target:String) -> Vec<PictureRegion>;
    picture_preview(id:Uuid,regions:Vec<PictureRegion>,mode:PictureMode,model:String,target:String,overlay:Option<String>) -> PicturePreview;
    picture_save(id:Uuid,token:Uuid) -> Option<String>;
    world_scan() -> Option<Arc<WorldScan>>;
    world_translate(digest:String,source:String,target:String,model:String) -> WorldProposal;
    world_copy(digest:String,changes:Vec<WorldChange>) -> Option<String>;
    save_settings(settings: Settings) -> Settings;
    set_provider_key(provider: String, key: String) -> ();
    model_catalog(provider: String, query: String) -> Vec<CatalogEntry>;
    review_rows(id: String, filter: ReviewFilter) -> Vec<ReviewRow>;
    review_replace(id: String, filter: ReviewFilter, find: String, replacement: String) -> ReviewPreview;
    review_edit(id: String, edits: Vec<ManualEdit>) -> ReviewPreview;
    review_retranslate(id: String, rows: Vec<RowId>) -> ReviewPreview;
    review_commit(id: String, preview: ReviewPreview, rows: Vec<RowId>) -> ReviewBatch;
    review_batches(id: String) -> Vec<ReviewBatch>;
    review_undo(id: String, batch: u64) -> ReviewBatch;
    export_job(id: String) -> Option<ExportResult>;
    publish_job(id: String) -> Publication;
    login_web() -> Account;
    logout_web() -> ();
    join_community() -> ();
    open_pack(id: String) -> ();
}

#[tauri::command]
async fn start_job(
    backend: State<'_, DesktopState>,
    source: String,
    target: String,
    allow_upload: Option<bool>,
    on_event: Channel,
) -> Result<JobResult, String> {
    backend
        .ready()?
        .start_job(source, target, allow_upload.unwrap_or(false), &|event| {
            send_job(&on_event, &event)
        })
        .await
}

#[tauri::command]
async fn resume_job(
    backend: State<'_, DesktopState>,
    id: String,
    allow_upload: Option<bool>,
    on_event: Channel,
) -> Result<JobResult, String> {
    backend
        .ready()?
        .resume_job(id, allow_upload.unwrap_or(false), &|event| {
            send_job(&on_event, &event)
        })
        .await
}

fn send_job(channel: &Channel, event: &JobEvent<'_>) {
    if let Ok(body) = serde_json::to_string(event) {
        // The window may close; don't discard an already paid batch or its checkpoint.
        let _ = channel.send(InvokeResponseBody::Json(body));
    }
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
async fn chat(
    backend: State<'_, DesktopState>,
    text: String,
    id: Option<String>,
    on_event: Channel<ChatEvent>,
) -> Result<ChatResult, String> {
    backend
        .ready()?
        .chat(text, id, move |event| {
            let _ = on_event.send(event);
        })
        .await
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

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let preview = cfg!(feature = "preview");
            let expected_id = if preview {
                "gg.moru.desktop.preview"
            } else {
                "gg.moru.desktop"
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
                let example = if cfg!(feature = "custom-protocol") {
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
            app.manage(DesktopState(backend));

            let config = app
                .config()
                .app
                .windows
                .first()
                .ok_or_else(|| io::Error::other("Missing workbench window configuration"))?;
            let dev = (!cfg!(feature = "custom-protocol"))
                .then(|| Url::parse("http://127.0.0.1:5190").expect("fixed dev origin"));
            WebviewWindowBuilder::from_config(app, config)?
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
        .invoke_handler(tauri::generate_handler![
            workspace_state,
            choose_folder,
            choose_example,
            scan_selected,
            save_settings,
            set_provider_key,
            picture_list,
            picture_open,
            picture_analyze,
            picture_preview,
            picture_save,
            world_scan,
            world_translate,
            world_copy,
            model_catalog,
            start_job,
            resume_job,
            pause_job,
            cancel_job,
            review_rows,
            review_replace,
            review_edit,
            review_retranslate,
            review_commit,
            review_batches,
            review_undo,
            export_job,
            publish_job,
            login_web,
            logout_web,
            join_community,
            open_pack,
            chat,
        ])
        .run(tauri::generate_context!())
        .expect("starting the moru desktop window");
}
