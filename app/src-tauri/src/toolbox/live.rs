//! Operations that must use the workbench's credentials and native approvals.

mod auth;
mod llm;
mod transfer;
mod translate;

#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use moru_web_client::CancellationToken;
use serde::Serialize;
use serde_json::{Map, Value};

use super::ToolStream;
use crate::{Workbench, detail};

type Emit<'a> = &'a (dyn Fn(ToolStream, &str) + Send + Sync);
const CANCELLED: i32 = 130;

pub(super) async fn run(
    wb: &Workbench,
    id: &str,
    values: &Map<String, Value>,
    stdin: Option<String>,
    cancel: CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    check_cancel(&cancel)?;
    let fields = Fields(values);
    let stdin = stdin.filter(|value| !value.is_empty());
    match id {
        "llm chat" => llm::run(wb, fields, stdin, &cancel, emit).await,
        "auth login" => auth::login(wb, fields, stdin, &cancel, emit).await,
        "publish" => transfer::publish(wb, fields, stdin, &cancel, emit).await,
        _ if stdin.is_some() => Err("This procedure does not read stdin.".into()),
        "auth status" => auth::status(wb, fields, &cancel, emit).await,
        "auth logout" => auth::logout(wb, fields, &cancel, emit).await,
        "translate" => translate::run(wb, fields, &cancel, emit).await,
        "review retranslate" => transfer::retranslate(wb, fields, &cancel, emit).await,
        _ => Err("Unknown connected toolbox procedure.".into()),
    }
}

// The catalogue has already validated the field types and names. Path fields
// here are native-resolved selections, not renderer-supplied paths.
#[derive(Clone, Copy)]
struct Fields<'a>(&'a Map<String, Value>);

impl<'a> Fields<'a> {
    fn text(self, name: &str) -> Option<&'a str> {
        self.0.get(name).and_then(Value::as_str)
    }

    fn required(self, name: &str) -> Result<&'a str, String> {
        self.text(name)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{name} is required."))
    }

    fn flag(self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    fn number(self, name: &str) -> Result<Option<u64>, String> {
        self.0
            .get(name)
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .ok_or_else(|| format!("{name} must be a non-negative integer."))
            })
            .transpose()
    }

    fn path(self, name: &str) -> Option<&'a Path> {
        self.text(name).map(Path::new)
    }

    fn data(self, wb: &Workbench) -> PathBuf {
        self.path("data_dir")
            .map_or_else(|| wb.0.data.clone(), Path::to_path_buf)
    }
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("작업을 중단했어요.".into())
    } else {
        Ok(())
    }
}

fn read_bounded(path: &Path, limit: u64, what: &str) -> Result<Vec<u8>, String> {
    let path = moru_cli::desktop_inputs::regular_file(path)?;
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(detail)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(detail)?;
    if bytes.len() as u64 > limit {
        return Err(format!("{what} exceeds {} KiB.", limit / 1024));
    }
    Ok(bytes)
}

fn json_line(emit: Emit<'_>, stream: ToolStream, value: &impl Serialize) -> Result<(), String> {
    let mut line = serde_json::to_string(value).map_err(detail)?;
    line.push('\n');
    emit(stream, &line);
    Ok(())
}
