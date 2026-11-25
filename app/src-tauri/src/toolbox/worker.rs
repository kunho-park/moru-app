use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use moru_web_client::CancellationToken;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::detail;

use super::ToolStream;
use super::capture::{Capture, drain};
use super::paths::private_dir;

#[derive(Clone, Copy)]
pub(super) enum Stop {
    Cancelled,
    Timeout,
    OutputLimit,
}

impl Stop {
    pub(super) fn code(self) -> i32 {
        match self {
            Self::Cancelled => 130,
            Self::Timeout => 124,
            Self::OutputLimit => 125,
        }
    }

    pub(super) fn explain(self, capture: &Capture<'_>) {
        let message = match self {
            Self::Cancelled => {
                "\n[모루] 취소했어요. 이미 저장되거나 전송된 내용은 되돌리지 않아요.\n"
            }
            Self::Timeout => {
                "\n[모루] 실행 시간이 제한을 넘었어요. 이미 저장되거나 전송된 내용은 되돌리지 않아요.\n"
            }
            Self::OutputLimit => {
                "\n[모루] 출력이 저장 한도(스트림당 32 MiB)를 넘었거나 기록할 수 없어 중단했어요. 해당 출력은 전체를 저장할 수 없어요.\n"
            }
        };
        capture.terminal_notice(message);
    }
}

pub(super) struct Sandbox {
    root: TempDir,
    home: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    pub(super) fn new(data: &Path) -> Result<Self, String> {
        let root = private_dir(data, ".moru-tool-")?;
        let home = root.path().join("home");
        let work = root.path().join("work");
        fs::create_dir(&home)
            .and_then(|()| fs::create_dir(&work))
            .map_err(detail)?;
        Ok(Self { root, home, work })
    }

    pub(super) fn path(&self) -> &Path {
        self.root.path()
    }

    fn command(&self, data: &Path, args: Vec<OsString>, stdin: bool) -> Result<Command, String> {
        let mut command = Command::new(std::env::current_exe().map_err(detail)?);
        command
            .arg("--moru-tool-worker")
            .args(args)
            .env_clear()
            .env("MORU_DATA_DIR", data)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("XDG_CONFIG_HOME", &self.home)
            .env("XDG_DATA_HOME", &self.home)
            .env("XDG_CACHE_HOME", &self.home)
            .env("TMPDIR", &self.work)
            .env("TMP", &self.work)
            .env("TEMP", &self.work)
            .current_dir(&self.work)
            .kill_on_drop(true)
            .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // Windows system/TLS libraries need SystemRoot. No PATH, proxy,
            // provider, dynamic-loader or user configuration is inherited.
            if let Some(root) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", root);
            }
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        Ok(command)
    }

    pub(super) async fn run(
        &self,
        data: &Path,
        args: Vec<OsString>,
        stdin: Option<String>,
        duration: Duration,
        cancel: &CancellationToken,
        capture: &Capture<'_>,
    ) -> Result<Result<i32, Stop>, String> {
        if cancel.is_cancelled() {
            return Ok(Err(Stop::Cancelled));
        }
        let mut child = self
            .command(data, args, stdin.is_some())?
            .spawn()
            .map_err(detail)?;
        let stdout = child.stdout.take().expect("worker stdout is piped");
        let stderr = child.stderr.take().expect("worker stderr is piped");
        let mut pipe = child.stdin.take();
        let send_input = async move {
            if let (Some(mut pipe), Some(input)) = (pipe.take(), stdin) {
                match pipe.write_all(input.as_bytes()).await {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => (),
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        };
        let result = {
            let communicate = async {
                let (status, (), (), ()) = tokio::try_join!(
                    child.wait(),
                    drain(stdout, capture, ToolStream::Stdout),
                    drain(stderr, capture, ToolStream::Stderr),
                    send_input,
                )?;
                Ok::<_, io::Error>(status.code().unwrap_or(1))
            };
            tokio::select! {
                biased;
                result = communicate => Ok(result),
                () = capture.stopped() => Err(Stop::OutputLimit),
                () = cancel.cancelled() => Err(Stop::Cancelled),
                () = tokio::time::sleep(duration) => Err(Stop::Timeout),
            }
        };
        match result {
            Ok(Ok(_)) if capture.exceeded() => Ok(Err(Stop::OutputLimit)),
            Ok(Ok(code)) => Ok(Ok(code)),
            outcome => {
                // `kill` waits for the process too. Don't release any job/path
                // lease or clean the working directory before the worker stops.
                if child.try_wait().map_err(detail)?.is_none() {
                    child.kill().await.map_err(detail)?;
                }
                match outcome {
                    Ok(status) => status.map(Ok).map_err(detail),
                    Err(stop) => Ok(Err(stop)),
                }
            }
        }
    }
}
