//! Google Antigravity through Google's own `agy` CLI.
//!
//! moru does not run Google's OAuth: omp switched its direct Antigravity login
//! off after Google suspended accounts that signed in through third-party
//! apps, and its terms do not allow it. The supported routes to Google models
//! are a Gemini API key (`google`) and the official `agy` binary, which signs
//! in by itself. This module finds `agy` and reports whether it looks signed
//! in; driving it (its ACP mode) belongs to the agent layer.

use std::path::{Path, PathBuf};

use super::EnvLookup;

pub const PROVIDER: &str = "antigravity-cli";
/// Points moru at a specific `agy` binary.
pub const PATH_ENV: &str = "MORU_AGY_PATH";
const BINARY: &str = if cfg!(windows) { "agy.exe" } else { "agy" };

/// What moru can tell about `agy` without running it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgyStatus {
    pub binary: Option<PathBuf>,
    /// agy's token file exists. Its contents are agy's business; moru only
    /// looks at whether it is there.
    pub token_file: Option<PathBuf>,
}

impl AgyStatus {
    pub fn installed(&self) -> bool {
        self.binary.is_some()
    }

    pub fn signed_in(&self) -> bool {
        self.token_file.is_some()
    }
}

/// Finds `agy`: the override, then `PATH`, then the installers' default
/// locations (a GUI app's `PATH` often lacks `~/.local/bin`).
pub fn find_binary(env: &EnvLookup, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = env(PATH_ENV).filter(|path| !path.trim().is_empty()) {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    if let Some(path) = env("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(BINARY);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let mut candidates = Vec::new();
    if let Some(home) = home {
        candidates.push(home.join(".local").join("bin").join(BINARY));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin").join(BINARY));
    candidates.push(PathBuf::from("/usr/local/bin").join(BINARY));
    if let Some(local) = env("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("agy").join("bin").join(BINARY));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

/// agy keeps its login under the Gemini CLI home (`$GEMINI_CLI_HOME`, else
/// `~/.gemini`) in `antigravity-cli/antigravity-oauth-token`.
pub fn token_file(env: &EnvLookup, home: Option<&Path>) -> Option<PathBuf> {
    let base = match env("GEMINI_CLI_HOME").filter(|value| !value.trim().is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home?.join(".gemini"),
    };
    let path = base.join("antigravity-cli").join("antigravity-oauth-token");
    path.is_file().then_some(path)
}

pub fn status(env: &EnvLookup, home: Option<&Path>) -> AgyStatus {
    AgyStatus {
        binary: find_binary(env, home),
        token_file: token_file(env, home),
    }
}
