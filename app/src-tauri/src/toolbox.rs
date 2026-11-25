//! Native tool capabilities and execution. The renderer never chooses an
//! executable, a worker environment, or the path behind a form field.

mod capture;
mod destinations;
mod live;
mod paths;
#[cfg(test)]
mod tests;
mod worker;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moru_cli::desktop::{self, ToolField, ToolKind, ToolSpec, ToolStdin};
use moru_cli::desktop_inputs::{directory, export_preflight, regular_file};
use moru_web_client::CancellationToken;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;
use uuid::Uuid;

use crate::{Lease, ToolPickKind, Workbench, blocking, detail, lock, safe_id, valid_loopback_url};

use capture::{Capture, SavedStreams};
use destinations::{Destinations, overrides_zip, set_path};
use paths::PickedPath;
use worker::{Sandbox, Stop};

const MAX_GRANTS: usize = 128;
const GRANT_AGE: Duration = Duration::from_secs(30 * 60);
const MAX_ACTIVE: usize = 2;
const MAX_SAVED: usize = 4;
const MAX_FIELDS_BYTES: usize = 24 * 1024;
const MAX_TEXT_BYTES: usize = 12 * 1024;
const MAX_LIST_ITEMS: usize = 32;
const MAX_ITEM_BYTES: usize = 1024;
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_SECRET_BYTES: usize = 8 * 1024;
const LIVE_STOP_GRACE: Duration = Duration::from_secs(10);

#[derive(Serialize)]
pub struct ToolPick {
    pub handle: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStream {
    Stdout,
    Stderr,
}

impl ToolStream {
    fn index(self) -> usize {
        match self {
            Self::Stdout => 0,
            Self::Stderr => 1,
        }
    }
}

#[derive(Serialize)]
pub struct ToolEvent {
    pub stream: ToolStream,
    pub text: String,
}

#[derive(Serialize)]
pub struct ToolResult {
    pub exit_code: i32,
    pub truncated: bool,
}

struct Grant {
    tool: &'static str,
    field: &'static str,
    picked: PickedPath,
    issued: Instant,
}

#[derive(Default)]
struct State {
    grants: HashMap<Uuid, Grant>,
    active: HashMap<Uuid, CancellationToken>,
    cancelled_early: VecDeque<Uuid>,
    saved: VecDeque<(Uuid, Arc<SavedStreams>)>,
}

#[derive(Default)]
pub(super) struct ToolboxState(Mutex<State>);

struct Running<'a> {
    state: &'a ToolboxState,
    id: Uuid,
    cancel: CancellationToken,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.cancel.cancel();
        lock(&self.state.0).active.remove(&self.id);
    }
}

impl ToolboxState {
    fn grant(&self, tool: &'static str, field: &'static str, picked: PickedPath) -> ToolPick {
        let handle = Uuid::new_v4();
        let label = picked.path.to_string_lossy().into_owned();
        let issued = Instant::now();
        let mut state = lock(&self.0);
        state.grants.retain(|_, grant| {
            issued.saturating_duration_since(grant.issued) < GRANT_AGE
                && (grant.tool != tool || grant.field != field)
        });
        if state.grants.len() >= MAX_GRANTS
            && let Some(oldest) = state
                .grants
                .iter()
                .min_by_key(|(_, grant)| grant.issued)
                .map(|(id, _)| *id)
        {
            state.grants.remove(&oldest);
        }
        state.grants.insert(
            handle,
            Grant {
                tool,
                field,
                picked,
                issued,
            },
        );
        ToolPick {
            handle: handle.to_string(),
            label,
        }
    }

    fn get(&self, handle: &str, tool: &str, field: &ToolField) -> Result<PickedPath, String> {
        let token = uuid(handle)?;
        lock(&self.0)
            .grants
            .get(&token)
            .filter(|grant| {
                grant.tool == tool
                    && grant.field == field.name
                    && grant.issued.elapsed() < GRANT_AGE
                    && (picker_kind(tool, field.kind, &field.name, false) == Ok(grant.picked.kind)
                        || (field.kind == ToolKind::FileOrFolder
                            && grant.picked.kind == ToolPickKind::Folder))
            })
            .map(|grant| grant.picked.clone())
            .ok_or_else(|| format!("Choose `{}` again in the native file dialog.", field.name))
    }

    fn start(&self, id: Uuid) -> Result<Running<'_>, String> {
        let mut state = lock(&self.0);
        if let Some(at) = state
            .cancelled_early
            .iter()
            .position(|pending| *pending == id)
        {
            state.cancelled_early.remove(at);
            return Err("The tool was cancelled before it started.".into());
        }
        if state.active.len() >= MAX_ACTIVE {
            return Err("Another tool is still running. Finish or cancel it first.".into());
        }
        if state.active.contains_key(&id) || state.saved.iter().any(|(saved, _)| *saved == id) {
            return Err("This tool run ID is already in use.".into());
        }
        let cancel = CancellationToken::new();
        state.active.insert(id, cancel.clone());
        Ok(Running {
            state: self,
            id,
            cancel,
        })
    }
}

impl Running<'_> {
    fn complete(&self, saved: SavedStreams) {
        let mut state = lock(&self.state.0);
        if state.saved.len() >= MAX_SAVED {
            state.saved.pop_front();
        }
        state.saved.push_back((self.id, Arc::new(saved)));
    }
}

impl Workbench {
    pub fn toolbox_catalog(&self) -> &'static [ToolSpec] {
        desktop::catalog()
    }

    pub async fn toolbox_pick(
        &self,
        id: String,
        field: String,
        as_folder: Option<bool>,
    ) -> Result<Option<ToolPick>, String> {
        let spec = tool(&id)?;
        let field = spec
            .fields
            .iter()
            .find(|item| item.name == field)
            .ok_or("Unknown tool field.")?;
        let kind = picker_kind(
            &spec.id,
            field.kind,
            &field.name,
            as_folder.unwrap_or(false),
        )?;
        let title = format!("{} · {} 선택", spec.id, field.name);
        let pick = self.pick_tool(kind, title).await?;
        let Some(path) = pick else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let picked = PickedPath::new(
                &path,
                kind,
                spec.id == "agent run" && field.name == "session",
            )?;
            check_pick(&this, &spec.id, &field.name, &picked)?;
            Ok(Some(this.0.toolbox.grant(&spec.id, &field.name, picked)))
        })
        .await
    }

    pub async fn toolbox_run(
        &self,
        run_id: String,
        id: String,
        values: Map<String, Value>,
        stdin: Option<String>,
        emit: impl Fn(ToolEvent) + Send + Sync + 'static,
    ) -> Result<ToolResult, String> {
        let run_id = uuid(&run_id)?;
        let spec = tool(&id)?;
        let live = desktop::is_live(&spec.id);
        if spec.stdin == ToolStdin::Secret && !live {
            return Err("Private input cannot be sent to a tool worker.".into());
        }
        let input = Input::new(&self.0.toolbox, spec, values, stdin)?;
        let running = self.0.toolbox.start(run_id)?;
        if directory(&self.0.data)? != self.0.data {
            return Err("The app data directory moved. Restart the app before using tools.".into());
        }
        let output = Capture::new(&self.0.data, spec.id == "auth login", &emit)?;
        let result = if live {
            self.run_live(&spec.id, input, &running.cancel, &output)
                .await
        } else {
            self.run_local(&spec.id, input, &running.cancel, &output)
                .await
        };
        let (saved, truncated) = output.finish()?;
        running.complete(saved);
        result.map(|exit_code| ToolResult {
            exit_code,
            truncated,
        })
    }

    pub fn toolbox_cancel(&self, run_id: String) -> Result<(), String> {
        let id = uuid(&run_id)?;
        let mut state = lock(&self.0.toolbox.0);
        if let Some(token) = state.active.get(&id) {
            token.cancel();
        } else if !state.saved.iter().any(|(saved, _)| *saved == id)
            && !state.cancelled_early.contains(&id)
        {
            if state.cancelled_early.len() == 64 {
                state.cancelled_early.pop_front();
            }
            state.cancelled_early.push_back(id);
        }
        Ok(())
    }

    pub async fn toolbox_save(
        &self,
        run_id: String,
        stream: ToolStream,
    ) -> Result<Option<String>, String> {
        let id = uuid(&run_id)?;
        let saved = self.tool_report(id, stream)?;
        lock(&saved.directories)[stream.index()] = None;
        let Some(destination) = self
            .pick_tool(ToolPickKind::SaveFile, "도구 출력 저장".into())
            .await?
        else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let dest = PickedPath::new(&destination, ToolPickKind::SaveFile, false)?;
            check_pick(&this, "", "", &dest)?;
            paths::protect_destination(&this, &dest.path, None, &this.0.data)?;
            let directory = if this.0.environment.portable() {
                None
            } else {
                Some(crate::locations::DirectoryGrant::capture(paths::parent(
                    &dest.path,
                )?)?)
            };
            saved.save(stream, &dest)?;
            lock(&saved.directories)[stream.index()] = directory;
            Ok(Some(paths::path_value(&dest.path)?.to_owned()))
        })
        .await
    }

    fn tool_report(&self, id: Uuid, stream: ToolStream) -> Result<Arc<SavedStreams>, String> {
        lock(&self.0.toolbox.0)
            .saved
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, output)| output.clone())
            .filter(|output| output.has(stream))
            .ok_or_else(|| "No complete saved output is available for this run and stream.".into())
    }

    pub async fn open_tool_report_folder(
        &self,
        report_id: String,
        stream: ToolStream,
    ) -> Result<(), String> {
        let saved = self.tool_report(uuid(&report_id)?, stream)?;
        let shell = self.0.shell.clone();
        blocking(move || {
            let grants = lock(&saved.directories);
            let directory = grants[stream.index()]
                .as_ref()
                .ok_or("No saved report directory.")?;
            shell.open_directory(directory.checked()?)
        })
        .await
    }

    pub(crate) async fn pick_tool(
        &self,
        kind: ToolPickKind,
        title: String,
    ) -> Result<Option<PathBuf>, String> {
        let gate = self
            .0
            .dialogs
            .clone()
            .try_lock_owned()
            .map_err(|_| "Another native dialog is open.")?;
        let shell = self.0.shell.clone();
        blocking(move || {
            let _gate = gate;
            shell.pick_tool_path(kind, &title)
        })
        .await
    }

    async fn run_live(
        &self,
        id: &'static str,
        input: Input,
        cancel: &CancellationToken,
        output: &Capture<'_>,
    ) -> Result<i32, String> {
        desktop::validate_fields(id, &input.values)?;
        let _data_lease = if id == "translate" {
            Some(tool_data_scope(self, input.data(self))?)
        } else {
            None
        };
        let this = self.clone();
        let input = blocking(move || {
            input.recheck(&this, id)?;
            let data = input.data(&this);
            let source = input.path(if id == "translate" {
                "modpack"
            } else {
                "modpack_root"
            });
            input.protect_writes(&this, id, source, data)?;
            Ok(input)
        })
        .await?;
        if cancel.is_cancelled() {
            return explain(Stop::Cancelled, output);
        }
        let emit = |stream, text: &str| output.push(stream, text);
        let duration = if id == "translate" {
            Duration::from_secs(30 * 60)
        } else {
            Duration::from_secs(600)
        };
        let grace = if id == "translate" {
            Duration::from_secs(310)
        } else {
            LIVE_STOP_GRACE
        };
        let operation = live::run(self, id, &input.values, input.stdin, cancel.clone(), &emit);
        tokio::pin!(operation);
        let stop = tokio::select! {
            biased;
            () = output.stopped() => Stop::OutputLimit,
            () = cancel.cancelled() => Stop::Cancelled,
            result = &mut operation => {
                return if output.exceeded() { explain(Stop::OutputLimit, output) } else { result };
            }
            () = tokio::time::sleep(duration) => Stop::Timeout,
        };
        // Allow live handlers to flush checkpoints and drop HTTP requests.
        // The UI must not interpret a cancellation request as an undo.
        cancel.cancel();
        if let Ok(Ok(code)) = tokio::time::timeout(grace, &mut operation).await
            && matches!(stop, Stop::Cancelled)
            && !output.exceeded()
        {
            return Ok(code);
        }
        explain(stop, output)
    }

    async fn run_local(
        &self,
        id: &'static str,
        input: Input,
        cancel: &CancellationToken,
        output: &Capture<'_>,
    ) -> Result<i32, String> {
        let mut input = input;
        let data = input.data(self).to_owned();
        let mut leases = Vec::with_capacity(2);
        if id.starts_with("review ") {
            let job = input
                .text("job")
                .filter(|value| safe_id(value))
                .ok_or("Invalid job ID.")?;
            leases.push(paths::job_scope(self, &data, job)?);
        }
        if id.starts_with("glossary ") || id.starts_with("tm ") {
            leases.push(tool_data_scope(self, &data)?);
        }
        if let Some(cache) = input.path("cache_dir") {
            leases.push(self.lease(&format!("tool-cache:{}", paths::path_value(cache)?), None)?);
        }
        if id == "agent run"
            && let Some(session) = input.path("session")
        {
            leases.push(self.lease(
                &format!("tool-session:{}", paths::path_value(session)?),
                None,
            )?);
        }
        if id == "glossary sync" {
            let web = sync_origin(self, input.text("web"))?;
            input.values.insert("web".into(), Value::String(web));
        }
        if self.0.environment.portable() && matches!(id, "glossary select" | "glossary vanilla") {
            input.values.insert("offline".into(), Value::Bool(true));
        }
        desktop::validate_fields(id, &input.values)?;
        if let Some(message) = local_approval(id, &input, &data) {
            if cancel.is_cancelled() {
                return explain(Stop::Cancelled, output);
            }
            self.approve("도구 실행 확인", message).await?;
        }
        if cancel.is_cancelled() {
            return explain(Stop::Cancelled, output);
        }
        let this = self.clone();
        let LocalRun {
            _leases,
            sandbox,
            data,
            argv,
            stdin,
            destinations,
        } = blocking(move || prepare_local(&this, id, input, data, leases)).await?;
        let result = sandbox
            .run(&data, argv, stdin, Duration::from_secs(600), cancel, output)
            .await?;
        match result {
            Err(stop) => explain(stop, output),
            Ok(code) => {
                let (saved, result) = blocking(move || {
                    let _sandbox = sandbox;
                    let _leases = _leases;
                    let mut saved = Vec::new();
                    let result = destinations.commit(id, code, |path| saved.push(path));
                    Ok((saved, result))
                })
                .await?;
                for path in saved {
                    output.push(
                        ToolStream::Stderr,
                        &format!("\n[모루] 저장했어요: {}\n", path.display()),
                    );
                }
                result?;
                Ok(code)
            }
        }
    }
}

fn explain(stop: Stop, output: &Capture<'_>) -> Result<i32, String> {
    stop.explain(output);
    Ok(stop.code())
}

fn tool_data_scope(wb: &Workbench, data: &Path) -> Result<Lease, String> {
    wb.lease(&format!("tool-data:{}", paths::path_value(data)?), None)
}

fn uuid(value: &str) -> Result<Uuid, String> {
    if value.len() != 36 {
        return Err("Invalid tool handle or run ID.".into());
    }
    Uuid::parse_str(value).map_err(|_| "Invalid tool handle or run ID.".into())
}

fn tool(id: &str) -> Result<&'static ToolSpec, String> {
    desktop::catalog()
        .iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| "Unknown desktop tool.".into())
}

fn picker_kind(
    id: &str,
    kind: ToolKind,
    field: &str,
    as_folder: bool,
) -> Result<ToolPickKind, String> {
    match kind {
        ToolKind::File if !as_folder => Ok(ToolPickKind::File),
        ToolKind::FileOrFolder => Ok(if as_folder {
            ToolPickKind::Folder
        } else {
            ToolPickKind::File
        }),
        ToolKind::Folder if id == "scan" && field == "cache_dir" => Ok(ToolPickKind::OutputFolder),
        ToolKind::Folder => Ok(ToolPickKind::Folder),
        ToolKind::OutputFolder => Ok(ToolPickKind::OutputFolder),
        ToolKind::SaveFile if !as_folder => Ok(ToolPickKind::SaveFile),
        _ => Err("This field does not accept that kind of path.".into()),
    }
}

fn check_pick(wb: &Workbench, id: &str, field: &str, picked: &PickedPath) -> Result<(), String> {
    let write = field == "data_dir"
        || matches!(
            picked.kind,
            ToolPickKind::SaveFile | ToolPickKind::OutputFolder
        );
    paths::restrict_portable(wb, &picked.path, write)?;
    if cfg!(feature = "preview")
        && !wb.0.environment.portable()
        && wb
            .0
            .data
            .parent()
            .is_some_and(|root| picked.path.starts_with(root.join("gg.moru.desktop")))
    {
        return Err("Preview tools cannot select the installed app's production data.".into());
    }
    if id == "export" && field == "zip" {
        PickedPath::new(&overrides_zip(&picked.path)?, ToolPickKind::SaveFile, false)?;
    }
    Ok(())
}

struct Input {
    values: Map<String, Value>,
    paths: Vec<(String, PickedPath)>,
    stdin: Option<String>,
}

impl Input {
    fn new(
        state: &ToolboxState,
        spec: &ToolSpec,
        mut values: Map<String, Value>,
        stdin: Option<String>,
    ) -> Result<Self, String> {
        if values.len() > spec.fields.len() {
            return Err("Unexpected tool fields.".into());
        }
        check_stdin(spec.stdin, stdin.as_deref())?;
        let mut paths = Vec::new();
        let mut argument_bytes = 0;
        for (name, value) in &mut values {
            let field = spec
                .fields
                .iter()
                .find(|field| &field.name == name)
                .ok_or("Unexpected tool field.")?;
            let bytes = match field.kind {
                ToolKind::Text | ToolKind::Choice => {
                    let text = scalar(name, value, MAX_TEXT_BYTES)?;
                    if field.kind == ToolKind::Choice
                        && !field.choices.iter().any(|choice| choice == text)
                    {
                        return Err(format!("Unsupported value for `{name}`."));
                    }
                    text.len()
                }
                ToolKind::Number => {
                    let number = integer(value)
                        .ok_or_else(|| format!("`{name}` needs a non-negative integer."))?;
                    check_number(&spec.id, name, number)?;
                    // Do not carry a long textual representation to the OS.
                    *value = Value::from(number);
                    20
                }
                ToolKind::Flag => {
                    if !value.is_boolean() {
                        return Err(format!("`{name}` needs a boolean."));
                    }
                    1
                }
                ToolKind::MultiText => {
                    let entries = value
                        .as_array()
                        .filter(|items| items.len() <= MAX_LIST_ITEMS)
                        .ok_or_else(|| {
                            format!("`{name}` needs at most {MAX_LIST_ITEMS} text values.")
                        })?;
                    let mut bytes = 0;
                    for item in entries {
                        bytes += scalar(name, item, MAX_ITEM_BYTES)?.len() + name.len() + 4;
                    }
                    bytes
                }
                _ => {
                    let handle = value
                        .as_str()
                        .ok_or("A tool path must come from the native picker.")?;
                    let picked = state.get(handle, &spec.id, field)?;
                    let text = paths::path_value(&picked.path)?;
                    let bytes = text.len();
                    *value = Value::String(text.to_owned());
                    paths.push((name.clone(), picked));
                    bytes
                }
            };
            argument_bytes += name.len() + bytes + 4;
            if argument_bytes > MAX_FIELDS_BYTES {
                return Err("The combined tool arguments exceed 24 KiB.".into());
            }
        }
        Ok(Self {
            values,
            paths,
            stdin,
        })
    }

    fn text(&self, field: &str) -> Option<&str> {
        self.values.get(field).and_then(Value::as_str)
    }

    fn path(&self, field: &str) -> Option<&Path> {
        self.text(field).map(Path::new)
    }

    fn yes(&self, field: &str) -> bool {
        self.values
            .get(field)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn data<'a>(&'a self, wb: &'a Workbench) -> &'a Path {
        self.path("data_dir").unwrap_or(&wb.0.data)
    }

    fn recheck(&self, wb: &Workbench, id: &str) -> Result<(), String> {
        for (name, picked) in &self.paths {
            picked.recheck()?;
            check_pick(wb, id, name, picked)?;
        }
        Ok(())
    }

    fn protect_writes(
        &self,
        wb: &Workbench,
        id: &str,
        source: Option<&Path>,
        data: &Path,
    ) -> Result<(), String> {
        if data != wb.0.data {
            paths::protect_destination(wb, data, source, &wb.0.data)?;
        }
        if id == "tm import-v1" && self.path("file") == Some(data.join("memory.sqlite3").as_path())
        {
            return Err(
                "Choose a v1 memory file separate from the destination translation memory.".into(),
            );
        }
        for (field, target) in &self.paths {
            if !matches!(
                target.kind,
                ToolPickKind::SaveFile | ToolPickKind::OutputFolder
            ) {
                continue;
            }
            paths::protect_destination(wb, &target.path, source, data)?;
            if id == "scan" && field == "cache_dir" {
                let cache = paths::scan_cache_path(&target.path);
                paths::protect_destination(wb, &cache, source, data)?;
                if source.is_some_and(|root| root.starts_with(&cache))
                    || lock(&wb.0.selected)
                        .as_ref()
                        .is_some_and(|pack| pack.path.starts_with(&cache))
                    || wb.0.data.starts_with(&cache)
                {
                    return Err(
                        "The scan cache cannot contain a source modpack or app data.".into(),
                    );
                }
            }
            for (other_name, other) in &self.paths {
                if other_name != field
                    && (target.path == other.path
                        || (other.kind == ToolPickKind::Folder
                            && target.path.starts_with(&other.path)))
                {
                    return Err("Choose a destination separate from the selected inputs.".into());
                }
            }
            if id == "export" && field == "zip" {
                let sibling = overrides_zip(&target.path)?;
                paths::protect_destination(wb, &sibling, source, data)?;
            }
        }
        Ok(())
    }
}

fn scalar<'a>(field: &str, value: &'a Value, limit: usize) -> Result<&'a str, String> {
    value
        .as_str()
        .filter(|text| text.len() <= limit && !text.contains('\0'))
        .ok_or_else(|| format!("`{field}` needs text (up to {limit} bytes, no NUL)."))
}

fn integer(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let text = value.as_str()?;
        (!text.is_empty() && text.len() <= 20 && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    })
}

fn check_number(tool: &str, field: &str, number: u64) -> Result<(), String> {
    let bounds = match (tool, field) {
        ("bench make-pack", "jars") => Some((0, 500)),
        ("translate", "max_concurrent") => Some((1, 32)),
        ("batch", "batch_size" | "max_batch_chars") => Some((1, 1_000_000)),
        ("glossary mine", "max" | "min_count") => Some((1, 1_000_000)),
        _ => None,
    };
    if let Some((min, max)) = bounds
        && !(min..=max).contains(&number)
    {
        return Err(format!(
            "`{field}` must be between {min} and {max} in desktop tools."
        ));
    }
    Ok(())
}

fn check_stdin(kind: ToolStdin, stdin: Option<&str>) -> Result<(), String> {
    match kind {
        ToolStdin::None if stdin.is_none() => Ok(()),
        ToolStdin::None => Err("This tool does not accept stdin.".into()),
        ToolStdin::Secret
            if stdin.is_none_or(|text| text.len() <= MAX_SECRET_BYTES && !text.contains('\0')) =>
        {
            Ok(())
        }
        ToolStdin::Secret => Err("The private input exceeds 8 KiB or is not valid text.".into()),
        ToolStdin::Json => {
            let text = stdin
                .filter(|text| text.len() <= MAX_JSON_BYTES)
                .ok_or("Provide JSON input of at most 4 MiB.")?;
            serde_json::from_str::<serde::de::IgnoredAny>(text)
                .map(|_| ())
                .map_err(|error| format!("Invalid JSON input: {error}"))
        }
    }
}

struct LocalRun {
    _leases: Vec<Lease>,
    sandbox: Sandbox,
    data: PathBuf,
    argv: Vec<std::ffi::OsString>,
    stdin: Option<String>,
    destinations: Destinations,
}

fn prepare_local(
    wb: &Workbench,
    id: &str,
    mut input: Input,
    data: PathBuf,
    leases: Vec<Lease>,
) -> Result<LocalRun, String> {
    input.recheck(wb, id)?;
    if id.starts_with("glossary ") || id.starts_with("tm ") {
        paths::validate_data(&data)?;
    }
    let source = match id {
        "scan" => Some(paths::modpack(
            wb,
            input
                .path("modpack_path")
                .ok_or("Choose a modpack folder.")?,
        )?),
        "export" => {
            let root = input
                .path("modpack_root")
                .ok_or("Choose the modpack independently from its export manifest.")?;
            let root = paths::modpack(wb, root)?;
            export_preflight(
                input.path("entries").ok_or("Choose an export manifest.")?,
                &root,
            )?;
            Some(root)
        }
        id if id.starts_with("review ") => {
            let job = paths::open_job(wb, &data, input.text("job").ok_or("Enter a job ID.")?)?;
            let source = paths::job_source(wb, &data, &job, input.path("modpack_root"))?;
            set_path(&mut input.values, "modpack_root", &source)?;
            set_path(&mut input.values, "data_dir", &data)?;
            Some(source)
        }
        _ => None,
    };
    input.protect_writes(wb, id, source.as_deref(), &data)?;
    if id == "golden check" {
        let dir = match input.path("dir") {
            Some(dir) => dir.to_owned(),
            None => {
                let resource =
                    wb.0.environment
                        .golden_dir()
                        .canonicalize()
                        .map_err(detail)?;
                set_path(&mut input.values, "dir", &resource)?;
                resource
            }
        };
        paths::read_tree(&dir)?;
    }
    if id.starts_with("lock ") {
        for (field, path) in &input.paths {
            if path.kind == ToolPickKind::Folder
                && matches!(field.as_str(), "path" | "lock" | "base" | "other")
            {
                regular_file(&path.path.join(moru_core::lock::FILE_NAME))?;
            }
        }
    }
    if id == "tm import-v1" {
        paths::memory_sidecars(
            input
                .path("file")
                .ok_or("Choose the v1 translation memory file.")?,
        )?;
    }
    if directory(&wb.0.data)? != wb.0.data {
        return Err("The app data directory moved. Restart the app before using tools.".into());
    }
    let sandbox = Sandbox::new(&wb.0.data)?;
    let (values, destinations) =
        Destinations::prepare(id, input.values, input.paths, sandbox.path())?;
    let argv = desktop::argv(id, &values)?;
    Ok(LocalRun {
        _leases: leases,
        sandbox,
        data,
        argv,
        stdin: input.stdin,
        destinations,
    })
}

fn local_approval(id: &str, input: &Input, data: &Path) -> Option<String> {
    let change = matches!(
        id,
        "glossary add"
            | "glossary remove"
            | "glossary reset"
            | "glossary import"
            | "glossary sync"
            | "tm import"
            | "tm import-v1"
            | "tm purge"
            | "review apply"
            | "review undo"
    ) || (id == "glossary harvest" && input.yes("save"))
        || input.path("data_dir").is_some();
    let online = id == "glossary sync"
        || (id == "glossary vanilla" || (id == "glossary select" && !input.yes("no_vanilla")))
            && !input.yes("offline");
    let mut writes = input
        .paths
        .iter()
        .filter(|(_, picked)| {
            matches!(
                picked.kind,
                ToolPickKind::SaveFile | ToolPickKind::OutputFolder
            )
        })
        .peekable();
    if !change && !online && writes.peek().is_none() {
        return None;
    }
    let mut message = format!("{id} 도구를 실행해요.");
    if change {
        message.push_str(&format!(
            "\n작업 또는 로컬 데이터를 읽고 변경할 수 있어요.\n{}",
            data.display()
        ));
        if let Some(job) = input.text("job").filter(|id| safe_id(id)) {
            message.push_str(&format!("\n작업 ID: {job}"));
        }
    }
    if online {
        let origin = input.text("web").unwrap_or("Mojang");
        message.push_str(&format!("\n{origin}에서 공개 데이터를 다운로드해요."));
    }
    for (field, picked) in writes {
        let intent = if picked.existing_save() {
            "이 세션에 새 기록을 추가해요"
        } else if field == "cache_dir" {
            "이 위치에서 모루 스캔 캐시를 관리해요"
        } else if picked.kind == ToolPickKind::OutputFolder {
            "이 폴더 아래 새 폴더에 저장해요"
        } else {
            "이 새 파일에 저장해요"
        };
        message.push_str(&format!("\n{intent}:\n{}", picked.path.display()));
        if id == "export"
            && field == "zip"
            && let Ok(peer) = overrides_zip(&picked.path)
        {
            message.push_str(&format!(
                "\n별도 오버라이드 ZIP (있는 경우):\n{}",
                peer.display()
            ));
        }
    }
    Some(message)
}

fn sync_origin(wb: &Workbench, selected: Option<&str>) -> Result<String, String> {
    let configured = wb
        .web_origin()
        .ok_or("Glossary sync is offline without a configured loopback web service.")?;
    let entered = selected.unwrap_or(configured);
    let url = Url::parse(entered)
        .map_err(|_| "Enter a valid web origin without a path or credentials.")?;
    if wb.0.environment.portable() {
        if !entered.starts_with("http://127.0.0.1:")
            || !valid_loopback_url(&url)
            || url.as_str().trim_end_matches('/') != configured.trim_end_matches('/')
        {
            return Err(
                "Preview glossary sync only supports its authorized literal loopback web origin."
                    .into(),
            );
        }
    } else if !matches!(entered, "https://moru.gg" | "https://moru.gg/") {
        return Err("Glossary sync is limited to https://moru.gg in the installed app.".into());
    }
    Ok(url.origin().ascii_serialization())
}
