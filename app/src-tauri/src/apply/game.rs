//! Whether Minecraft is running in a game folder. The game keeps
//! `logs/latest.log` open from start to exit (log4j writes it the whole time),
//! so whoever holds that file is the game:
//! - Windows: an exclusive open of a file another process has open fails with
//!   a sharing violation.
//! - Linux: a descriptor under `/proc/<pid>/fd` that is that file (same device
//!   and inode), or a Java process whose working folder is the game folder.
//! - macOS: `/usr/sbin/lsof` lists the processes that hold the file.
//!
//! A folder without the log has not run the game since it was cleared; one that
//! was played (an `options.txt` or a `logs` folder) but has no log is unknown.
//! So is any check that fails or takes too long: then the person says whether
//! the game is closed.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameState {
    Closed,
    Running,
    Unknown,
}

pub(super) fn state(game: &Path) -> GameState {
    let log = game.join("logs").join("latest.log");
    match fs::symlink_metadata(&log) {
        Ok(info) if info.is_file() => held(&log, game),
        Ok(_) => GameState::Unknown,
        Err(error) if error.kind() == io::ErrorKind::NotFound => without_log(game),
        Err(_) => GameState::Unknown,
    }
}

fn without_log(game: &Path) -> GameState {
    #[cfg(target_os = "linux")]
    if linux::scan(None, game) == GameState::Running {
        return GameState::Running;
    }
    let played = ["logs", "options.txt"]
        .iter()
        .any(|name| fs::symlink_metadata(game.join(name)).is_ok());
    if played {
        GameState::Unknown
    } else {
        GameState::Closed
    }
}

#[cfg(target_os = "linux")]
fn held(log: &Path, game: &Path) -> GameState {
    linux::scan(Some(log), game)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn same(path: &Path, file: &fs::Metadata) -> bool {
        fs::metadata(path).is_ok_and(|info| info.dev() == file.dev() && info.ino() == file.ino())
    }

    fn java(process: &Path) -> bool {
        fs::read_to_string(process.join("comm")).is_ok_and(|name| name.starts_with("java"))
    }

    /// Look through the person's own processes: others' descriptors are not
    /// readable, and the game runs as the person.
    pub(super) fn scan(log: Option<&Path>, game: &Path) -> GameState {
        let log = match log.map(fs::metadata) {
            None => None,
            Some(Ok(info)) => Some(info),
            Some(Err(_)) => return GameState::Unknown,
        };
        let (Ok(game), Ok(me), Ok(processes)) = (
            fs::metadata(game),
            fs::metadata("/proc/self"),
            fs::read_dir("/proc"),
        ) else {
            return GameState::Unknown;
        };
        for process in processes.flatten() {
            if !process
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
            {
                continue;
            }
            let dir = process.path();
            if !fs::metadata(&dir).is_ok_and(|info| info.uid() == me.uid()) {
                continue;
            }
            if same(&dir.join("cwd"), &game) && java(&dir) {
                return GameState::Running;
            }
            let Some(log) = &log else { continue };
            let Ok(descriptors) = fs::read_dir(dir.join("fd")) else {
                continue;
            };
            if descriptors.flatten().any(|fd| same(&fd.path(), log)) {
                return GameState::Running;
            }
        }
        GameState::Closed
    }
}

#[cfg(target_os = "macos")]
fn held(log: &Path, _: &Path) -> GameState {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    // A fixed system tool and argument list; the log path is the only input.
    let Ok(mut child) = Command::new("/usr/sbin/lsof")
        .args(["-w", "-t", "--"])
        .arg(log)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return GameState::Unknown;
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return GameState::Unknown;
            }
        }
    };
    let mut out = String::new();
    if child
        .stdout
        .take()
        .is_none_or(|mut stdout| stdout.read_to_string(&mut out).is_err())
    {
        return GameState::Unknown;
    }
    // Exit 0 lists the holders' process ids; exit 1 with nothing means none.
    match status.code() {
        Some(0) if out.lines().any(|line| line.trim().parse::<u32>().is_ok()) => GameState::Running,
        Some(1) if out.trim().is_empty() => GameState::Closed,
        _ => GameState::Unknown,
    }
}

#[cfg(windows)]
fn held(log: &Path, _: &Path) -> GameState {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARING_VIOLATION: i32 = 32;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    match fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(log)
    {
        Ok(_) => GameState::Closed,
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => GameState::Running,
        Err(_) => GameState::Unknown,
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn held(_: &Path, _: &Path) -> GameState {
    GameState::Unknown
}
