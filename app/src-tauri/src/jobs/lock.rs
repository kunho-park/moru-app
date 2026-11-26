//! The lock a process holds on a job while it works on it. Every app on the
//! same data honours it, so one app never deletes or resumes a job another
//! is still working on.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use moru_core::golden::is_link;

/// Beside the job folders, never inside one: a deletion keeps the lock while
/// it renames and removes the folder, which Windows refuses with a file open
/// inside. The name fails `safe_id`, so the job list never shows it.
const LOCKS: &str = ".locks";

/// An exclusive advisory lock on a job, released on drop.
pub(crate) struct JobLock {
    file: File,
    path: PathBuf,
}

impl JobLock {
    /// The lock of job `id` under `jobs`, or `None` while another holder has it.
    pub(crate) fn try_take(jobs: &Path, id: &str) -> io::Result<Option<Self>> {
        let dir = jobs.join(LOCKS);
        if let Err(error) = fs::create_dir(&dir)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let info = fs::symlink_metadata(&dir)?;
        if !info.is_dir() || is_link(&info) {
            return Err(io::Error::other("The job locks are not in an app folder."));
        }
        let path = dir.join(format!("{id}.lock"));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        never_follow(&mut options);
        let file = options.open(&path)?;
        let info = file.metadata()?;
        if !info.is_file() || is_link(&info) {
            return Err(io::Error::other("The job lock is not a regular file."));
        }
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file, path })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Remove the lock file of a job that is gone, then let go. Whoever opened
    /// it meanwhile finds no job folder; a file left behind is harmless.
    pub(crate) fn remove(self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The names among the locks under `jobs` that a holder has now. A free lock
/// is taken and let go at once; one that can't be opened guards nothing, as
/// for leases.
pub(crate) fn held(jobs: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(jobs.join(LOCKS)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".lock")?;
            matches!(JobLock::try_take(jobs, id), Ok(None)).then(|| id.to_owned())
        })
        .collect()
}

impl Drop for JobLock {
    fn drop(&mut self) {
        // Windows may free a lock only some time after its handle closes.
        let _ = self.file.unlock();
    }
}

#[cfg(unix)]
fn never_follow(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .mode(0o600);
}

#[cfg(windows)]
fn never_follow(options: &mut OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_OPEN_REPARSE_POINT: a link opens as itself, never its target.
    options.custom_flags(0x0020_0000);
}
