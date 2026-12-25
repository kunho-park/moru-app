//! One framed JSON request per stdin line. Results and ordered events go to stdout.
//! The packaged app never exposes this transport.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moru_desktop::LauncherId;
use moru_desktop::ToolReply;
use moru_desktop::{Environment, FolderPurpose, Shell, Workbench, loopback_origin};
use moru_desktop::{FinishStep, Order, SeenPrice};
use moru_desktop::{PictureMode, PictureRegion};
use moru_desktop::{PresetChoice, Role};
use moru_desktop::{ProviderPage, ToolPickKind, ToolStream};
use moru_translate::Scope;
use moru_translate::review::{ManualEdit, ReviewFilter, ReviewPreview, ReviewTerm, RowId};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use url::Url;
use uuid::Uuid;

const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
const MAX_REQUESTS: usize = 16;

struct FixtureShell {
    fixture: PathBuf,
    exports: PathBuf,
    web_origin: Option<Url>,
    interactive: bool,
    tool_files: std::sync::Mutex<std::collections::VecDeque<PathBuf>>,
}

impl Shell for FixtureShell {
    fn pick_folder(&self, purpose: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        let path = match purpose {
            FolderPurpose::Modpack | FolderPurpose::Map => &self.fixture,
            FolderPurpose::Export | FolderPurpose::MapCopy | FolderPurpose::MapPack => {
                &self.exports
            }
            FolderPurpose::ResourcePack => {
                let pack = self.fixture.join("resource-pack");
                return Ok(pack.is_dir().then_some(pack));
            }
            FolderPurpose::LauncherRoot(id) => {
                let root = self.fixture.join("launchers/custom").join(id.as_str());
                return Ok(root.is_dir().then_some(root));
            }
        };
        Ok(Some(path.clone()))
    }

    fn pick_tool_path(&self, kind: ToolPickKind, _title: &str) -> Result<Option<PathBuf>, String> {
        Ok(match kind {
            ToolPickKind::Folder => Some(self.fixture.clone()),
            ToolPickKind::OutputFolder => Some(self.exports.clone()),
            ToolPickKind::File | ToolPickKind::Zip => self
                .tool_files
                .lock()
                .map_err(|_| "File chooser is unavailable.")?
                .pop_front(),
            ToolPickKind::SaveFile => Some(self.exports.join(format!("output-{}", Uuid::new_v4()))),
        })
    }

    fn confirm(&self, title: &str, message: &str) -> Result<bool, String> {
        if !self.interactive {
            // This mode cannot use cloud models, read host credentials or
            // open a browser; the operator preauthorizes the selected local services.
            return Ok(true);
        }
        #[cfg(windows)]
        const TTY: &str = "CONIN$";
        #[cfg(not(windows))]
        const TTY: &str = "/dev/tty";
        let input =
            File::open(TTY).map_err(|_| "Interactive QA requires a controlling terminal.")?;
        {
            let mut stderr = io::stderr().lock();
            write!(
                stderr,
                "\n{title}\n{message}\nApprove this local operation? [y/N] "
            )
            .map_err(display)?;
            stderr.flush().map_err(display)?;
        }
        let mut line = String::new();
        io::BufReader::new(input)
            .read_line(&mut line)
            .map_err(display)?;
        Ok(matches!(line.trim(), "y" | "Y" | "yes" | "YES"))
    }

    fn open_browser(&self, url: &Url) -> Result<(), String> {
        if !self.interactive {
            return Err(
                "Open-browser commands require starting the QA host with --interactive.".into(),
            );
        }
        if !self
            .web_origin
            .as_ref()
            .is_some_and(|origin| url.origin() == origin.origin())
        {
            return Err("The QA host can only open its configured local web site.".into());
        }
        open::that_detached(url.as_str()).map_err(display)
    }
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    request_id: u64,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(
    tag = "command",
    content = "args",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Command {
    WorkspaceState {},
    ChatgptAccount {},
    ChatgptProfiles {},
    ChatgptLogin {
        attempt_id: Uuid,
        profile: Option<String>,
        new_account: Option<bool>,
    },
    ChatgptCancel {
        attempt_id: Uuid,
    },
    ChatgptLogout {},
    CodexAccount {},
    CodexLogin {
        attempt_id: Uuid,
        device: Option<bool>,
    },
    CodexCancel {
        attempt_id: Uuid,
    },
    CodexLogout {},
    ClaudeAccount {},
    ClaudeLogin {
        attempt_id: Uuid,
    },
    ClaudeCancel {
        attempt_id: Uuid,
    },
    ClaudeChoose {
        reset: bool,
    },
    OpenProviderPage {
        page: ProviderPage,
    },
    ToolboxCatalog {},
    ToolboxPick {
        id: String,
        field: String,
        as_folder: Option<bool>,
    },
    ToolboxRun {
        run_id: String,
        id: String,
        values: serde_json::Map<String, serde_json::Value>,
        stdin: Option<String>,
    },
    ToolboxCancel {
        run_id: String,
    },
    ToolboxSave {
        run_id: String,
        stream: ToolStream,
    },
    OpenToolReportFolder {
        report_id: String,
        stream: ToolStream,
    },
    ModelFacts {
        ids: Vec<String>,
    },
    ModelConnections {},
    ApplyModelPreset {
        preset: PresetChoice,
        roles: Option<Vec<Role>>,
    },
    SaveModelPreset {
        name: String,
    },
    DeleteModelPreset {
        name: String,
    },
    ChooseFolder {},
    SelectedInstance {},
    PackLanguage {},
    ChooseExample {},
    ListLaunchers {},
    ChooseLauncherRoot {
        launcher: LauncherId,
        reset: bool,
    },
    SelectLauncherInstance {
        id: String,
    },
    ScanSelected {
        source: String,
        target: String,
    },
    PictureList {},
    PictureOpen {
        path: String,
    },
    PictureAnalyze {
        id: Uuid,
        model: String,
        source: String,
        target: String,
    },
    PicturePreview {
        id: Uuid,
        regions: Vec<PictureRegion>,
        mode: PictureMode,
        model: String,
        target: String,
        overlay: Option<String>,
    },
    PictureSave {
        id: Uuid,
        token: Uuid,
    },
    ChooseMap {
        zip: bool,
    },
    ChooseMapPack {
        zip: bool,
    },
    ChooseDroppedMapPack {
        token: Uuid,
    },
    ClearMapPack {},
    OpenDropped {
        token: Uuid,
    },
    ExportMap {
        id: String,
        zip: bool,
    },
    ExportMapPack {
        id: String,
    },
    MapPicture {
        id: String,
        picture: String,
    },
    PatchSettings {
        patch: serde_json::Map<String, serde_json::Value>,
    },
    SetProviderKey {
        provider: String,
        key: String,
    },
    SetCustomServer {
        url: String,
        #[serde(default)]
        key: Option<String>,
    },
    ModelCatalog {
        provider: String,
        query: String,
    },
    StartJob {
        source: String,
        target: String,
        order: Order,
    },
    ScopePreview {
        source: String,
        target: String,
        scope: Scope,
        #[serde(default)]
        shared: Option<String>,
    },
    JobScope {
        id: String,
    },
    SetJobScope {
        id: String,
        scope: Scope,
    },
    SetAutoResume {
        id: String,
        on: Option<bool>,
    },
    CancelScan {},
    SharedPacks {
        target: String,
    },
    TakeExisting {
        pack_id: String,
        source: String,
        target: String,
    },
    AiConnections {},
    UseAi {
        provider: String,
    },
    PlayOptions {
        id: String,
    },
    Play {
        id: String,
    },
    RelocateJob {
        id: String,
    },
    SharedMap {
        source: String,
        target: String,
    },
    TakeMap {
        id: String,
        url: String,
        source: String,
        target: String,
    },
    Storage {},
    ClearCache {},
    OpenDataFolder {},
    OpenLogs {},
    WatchJobs {},
    WatchDrops {},
    ResumeJob {
        id: String,
        order: Order,
    },
    ReviewJob {
        id: String,
        order: Order,
    },
    JobQuote {
        id: String,
        scope: Option<Scope>,
        #[serde(default)]
        review: bool,
    },
    JobAis {
        id: String,
    },
    ReviewPlaces {
        id: String,
        files: Vec<String>,
    },
    JobFacts {
        id: String,
    },
    JobSamples {
        id: String,
    },
    TakeStep {
        id: String,
        step: FinishStep,
        #[serde(default)]
        game_closed: bool,
    },
    PauseJob {
        id: String,
    },
    CancelJob {
        id: String,
    },
    SetJobConcurrency {
        id: String,
        limit: usize,
    },
    ReviewRows {
        id: String,
        filter: ReviewFilter,
    },
    ReviewReplace {
        id: String,
        filter: ReviewFilter,
        find: String,
        replacement: String,
        rows: Option<Vec<RowId>>,
    },
    ReviewEdit {
        id: String,
        edits: Vec<ManualEdit>,
    },
    RetranslateQuote {
        id: String,
        rows: Vec<RowId>,
    },
    ReviewRetranslate {
        id: String,
        rows: Vec<RowId>,
        price: SeenPrice,
    },
    ReviewCommit {
        id: String,
        preview: ReviewPreview,
        rows: Vec<RowId>,
    },
    ReviewBatches {
        id: String,
    },
    JobTermMessages {
        id: String,
    },
    TermCandidates {
        id: String,
        terms: Vec<String>,
    },
    SendTermProposals {},
    ReviewUndo {
        id: String,
        batch: u64,
    },
    ReviewTerms {
        id: String,
        query: String,
    },
    ReviewTermReplace {
        id: String,
        term: ReviewTerm,
        find: String,
        rows: Option<Vec<RowId>>,
    },
    ExportJob {
        id: String,
        options: Option<moru_runtime::ManualExportOptions>,
    },
    ExportManifest {
        id: String,
    },
    RefreshExport {
        id: String,
    },
    OpenExportFolder {
        id: String,
    },
    ApplyState {
        id: String,
    },
    ApplyToInstance {
        id: String,
        #[serde(default)]
        game_closed: bool,
        #[serde(default)]
        language: bool,
    },
    UndoApply {
        id: String,
        #[serde(default)]
        game_closed: bool,
    },
    OpenInstanceFolder {
        id: Option<String>,
    },
    RenameJob {
        id: String,
        name: String,
    },
    DeleteJobs {
        ids: Vec<String>,
    },
    SaveJobLog {
        id: String,
    },
    AwaitModShare {
        id: String,
    },
    LoginWeb {
        attempt_id: String,
    },
    CancelWebLogin {
        attempt_id: String,
    },
    LogoutWeb {},
    JoinCommunity {},
    OpenPack {
        id: String,
    },
    ExistingTranslation {
        folder: String,
        target: String,
    },
    OpenExisting {
        pack_id: String,
        url: String,
    },
    PreviousTranslation {
        folder: String,
        source: String,
        target: String,
    },
    Chat {
        text: String,
        id: Option<String>,
        state: Option<serde_json::Value>,
        turn: Option<Uuid>,
    },
    ChatReply {
        call: Uuid,
        reply: ToolReply,
    },
    ChatCancel {
        turn: Uuid,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Payload<T> {
    Event { event: T },
    Result { result: T },
    Error { error: String },
}

#[derive(Serialize)]
struct Record<T> {
    request_id: u64,
    #[serde(flatten)]
    payload: Payload<T>,
}

#[derive(Clone)]
struct Reply {
    request_id: u64,
    out: mpsc::UnboundedSender<Vec<u8>>,
}

impl Reply {
    fn send<T: Serialize>(&self, payload: Payload<T>) {
        let record = Record {
            request_id: self.request_id,
            payload,
        };
        match serde_json::to_vec(&record) {
            Ok(mut line) => {
                line.push(b'\n');
                let _ = self.out.send(line);
            }
            Err(error) => {
                if let Ok(mut line) = serde_json::to_vec(&Record {
                    request_id: self.request_id,
                    payload: Payload::<()>::Error {
                        error: display(error),
                    },
                }) {
                    line.push(b'\n');
                    let _ = self.out.send(line);
                }
            }
        }
    }

    fn event<T: Serialize>(&self, event: T) {
        self.send(Payload::Event { event });
    }

    fn finish<T: Serialize>(&self, result: Result<T, String>) {
        match result {
            Ok(result) => self.send(Payload::Result { result }),
            Err(error) => self.send(Payload::<()>::Error { error }),
        }
    }
}

async fn dispatch(backend: Workbench, command: Command, reply: Reply) {
    use Command::*;
    match command {
        WorkspaceState {} => reply.finish(backend.workspace_state().await),
        ChatgptAccount {} => reply.finish(backend.chatgpt_account().await),
        ChatgptProfiles {} => reply.finish(backend.chatgpt_profiles().await),
        ChatgptLogin {
            attempt_id,
            profile,
            new_account,
        } => reply.finish(
            backend
                .chatgpt_login(attempt_id, profile, new_account)
                .await,
        ),
        ChatgptCancel { attempt_id } => reply.finish(backend.chatgpt_cancel(attempt_id).await),
        ChatgptLogout {} => reply.finish(backend.chatgpt_logout().await),
        CodexAccount {} => reply.finish(backend.codex_account().await),
        CodexLogin { attempt_id, device } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .codex_login(attempt_id, device, move |step| events.event(step))
                    .await,
            );
        }
        CodexCancel { attempt_id } => reply.finish(backend.codex_cancel(attempt_id).await),
        CodexLogout {} => reply.finish(backend.codex_logout().await),
        ClaudeAccount {} => reply.finish(backend.claude_account().await),
        ClaudeLogin { attempt_id } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .claude_login(attempt_id, move |step| events.event(step))
                    .await,
            );
        }
        ClaudeCancel { attempt_id } => reply.finish(backend.claude_cancel(attempt_id).await),
        ClaudeChoose { reset } => reply.finish(backend.claude_choose(reset).await),
        OpenProviderPage { page } => reply.finish(backend.open_provider_page(page).await),
        ToolboxCatalog {} => reply.finish(Ok(backend.toolbox_catalog())),
        ToolboxPick {
            id,
            field,
            as_folder,
        } => reply.finish(backend.toolbox_pick(id, field, as_folder).await),
        ToolboxRun {
            run_id,
            id,
            values,
            stdin,
        } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .toolbox_run(run_id, id, values, stdin, move |event| events.event(event))
                    .await,
            );
        }
        ToolboxCancel { run_id } => reply.finish(backend.toolbox_cancel(run_id)),
        ToolboxSave { run_id, stream } => reply.finish(backend.toolbox_save(run_id, stream).await),
        ChooseFolder {} => reply.finish(backend.choose_folder().await),
        SelectedInstance {} => reply.finish(backend.selected_instance().await),
        PackLanguage {} => reply.finish(backend.pack_language().await),
        ChooseExample {} => reply.finish(backend.choose_example().await),
        ListLaunchers {} => reply.finish(backend.list_launchers().await),
        ChooseLauncherRoot { launcher, reset } => {
            reply.finish(backend.choose_launcher_root(launcher, reset).await)
        }
        SelectLauncherInstance { id } => reply.finish(backend.select_launcher_instance(id).await),
        ScanSelected { source, target } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .scan_selected(source, target, move |event| events.event(event))
                    .await,
            )
        }
        PictureList {} => reply.finish(backend.picture_list().await),
        PictureOpen { path } => reply.finish(backend.picture_open(path).await),
        PictureAnalyze {
            id,
            model,
            source,
            target,
        } => reply.finish(backend.picture_analyze(id, model, source, target).await),
        PicturePreview {
            id,
            regions,
            mode,
            model,
            target,
            overlay,
        } => reply.finish(
            backend
                .picture_preview(id, regions, mode, model, target, overlay)
                .await,
        ),
        PictureSave { id, token } => reply.finish(backend.picture_save(id, token).await),
        ChooseMap { zip } => reply.finish(backend.choose_map(zip).await),
        ChooseMapPack { zip } => reply.finish(backend.choose_map_pack(zip).await),
        ChooseDroppedMapPack { token } => {
            reply.finish(backend.choose_dropped_map_pack(token).await)
        }
        ClearMapPack {} => reply.finish(backend.clear_map_pack().await),
        OpenDropped { token } => reply.finish(backend.open_dropped(token).await),
        ExportMap { id, zip } => reply.finish(backend.export_map(id, zip).await),
        ExportMapPack { id } => reply.finish(backend.export_map_pack(id).await),
        MapPicture { id, picture } => reply.finish(backend.map_picture(id, picture).await),
        PatchSettings { patch } => reply.finish(backend.patch_settings(patch).await),
        SetProviderKey { provider, key } => {
            reply.finish(backend.set_provider_key(provider, key).await)
        }
        SetCustomServer { url, key } => reply.finish(backend.set_custom_server(url, key).await),
        ModelCatalog { provider, query } => {
            reply.finish(backend.model_catalog(provider, query).await)
        }
        ModelFacts { ids } => reply.finish(backend.model_facts(ids).await),
        ModelConnections {} => reply.finish(backend.model_connections().await),
        ApplyModelPreset { preset, roles } => {
            reply.finish(backend.apply_model_preset(preset, roles).await)
        }
        SaveModelPreset { name } => reply.finish(backend.save_model_preset(name).await),
        DeleteModelPreset { name } => reply.finish(backend.delete_model_preset(name).await),
        OpenToolReportFolder { report_id, stream } => {
            reply.finish(backend.open_tool_report_folder(report_id, stream).await)
        }
        StartJob {
            source,
            target,
            order,
        } => reply.finish(backend.start_job(source, target, order).await),
        ScopePreview {
            source,
            target,
            scope,
            shared,
        } => reply.finish(backend.scope_preview(source, target, scope, shared).await),
        JobScope { id } => reply.finish(backend.job_scope(id).await),
        SetJobScope { id, scope } => reply.finish(backend.set_job_scope(id, scope).await),
        SetAutoResume { id, on } => reply.finish(backend.set_auto_resume(id, on).await),
        CancelScan {} => {
            backend.cancel_scan();
            reply.finish(Ok(()));
        }
        SharedPacks { target } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .shared_packs(target, move |event| events.event(event))
                    .await,
            );
        }
        TakeExisting {
            pack_id,
            source,
            target,
        } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .take_existing(pack_id, source, target, move |event| events.event(event))
                    .await,
            );
        }
        AiConnections {} => reply.finish(backend.ai_connections().await),
        UseAi { provider } => reply.finish(backend.use_ai(provider).await),
        PlayOptions { id } => reply.finish(backend.play_options(id).await),
        Play { id } => reply.finish(backend.play(id).await),
        RelocateJob { id } => reply.finish(backend.relocate_job(id).await),
        SharedMap { source, target } => reply.finish(backend.shared_map(source, target).await),
        TakeMap {
            id,
            url,
            source,
            target,
        } => reply.finish(backend.take_map(id, url, source, target).await),
        Storage {} => reply.finish(backend.storage().await),
        ClearCache {} => reply.finish(backend.clear_cache().await),
        OpenDataFolder {} => reply.finish(backend.open_data_folder().await),
        OpenLogs {} => reply.finish(backend.open_logs().await),
        WatchDrops {} => {
            let events = reply.clone();
            backend.watch_drops(move |event| events.event(event));
            reply.finish(Ok(()));
        }
        WatchJobs {} => {
            let events = reply.clone();
            reply.finish(backend.watch_jobs(move |event| events.event(event)).await);
        }
        ResumeJob { id, order } => reply.finish(backend.resume_job(id, order).await),
        ReviewJob { id, order } => reply.finish(backend.review_job(id, order).await),
        JobQuote { id, scope, review } => reply.finish(backend.job_quote(id, scope, review).await),
        JobAis { id } => reply.finish(backend.job_ais(id).await),
        ReviewPlaces { id, files } => reply.finish(backend.review_places(id, files).await),
        JobFacts { id } => reply.finish(backend.job_facts(id).await),
        JobSamples { id } => reply.finish(backend.job_samples(id).await),
        TakeStep {
            id,
            step,
            game_closed,
        } => reply.finish(backend.take_step(id, step, game_closed).await),
        PauseJob { id } => reply.finish(backend.pause_job(&id)),
        CancelJob { id } => reply.finish(backend.cancel_job(&id)),
        SetJobConcurrency { id, limit } => reply.finish(backend.set_job_concurrency(&id, limit)),
        ReviewRows { id, filter } => reply.finish(backend.review_rows(id, filter).await),
        ReviewReplace {
            id,
            filter,
            find,
            replacement,
            rows,
        } => reply.finish(
            backend
                .review_replace(id, filter, find, replacement, rows)
                .await,
        ),
        ReviewEdit { id, edits } => reply.finish(backend.review_edit(id, edits).await),
        RetranslateQuote { id, rows } => reply.finish(backend.retranslate_quote(id, rows).await),
        ReviewRetranslate { id, rows, price } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .review_retranslate(id, rows, price, move |event| events.event(event))
                    .await,
            )
        }
        ReviewCommit { id, preview, rows } => {
            reply.finish(backend.review_commit(id, preview, rows).await)
        }
        ReviewBatches { id } => reply.finish(backend.review_batches(id).await),
        JobTermMessages { id } => reply.finish(backend.job_term_messages(id).await),
        TermCandidates { id, terms } => reply.finish(backend.term_candidates(id, terms).await),
        SendTermProposals {} => reply.finish(backend.send_term_proposals().await),
        ReviewUndo { id, batch } => reply.finish(backend.review_undo(id, batch).await),
        ReviewTerms { id, query } => reply.finish(backend.review_terms(id, query).await),
        ReviewTermReplace {
            id,
            term,
            find,
            rows,
        } => reply.finish(backend.review_term_replace(id, term, find, rows).await),
        ExportJob { id, options } => reply.finish(backend.export_job(id, options).await),
        ExportManifest { id } => reply.finish(backend.export_manifest(id).await),
        RefreshExport { id } => reply.finish(backend.refresh_export(id).await),
        OpenExportFolder { id } => reply.finish(backend.open_export_folder(id).await),
        ApplyState { id } => reply.finish(backend.apply_state(id).await),
        ApplyToInstance {
            id,
            game_closed,
            language,
        } => reply.finish(backend.apply_to_instance(id, game_closed, language).await),
        UndoApply { id, game_closed } => reply.finish(backend.undo_apply(id, game_closed).await),
        OpenInstanceFolder { id } => reply.finish(backend.open_instance_folder(id).await),
        RenameJob { id, name } => reply.finish(backend.rename_job(id, name).await),
        DeleteJobs { ids } => reply.finish(backend.delete_jobs(ids).await),
        SaveJobLog { id } => reply.finish(backend.save_job_log(id).await),
        AwaitModShare { id } => reply.finish(backend.await_mod_share(id).await),
        LoginWeb { attempt_id } => reply.finish(backend.login_web(attempt_id).await),
        CancelWebLogin { attempt_id } => reply.finish(backend.cancel_web_login(attempt_id).await),
        LogoutWeb {} => reply.finish(backend.logout_web().await),
        JoinCommunity {} => reply.finish(backend.join_community().await),
        OpenPack { id } => reply.finish(backend.open_pack(id).await),
        ExistingTranslation { folder, target } => {
            reply.finish(backend.existing_translation(folder, target).await)
        }
        OpenExisting { pack_id, url } => reply.finish(backend.open_existing(pack_id, url).await),
        PreviousTranslation {
            folder,
            source,
            target,
        } => reply.finish(backend.previous_translation(folder, source, target).await),
        Chat {
            text,
            id,
            state,
            turn,
        } => {
            let events = reply.clone();
            reply.finish(
                backend
                    .chat(text, id, state, turn, move |event| events.event(event))
                    .await,
            );
        }
        ChatReply {
            call,
            reply: answer,
        } => reply.finish(backend.chat_reply(call, answer).await),
        ChatCancel { turn } => reply.finish(backend.chat_cancel(turn).await),
    }
}

struct Options {
    fixture: PathBuf,
    keep: Option<PathBuf>,
    model_origin: Option<Url>,
    web_origin: Option<Url>,
    tool_files: Vec<PathBuf>,
    interactive: bool,
}

fn options() -> Result<Options, String> {
    let usage = "usage: moru-workbench-host <fixture-folder> [--keep <data-folder>] [--model-origin http://127.0.0.1:PORT] [--web-origin http://127.0.0.1:PORT] [--tool-file relative-fixture-file]... [--interactive]";
    let mut args = std::env::args_os().skip(1);
    let fixture = PathBuf::from(args.next().ok_or(usage)?);
    let mut out = Options {
        fixture,
        keep: None,
        model_origin: None,
        web_origin: None,
        tool_files: Vec::new(),
        interactive: false,
    };
    let origin = |arg: Option<OsString>| {
        loopback_origin(arg.as_ref().and_then(|value| value.to_str()).ok_or(usage)?)
    };
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--keep") if out.keep.is_none() => {
                out.keep = Some(PathBuf::from(args.next().ok_or(usage)?))
            }
            Some("--model-origin") if out.model_origin.is_none() => {
                out.model_origin = Some(origin(args.next())?)
            }
            Some("--web-origin") if out.web_origin.is_none() => {
                out.web_origin = Some(origin(args.next())?)
            }
            Some("--tool-file") => {
                let path = PathBuf::from(args.next().ok_or(usage)?);
                if path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
                {
                    return Err("--tool-file must be a relative fixture path.".into());
                }
                out.tool_files.push(path);
            }
            Some("--interactive") if !out.interactive => out.interactive = true,
            _ => return Err(usage.to_owned()),
        }
    }
    Ok(out)
}

/// Copy the operator-owned fixture once before opening the relay. Core scanner
/// symlink support then cannot walk out of the private copy during IPC calls.
fn copy_fixture(root: &Path, target: &Path, remaining: &mut u64) -> Result<(), String> {
    fs::create_dir(target).map_err(display)?;
    for item in fs::read_dir(root).map_err(display)? {
        let item = item.map_err(display)?;
        let src = item.path();
        let metadata = fs::symlink_metadata(&src).map_err(display)?;
        if metadata.file_type().is_symlink() || reparse_point(&metadata) {
            return Err("QA fixtures cannot contain symlinks or reparse points.".into());
        }
        let dst = target.join(item.file_name());
        if metadata.is_dir() {
            copy_fixture(&src, &dst, remaining)?;
        } else if metadata.is_file() {
            use std::io::Read;
            let mut file = File::open(src)
                .map_err(display)?
                .take(remaining.saturating_add(1));
            let mut output = File::create(dst).map_err(display)?;
            let copied = io::copy(&mut file, &mut output).map_err(display)?;
            *remaining = remaining
                .checked_sub(copied)
                .ok_or("QA fixture exceeds 4 GiB.")?;
        } else {
            return Err("QA fixtures may contain only regular files and directories.".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn reparse_point(_: &fs::Metadata) -> bool {
    false
}

async fn run() -> Result<(), String> {
    let opts = options()?;
    let original = opts.fixture.canonicalize().map_err(display)?;
    if !original.is_dir() {
        return Err("The configured QA fixture is not a directory.".into());
    }
    let scratch = tempfile::Builder::new()
        .prefix("moru-workbench-qa-")
        .tempdir()
        .map_err(display)?;
    // With `--keep` the next start finds the pack and the app's data as this one leaves them.
    let root = opts.keep.as_deref().unwrap_or(scratch.path());
    fs::create_dir_all(root).map_err(display)?;
    if root.canonicalize().map_err(display)?.starts_with(&original) {
        return Err("The fixture cannot contain the QA host's data folder.".into());
    }
    let fixture_parent = root.join("fixture");
    fs::create_dir_all(&fixture_parent).map_err(display)?;
    let fixture = fixture_parent.join(
        original
            .file_name()
            .ok_or("Choose a fixture folder, not a filesystem root.")?,
    );
    if !fixture.exists() {
        copy_fixture(&original, &fixture, &mut (4 * 1024 * 1024 * 1024_u64))?;
    }
    let fixture = fixture.canonicalize().map_err(display)?;
    let data = root.join("data");
    let exports = data.join("exports");
    fs::create_dir_all(&exports).map_err(display)?;
    let tool_files = opts
        .tool_files
        .iter()
        .map(|relative| {
            let path = fixture.join(relative).canonicalize().map_err(display)?;
            if !path.is_file() || !path.starts_with(&fixture) {
                return Err("Tool input must be a file in the disposable fixture.".to_owned());
            }
            Ok(path)
        })
        .collect::<Result<std::collections::VecDeque<_>, String>>()?;
    let backend = Workbench::new(
        data.clone(),
        Environment::Portable {
            fixture: fixture.clone(),
            model_origin: opts.model_origin,
            web_origin: opts.web_origin.clone(),
        },
        Arc::new(FixtureShell {
            fixture,
            exports,
            web_origin: opts.web_origin,
            interactive: opts.interactive,
            tool_files: std::sync::Mutex::new(tool_files),
        }),
    )?;
    eprintln!(
        "Fixture-only moru QA host; disposable app data: {}",
        data.display()
    );

    backend.keep_log();
    tokio::spawn(backend.clone().keep_going());
    let mut input = BufReader::new(tokio::io::stdin());
    let (out, mut lines) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = lines.recv().await {
            stdout.write_all(&line).await?;
            stdout.flush().await?;
        }
        Ok::<(), io::Error>(())
    });
    let mut running = JoinSet::new();
    let mut line = Vec::new();
    loop {
        while let Some(result) = running.try_join_next() {
            result.map_err(display)?;
        }
        line.clear();
        let count = (&mut input)
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .await
            .map_err(display)?;
        if count == 0 {
            break;
        }
        if count > MAX_REQUEST_BYTES {
            return Err("QA IPC request exceeds 16 MiB.".into());
        }
        let request: Request = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(_) => {
                // Do not echo a request: the invalid frame could contain a key.
                #[derive(Deserialize)]
                struct RequestId {
                    #[serde(default)]
                    request_id: u64,
                }
                let id = serde_json::from_slice::<RequestId>(&line)
                    .map(|request| request.request_id)
                    .unwrap_or_default();
                Reply {
                    request_id: id,
                    out: out.clone(),
                }
                .finish::<()>(Err("Invalid QA command or arguments.".into()));
                continue;
            }
        };
        let reply = Reply {
            request_id: request.request_id,
            out: out.clone(),
        };
        if running.len() >= MAX_REQUESTS
            && !matches!(
                request.command,
                Command::PauseJob { .. }
                    | Command::CancelJob { .. }
                    | Command::SetJobConcurrency { .. }
                    | Command::ToolboxCancel { .. }
                    | Command::ChatgptCancel { .. }
                    | Command::CodexCancel { .. }
                    | Command::ClaudeCancel { .. }
                    | Command::CancelWebLogin { .. }
                    // The chat waits on these, holding a request of its own.
                    | Command::ChatReply { .. }
                    | Command::ChatCancel { .. }
            )
        {
            reply.finish::<()>(Err("Too many ongoing QA requests.".into()));
            continue;
        }
        let watches = matches!(request.command, Command::WatchJobs {});
        let task = dispatch(backend.clone(), request.command, reply);
        // It lasts as long as the host does, so nothing waits for its end.
        if watches {
            tokio::spawn(task);
        } else {
            running.spawn(task);
        }
    }
    while let Some(result) = running.join_next().await {
        result.map_err(display)?;
    }
    drop(out);
    writer.await.map_err(display)?.map_err(display)
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn main() -> std::process::ExitCode {
    if let Some(code) = moru_desktop::worker_entrypoint() {
        return code;
    }
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(display)
        .and_then(|runtime| runtime.block_on(run()));
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_expected_typed_arguments_are_accepted() {
        let request: Request = serde_json::from_str(r#"{"request_id":5,"command":"start_job","args":{"source":"en_us","target":"ko_kr","order":{"preset":"best","share":false,"capUsd":0.31}}}"#).unwrap();
        assert_eq!(request.request_id, 5);
        let Command::StartJob { order, .. } = request.command else {
            panic!("a start");
        };
        assert_eq!(
            (order.share, order.price.cap_usd),
            (Some(false), Some(0.31))
        );
        assert!(serde_json::from_str::<Request>(r#"{"command":"start_job","args":{"source":"en_us","target":"ko_kr","order":{"cap_usd":9}}}"#).is_err());
        assert!(
            serde_json::from_str::<Request>(r#"{"command":"workspace_state","args":{}}"#).is_ok()
        );
        assert!(
            serde_json::from_str::<Request>(r#"{"command":"choose_folder","args":{"path":"/"}}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Request>(r#"{"command":"set_provider_key","args":{"provider":"ollama","key":"","baseUrl":"https://example.invalid"}}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"command":"open_url","args":{}}"#).is_err());
    }

    #[test]
    fn only_explicit_literal_loopback_origins_are_accepted() {
        assert!(loopback_origin("http://127.0.0.1:4194").is_ok());
        for address in [
            "https://moru.gg",
            "http://localhost:4194",
            "http://127.1:4194",
            "http://127.0.0.1:4194/@anything",
            "http://127.0.0.1:4194/?other=http://127.0.0.1:4195",
        ] {
            assert!(loopback_origin(address).is_err(), "{address}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn fixture_copy_does_not_follow_links() {
        let scratch = tempfile::tempdir().unwrap();
        let fixture = scratch.path().join("original");
        let dest = scratch.path().join("copy");
        fs::create_dir(&fixture).unwrap();
        fs::write(scratch.path().join("outside"), "outside the fixture").unwrap();
        std::os::unix::fs::symlink(scratch.path().join("outside"), fixture.join("linked")).unwrap();
        assert!(copy_fixture(&fixture, &dest, &mut 100).is_err());
        assert!(!dest.join("linked").exists());
    }
}
