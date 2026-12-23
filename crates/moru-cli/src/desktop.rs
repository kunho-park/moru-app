//! Typed desktop forms for the real clap tree. Only explicitly classified local
//! procedures may enter the worker; connected procedures use the desktop's
//! account, approval, and publishing policies instead of CLI auth.

use std::any::TypeId;
use std::borrow::Cow;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;

use clap::{Arg, ArgAction, ArgMatches, CommandFactory, FromArgMatches, value_parser};
use moru_core::glossary::TermOrigin;
use moru_llm::Effort;
use moru_translate::review::ReviewFilter;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{Cli, Command, dispatch, finish};

/// The app's own glossary sync reads only the snapshot hosts this one does.
pub use crate::glossary::snapshot_url_allowed;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Text,
    MultiText,
    Number,
    Flag,
    Choice,
    File,
    Folder,
    FileOrFolder,
    SaveFile,
    OutputFolder,
}

impl ToolKind {
    fn is_path(self) -> bool {
        matches!(
            self,
            Self::File | Self::Folder | Self::FileOrFolder | Self::SaveFile | Self::OutputFolder
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStdin {
    None,
    Json,
    Secret,
}

#[derive(Debug, Serialize)]
pub struct ToolField {
    pub name: String,
    pub kind: ToolKind,
    pub required: bool,
    pub default: Option<String>,
    pub choices: Vec<String>,
    pub help: String,
    #[serde(skip)]
    depth: usize,
    #[serde(skip)]
    placement: Placement,
}

#[derive(Debug)]
enum Placement {
    Positional,
    Option(String),
}

#[derive(Debug, Serialize)]
pub struct ToolSpec {
    pub id: String,
    pub about: String,
    pub fields: Vec<ToolField>,
    pub stdin: ToolStdin,
}

#[derive(PartialEq, Eq)]
enum Route {
    Worker,
    Live,
    /// Only for the terminal: the app has screens of its own for it.
    Terminal,
}

fn route(id: &str) -> Option<Route> {
    Some(match id {
        "auth login" | "auth logout" | "auth status" | "llm chat" | "translate"
        | "review retranslate" | "publish" => Route::Live,
        "map scenes" | "map patch" | "map apply" | "map fingerprint" => Route::Terminal,
        "golden check"
        | "placeholder protect"
        | "placeholder restore"
        | "batch"
        | "scan"
        | "export"
        | "lock show"
        | "lock plan"
        | "lock merge"
        | "bench make-pack"
        | "bench make-map"
        | "llm models"
        | "llm providers"
        | "agent run"
        | "glossary list"
        | "glossary add"
        | "glossary remove"
        | "glossary reset"
        | "glossary import"
        | "glossary export"
        | "glossary select"
        | "glossary vanilla"
        | "glossary harvest"
        | "glossary mine"
        | "glossary sync"
        | "tm stats"
        | "tm lookup"
        | "tm export"
        | "tm import"
        | "tm import-v1"
        | "tm purge"
        | "review list"
        | "review replace"
        | "review edit"
        | "review apply"
        | "review batches"
        | "review undo"
        | "review export" => Route::Worker,
        _ => return None,
    })
}

pub fn is_live(id: &str) -> bool {
    route(id) == Some(Route::Live)
}

fn command() -> clap::Command {
    // Desktop-only path grants are part of the worker grammar, not the
    // headless CLI. A desktop worker also has no access to v1's real HOME.
    let pack_root = || {
        Arg::new("modpack_root")
            .long("modpack-root")
            .value_parser(value_parser!(PathBuf))
            .help("Independently selected modpack folder or map; not a path from a manifest.")
    };
    Cli::command()
        .no_binary_name(true)
        .mut_subcommand("export", |sub| {
            sub.arg(pack_root().required(true)).mut_arg("out", |arg| {
                arg.help("Choose the parent for a new export directory.")
            })
        })
        .mut_subcommand("review", |sub| sub.arg(pack_root().global(true)))
        .mut_subcommand("publish", |sub| sub.arg(pack_root()))
        .mut_subcommand("tm", |sub| {
            sub.mut_subcommand("import-v1", |leaf| {
                leaf.mut_arg("file", |arg| arg.required(true).help("Legacy tm.sqlite3."))
            })
        })
}

static CATALOG: LazyLock<Vec<ToolSpec>> = LazyLock::new(|| {
    let mut command = command();
    command.build();
    let mut tools = Vec::new();
    collect(&command, &mut String::new(), 0, &mut Vec::new(), &mut tools);
    tools
});

pub fn catalog() -> &'static [ToolSpec] {
    &CATALOG
}

fn real_subcommands(command: &clap::Command) -> impl Iterator<Item = &clap::Command> {
    command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help" || command.is_disable_help_subcommand_set())
}

fn collect<'a>(
    command: &'a clap::Command,
    id: &mut String,
    depth: usize,
    inherited: &mut Vec<(usize, &'a Arg)>,
    tools: &mut Vec<ToolSpec>,
) {
    let inherited_len = inherited.len();
    let mut own: Vec<_> = command
        .get_arguments()
        .filter(|arg| {
            match arg.get_action() {
                ArgAction::Help
                | ArgAction::HelpShort
                | ArgAction::HelpLong
                | ArgAction::Version => {
                    return false;
                }
                _ => {}
            }
            !arg.is_global_set()
                || !inherited
                    .iter()
                    .any(|(_, prior)| prior.get_id() == arg.get_id())
        })
        .collect();
    // Options precede positionals, whose clap indices determine their order.
    own.sort_by_key(|arg| arg.get_index());
    inherited.extend(own.into_iter().map(|arg| (depth, arg)));

    let mut children = real_subcommands(command).peekable();
    if children.peek().is_none() {
        let route = route(id);
        assert!(route.is_some(), "unclassified desktop procedure: {id}");
        if route != Some(Route::Terminal) {
            tools.push(ToolSpec {
                id: id.clone(),
                about: command
                    .get_long_about()
                    .or_else(|| command.get_about())
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                fields: inherited
                    .iter()
                    .map(|&(depth, arg)| field(id, depth, arg))
                    .collect(),
                stdin: match id.as_str() {
                    "batch" | "placeholder protect" | "placeholder restore" => ToolStdin::Json,
                    "auth login" | "llm chat" | "publish" => ToolStdin::Secret,
                    _ => ToolStdin::None,
                },
            });
        }
    } else {
        let prefix_len = id.len();
        for child in children {
            if prefix_len != 0 {
                id.push(' ');
            }
            id.push_str(child.get_name());
            collect(child, id, depth + 1, inherited, tools);
            id.truncate(prefix_len);
        }
    }
    inherited.truncate(inherited_len);
}

fn field(id: &str, depth: usize, arg: &Arg) -> ToolField {
    let name = arg.get_id().as_str();
    let value_type = arg.get_value_parser().type_id();
    let mut choices = if matches!(arg.get_action(), ArgAction::Set) {
        arg.get_possible_values()
            .into_iter()
            .map(|value| value.get_name().to_owned())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let kind = match arg.get_action() {
        ArgAction::SetTrue => ToolKind::Flag,
        ArgAction::Append if value_type == TypeId::of::<String>() => ToolKind::MultiText,
        ArgAction::Set if value_type == TypeId::of::<PathBuf>() => path_kind(id, name),
        ArgAction::Set if !choices.is_empty() => ToolKind::Choice,
        ArgAction::Set if value_type == TypeId::of::<Effort>() => {
            choices.extend(Effort::ALL.map(|effort| effort.as_str().to_owned()));
            ToolKind::Choice
        }
        ArgAction::Set if value_type == TypeId::of::<ReviewFilter>() => {
            choices.extend(["all", "failed", "warning", "pending"].map(str::to_owned));
            ToolKind::Choice
        }
        ArgAction::Set
            if value_type == TypeId::of::<usize>()
                || value_type == TypeId::of::<u32>()
                || value_type == TypeId::of::<u64>() =>
        {
            ToolKind::Number
        }
        ArgAction::Set if value_type == TypeId::of::<String>() => {
            // These three options are interpreted by the command, not clap.
            match (id, name) {
                ("translate", "speech_level") => {
                    choices.extend(["auto", "polite", "banmal", "hage"].map(str::to_owned));
                }
                ("translate", "term_style") => {
                    choices.extend(["auto", "translate", "transliterate"].map(str::to_owned));
                }
                ("glossary list", "origin") => {
                    choices.extend(TermOrigin::ALL.map(|origin| origin.as_str().to_owned()));
                }
                _ => {}
            }
            if choices.is_empty() {
                ToolKind::Text
            } else {
                ToolKind::Choice
            }
        }
        _ => panic!("unsupported argument for {id}: {name}"),
    };
    let placement = if let Some(long) = arg.get_long() {
        Placement::Option(format!("--{long}"))
    } else if let Some(short) = arg.get_short() {
        Placement::Option(format!("-{short}"))
    } else {
        assert!(
            arg.get_index().is_some(),
            "missing argument index for {id}: {name}"
        );
        Placement::Positional
    };
    let default = arg
        .get_default_values()
        .first()
        .map(|value| value.to_string_lossy().into_owned())
        .or_else(|| (kind == ToolKind::Flag).then(|| "false".to_owned()));
    ToolField {
        name: name.to_owned(),
        kind,
        required: arg.is_required_set(),
        default,
        choices,
        help: arg
            .get_long_help()
            .or_else(|| arg.get_help())
            .map(ToString::to_string)
            .unwrap_or_default(),
        depth,
        placement,
    }
}

fn path_kind(id: &str, name: &str) -> ToolKind {
    match (id, name) {
        (_, "data_dir") | ("golden check", "dir") | ("scan", "cache_dir") => ToolKind::Folder,
        // A map can be the zip it was shared as.
        (_, "modpack_root") | ("scan", "modpack_path") | ("translate", "modpack") => {
            ToolKind::FileOrFolder
        }
        ("bench make-pack" | "bench make-map", "dir")
        | ("export" | "review export" | "translate", "out") => ToolKind::OutputFolder,
        ("agent run", "session")
        | ("export", "zip")
        | ("lock merge" | "glossary export" | "tm export", "out") => ToolKind::SaveFile,
        ("lock show", "path") | ("lock plan", "lock") | ("lock merge", "base" | "other") => {
            ToolKind::FileOrFolder
        }
        ("agent run", "script")
        | ("export" | "lock plan" | "glossary select" | "glossary mine", "entries")
        | ("glossary import", "csv")
        | ("glossary harvest", "source_file" | "target_file")
        | ("tm import" | "tm import-v1", "file")
        | ("translate", "mock")
        | ("review edit", "edits")
        | ("review retranslate" | "review apply", "rows")
        | ("review apply", "preview") => ToolKind::File,
        _ => panic!("unclassified desktop path for {id}: {name}"),
    }
}

/// Build worker arguments from validated fields, never shell text. Path values
/// must already have been resolved/authorized by the native picker host.
pub fn argv(id: &str, values: &Map<String, Value>) -> Result<Vec<OsString>, String> {
    if route(id) != Some(Route::Worker) {
        return Err("procedure is not available in the local worker".to_owned());
    }
    if id.starts_with("review ") && !values.contains_key("modpack_root") {
        return Err("this procedure needs a selected modpack root".to_owned());
    }
    let args = encode(id, values)?;
    check_id(id, &args)?;
    Ok(args)
}

/// Use the same schema and clap validation for live handlers, without making
/// their args usable in the local worker or filling omitted keys/defaults.
pub fn validate_fields(id: &str, values: &Map<String, Value>) -> Result<(), String> {
    check_id(id, encode(id, values)?)
}

fn encode(id: &str, values: &Map<String, Value>) -> Result<Vec<OsString>, String> {
    let spec = catalog()
        .iter()
        .find(|spec| spec.id == id)
        .ok_or("unknown desktop procedure")?;
    if values
        .keys()
        .any(|key| !spec.fields.iter().any(|field| field.name == *key))
    {
        return Err("unknown procedure field".to_owned());
    }
    let mut args = Vec::new();
    let mut fields = spec.fields.iter().peekable();
    let mut steps = id.split(' ').peekable();
    let mut depth = 0;
    loop {
        let leaf = steps.peek().is_none();
        let mut positional = false;
        while let Some(field) = fields.next_if(|field| field.depth == depth) {
            let Some(value) = values.get(&field.name) else {
                if field.required {
                    return Err(format!("missing required field `{}`", field.name));
                }
                continue;
            };
            if matches!(field.placement, Placement::Positional) && leaf && !positional {
                args.push("--".into());
                positional = true;
            }
            append(&mut args, field, value, leaf)?;
        }
        let Some(step) = steps.next() else {
            break;
        };
        args.push(step.into());
        depth += 1;
    }
    Ok(args)
}

fn check_id<T: Into<OsString> + Clone>(
    id: &str,
    args: impl IntoIterator<Item = T>,
) -> Result<(), String> {
    let matches = parse_args(&mut command(), args)?;
    if matches_id(&matches, id) {
        Ok(())
    } else {
        Err("a field would change the selected procedure".to_owned())
    }
}

fn append(
    args: &mut Vec<OsString>,
    field: &ToolField,
    value: &Value,
    leaf: bool,
) -> Result<(), String> {
    let invalid = || format!("invalid value for `{}`", field.name);
    let address = &field.placement;
    match field.kind {
        ToolKind::Flag => {
            let Placement::Option(option) = address else {
                unreachable!("clap flag placement");
            };
            if value.as_bool().ok_or_else(invalid)? {
                args.push(option.as_str().into());
            }
        }
        ToolKind::MultiText => {
            for item in value.as_array().ok_or_else(invalid)? {
                let text = item.as_str().ok_or_else(invalid)?;
                append_value(args, address, text, leaf).ok_or_else(invalid)?;
            }
        }
        kind => {
            let text = if kind == ToolKind::Number {
                if let Some(number) = value.as_u64() {
                    Cow::Owned(number.to_string())
                } else {
                    Cow::Borrowed(
                        value
                            .as_str()
                            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                            .ok_or_else(invalid)?,
                    )
                }
            } else {
                Cow::Borrowed(value.as_str().ok_or_else(invalid)?)
            };
            if (kind.is_path() && !Path::new(text.as_ref()).is_absolute())
                || (kind == ToolKind::Choice
                    && !field
                        .choices
                        .iter()
                        .any(|choice| choice.as_str() == text.as_ref()))
            {
                return Err(invalid());
            }
            append_value(args, address, &text, leaf).ok_or_else(invalid)?;
        }
    }
    Ok(())
}

fn append_value(
    args: &mut Vec<OsString>,
    address: &Placement,
    text: &str,
    leaf: bool,
) -> Option<()> {
    if text.contains('\0') {
        return None;
    }
    match address {
        Placement::Option(flag) => {
            // A leading hyphen is part of the value, not another option.
            let mut joined = OsString::with_capacity(flag.len() + 1 + text.len());
            joined.push(flag);
            joined.push("=");
            joined.push(text);
            args.push(joined);
        }
        Placement::Positional => {
            // `--` cannot precede a parent positional: it would consume the
            // next subcommand. Parent IDs (currently only review's JOB) are
            // checked by clap and the parsed leaf is compared to the request.
            if !leaf && text.starts_with('-') {
                return None;
            }
            args.push(text.into());
        }
    }
    Some(())
}

fn parse_args<T: Into<OsString> + Clone>(
    command: &mut clap::Command,
    args: impl IntoIterator<Item = T>,
) -> Result<ArgMatches, String> {
    command.try_get_matches_from_mut(args).map_err(|error| {
        // Do not reflect values into logs, e.g. a pasted credential or a
        // private system prompt on a misconfigured live form.
        format!("invalid procedure arguments ({:?})", error.kind())
    })
}

fn matches_id(mut matches: &ArgMatches, id: &str) -> bool {
    for part in id.split(' ') {
        let Some((name, next)) = matches.subcommand() else {
            return false;
        };
        if name != part {
            return false;
        }
        matches = next;
    }
    matches.subcommand().is_none()
}

fn matched_id(mut matches: &ArgMatches) -> String {
    let mut id = String::new();
    while let Some((name, next)) = matches.subcommand() {
        if !id.is_empty() {
            id.push(' ');
        }
        id.push_str(name);
        matches = next;
    }
    id
}

fn check_paths(mut command: &clap::Command, mut matches: &ArgMatches) -> Result<(), String> {
    loop {
        for arg in command.get_arguments() {
            if arg.get_value_parser().type_id() == TypeId::of::<PathBuf>()
                && matches
                    .get_one::<PathBuf>(arg.get_id().as_str())
                    .is_some_and(|path| !path.is_absolute())
            {
                return Err(format!("`{}` needs a native-resolved path", arg.get_id()));
            }
        }
        let Some((name, next)) = matches.subcommand() else {
            return Ok(());
        };
        command = command
            .find_subcommand(name)
            .ok_or("unknown worker subcommand")?;
        matches = next;
    }
}

/// Execute one local procedure in a dedicated moru process. `args` excludes
/// the executable and the host's worker marker; JSON procedures read stdin.
pub fn run_worker(args: Vec<OsString>) -> ExitCode {
    finish(worker(args))
}

fn worker(args: Vec<OsString>) -> Result<ExitCode, String> {
    let mut command = command();
    let mut matches = parse_args(&mut command, args)?;
    if route(&matched_id(&matches)) != Some(Route::Worker) {
        return Err("procedure is not available in the local worker".to_owned());
    }
    check_paths(&command, &matches)?;
    // clap's derived conversion consumes subcommand matches. Keep our
    // independently selected picker grant before that conversion.
    let modpack_root = match matches.subcommand() {
        Some(("export" | "review", branch)) => Some(
            branch
                .get_one::<PathBuf>("modpack_root")
                .ok_or("this procedure needs a selected modpack root")?
                .clone(),
        ),
        _ => None,
    };
    let cli =
        Cli::from_arg_matches_mut(&mut matches).map_err(|_| "could not decode worker arguments")?;
    match cli.command {
        Command::Export { entries, out, zip } => {
            let root = modpack_root
                .as_deref()
                .ok_or("export needs a selected modpack root")?;
            crate::export::run_selected(&entries, root, &out, zip.as_deref())
        }
        Command::Review(args) => {
            let root = modpack_root
                .as_deref()
                .ok_or("review needs a selected modpack root")?;
            crate::review::run_selected(args, root)
        }
        Command::Glossary { command } => crate::glossary::run_desktop(command),
        other => dispatch(other, || read_worker_json(io::stdin().lock())),
    }
}

const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;

fn read_worker_json(stdin: impl Read) -> Result<Value, String> {
    let mut bytes = Vec::new();
    stdin
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("reading stdin: {error}"))?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err("procedure JSON exceeds 4 MiB".to_owned());
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("stdin is not JSON: {error}"))
}

#[cfg(test)]
mod tests;
