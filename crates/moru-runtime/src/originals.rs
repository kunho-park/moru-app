//! While the desktop app has a job's translation in the job's instance, an
//! export or publication of that job reads the instance as it was before: the
//! app lends the files it replaced, and the ones it added as missing, for as
//! long as it works on the job.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use moru_core::archive::Overlay;

static LENT: Mutex<Vec<(PathBuf, Arc<Overlay>)>> = Mutex::new(Vec::new());

/// Originals lent for one job; returned when dropped.
pub struct Lent {
    job: PathBuf,
    overlay: Arc<Overlay>,
}

/// Lend `overlay` to the exports and publications of the job in `job_dir`
/// until the result drops.
pub fn lend(job_dir: &Path, overlay: Overlay) -> Lent {
    let lent = Lent {
        job: job_dir.to_owned(),
        overlay: Arc::new(overlay),
    };
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((lent.job.clone(), lent.overlay.clone()));
    lent
}

impl Drop for Lent {
    fn drop(&mut self) {
        LENT.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(job, overlay)| *job != self.job || !Arc::ptr_eq(overlay, &self.overlay));
    }
}

/// What is lent for the job in `job_dir` now.
pub(crate) fn lent(job_dir: &Path) -> Option<Arc<Overlay>> {
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(job, _)| job == job_dir)
        .map(|(_, overlay)| overlay.clone())
}
