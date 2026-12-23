//! Running Claude Code: never too many at once, and nothing of it left behind
//! when a turn is cancelled or moru closes.

use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, SemaphorePermit};
#[cfg(windows)]
use tokio::time::Instant;
use tokio::time::timeout;

use super::turn::Held;

/// How many run at once. One holds about 25 MB of its own and shares 100 MB
/// with the others.
pub const MOST_AT_ONCE: usize = 8;

static ROOM: Semaphore = Semaphore::const_new(MOST_AT_ONCE);

/// Claude Code renews the sign-in it finds expiring and has to write the new
/// one down, so it is asked to stop before it is made to.
const PATIENCE: Duration = Duration::from_secs(3);
/// A run that has answered ends by itself.
const WIND_DOWN: Duration = Duration::from_secs(5);
/// What is kept of the error output.
const TAIL: usize = 4_096;
#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Waits for room to run one more.
pub(super) async fn room() -> SemaphorePermit<'static> {
    ROOM.acquire().await.expect("never closed")
}

/// A running Claude Code and everything it started. Dropping it ends them.
pub(super) struct Tree {
    /// `None` once it is handed to [`Group::end`].
    group: Option<Group>,
    /// Let go only when the processes are gone.
    held: Option<Held>,
    /// Ends the part `wsl.exe` leaves running in Linux.
    far_end: Option<Box<dyn FnOnce() + Send>>,
}

impl Tree {
    /// Starts `command` with its pipes open and nothing to see: no window, no
    /// terminal of its own.
    pub(super) fn start(mut command: Command, held: Option<Held>) -> io::Result<Tree> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = CommandWrap::from(command);
        #[cfg(unix)]
        command.wrap(process_wrap::tokio::ProcessGroup::leader());
        #[cfg(windows)]
        {
            command.wrap(process_wrap::tokio::CreationFlags(CREATE_NO_WINDOW));
            command.wrap(process_wrap::tokio::JobObject);
        }
        // On Windows this also ends them when moru itself is killed.
        command.wrap(KillOnDrop);
        let child = command.spawn()?;
        let group = Group {
            #[cfg(unix)]
            id: child.id(),
            #[cfg(windows)]
            started: Instant::now(),
            child,
            ended: false,
        };
        #[cfg(unix)]
        if !groups::add(group.id) {
            return Err(io::Error::other("moru is closing"));
        }
        Ok(Tree {
            group: Some(group),
            held,
            far_end: None,
        })
    }

    pub(super) fn on_end(&mut self, end: impl FnOnce() + Send + 'static) {
        self.far_end = Some(Box::new(end));
    }

    pub(super) fn child(&mut self) -> &mut dyn ChildWrapper {
        &mut *self.group.as_mut().expect("still running").child
    }

    pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
        let group = self.group.as_mut().expect("still running");
        let status = group.child.wait().await?;
        group.done();
        Ok(status)
    }

    /// Lets a run that has answered end by itself, without waiting for it.
    pub(super) fn answered(mut self) {
        self.far_end = None;
        self.let_go(WIND_DOWN);
    }

    fn let_go(&mut self, wind_down: Duration) {
        let Some(group) = self.group.take().filter(|group| !group.ended) else {
            return;
        };
        let held = self.held.take();
        if let Some(end) = self.far_end.take() {
            end();
        }
        // Without a runtime, dropping the group ends it at once.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move {
                group.end(wind_down).await;
                drop(held);
            });
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.let_go(Duration::ZERO);
    }
}

struct Group {
    child: Box<dyn ChildWrapper>,
    /// The child forgets its own once it has ended.
    #[cfg(unix)]
    id: Option<u32>,
    #[cfg(windows)]
    started: Instant,
    ended: bool,
}

impl Group {
    fn done(&mut self) {
        self.ended = true;
        #[cfg(unix)]
        if let Some(id) = self.id {
            groups::remove(id);
        }
    }

    async fn end(mut self, wind_down: Duration) {
        if !wind_down.is_zero() && timeout(wind_down, self.child.wait()).await.is_ok() {
            return self.finish().await;
        }
        #[cfg(unix)]
        {
            let _ = self.child.signal(nix::sys::signal::Signal::SIGTERM as i32);
            let _ = timeout(PATIENCE, self.child.wait()).await;
        }
        // Windows has no such request. The sign-in is renewed right after the
        // start, so that much time passes first.
        #[cfg(windows)]
        let _ = timeout(
            (self.started + PATIENCE).saturating_duration_since(Instant::now()),
            self.child.wait(),
        )
        .await;
        self.finish().await;
    }

    /// Ends whatever is left of the group.
    async fn finish(&mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        self.done();
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.ended {
            let _ = self.child.start_kill();
            self.done();
        }
    }
}

/// The process groups that are running, for the moment moru closes.
#[cfg(unix)]
mod groups {
    use std::collections::BTreeSet;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    /// `None` once moru closes.
    static RUNNING: Mutex<Option<BTreeSet<u32>>> = Mutex::new(Some(BTreeSet::new()));

    fn running() -> MutexGuard<'static, Option<BTreeSet<u32>>> {
        RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when it is too late to run anything.
    pub(super) fn add(id: Option<u32>) -> bool {
        let mut running = running();
        let Some(running) = running.as_mut() else {
            return false;
        };
        running.extend(id);
        true
    }

    pub(super) fn remove(id: u32) {
        if let Some(running) = running().as_mut() {
            running.remove(&id);
        }
    }

    pub(super) fn close() -> BTreeSet<u32> {
        running().take().unwrap_or_default()
    }
}

/// Ends every Claude Code moru started and starts no more. For the moment
/// moru closes, when nothing else would.
pub fn stop_all() {
    // On Windows the system ends them with moru: see `KillOnDrop` above.
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, killpg};
        use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
        use nix::unistd::Pid;

        let groups: Vec<Pid> = groups::close()
            .into_iter()
            .filter_map(|id| Some(Pid::from_raw(i32::try_from(id).ok()?)))
            .collect();
        for group in &groups {
            let _ = killpg(*group, Signal::SIGTERM);
        }
        let deadline = std::time::Instant::now() + PATIENCE;
        for group in groups {
            let mine = Pid::from_raw(-group.as_raw());
            while matches!(
                waitpid(mine, Some(WaitPidFlag::WNOHANG)),
                Ok(WaitStatus::StillAlive)
            ) && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = killpg(group, Signal::SIGKILL);
        }
    }
}

/// The end of an error output, as text.
pub(super) async fn tail(mut output: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0; 1_024];
    while let Ok(read @ 1..) = output.read(&mut chunk).await {
        kept.extend_from_slice(&chunk[..read]);
        let over = kept.len().saturating_sub(TAIL);
        kept.drain(..over);
    }
    String::from_utf8_lossy(&kept).trim().to_owned()
}

/// What a short run printed.
pub(super) struct Printed {
    pub(super) status: ExitStatus,
    pub(super) out: String,
    pub(super) error: String,
}

/// Runs `command` to its end, for at most `limit`.
pub(super) async fn run(command: Command, limit: Duration) -> io::Result<Printed> {
    let mut tree = Tree::start(command, None)?;
    drop(tree.child().stdin().take());
    let mut stdout = tree.child().stdout().take().expect("piped");
    let stderr = tree.child().stderr().take().expect("piped");
    let ended = timeout(limit, async {
        let mut out = Vec::new();
        let (read, error) = tokio::join!(stdout.read_to_end(&mut out), tail(stderr));
        read?;
        Ok::<_, io::Error>(Printed {
            status: tree.wait().await?,
            out: String::from_utf8_lossy(&out).into_owned(),
            error,
        })
    })
    .await;
    ended.unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no answer in {} s", limit.as_secs()),
        ))
    })
}
