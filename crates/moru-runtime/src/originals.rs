//! While the desktop app has a translation in an instance, exports and
//! publications of jobs on that instance read it as it was before: the app
//! lends the files it replaced, and the ones it added as missing, for as long
//! as it works on such a job.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use moru_core::archive::Overlay;

static LENT: Mutex<Vec<(PathBuf, Arc<Overlay>)>> = Mutex::new(Vec::new());

/// Originals lent for one instance; returned when dropped.
pub struct Lent {
    instance: PathBuf,
    overlay: Arc<Overlay>,
}

/// Lend `overlay` to the exports and publications of jobs on the instance
/// folder `instance` until the result drops.
pub fn lend(instance: &Path, overlay: Overlay) -> Lent {
    let lent = Lent {
        instance: instance.to_owned(),
        overlay: Arc::new(overlay),
    };
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((lent.instance.clone(), lent.overlay.clone()));
    lent
}

impl Drop for Lent {
    fn drop(&mut self) {
        LENT.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(instance, overlay)| {
                *instance != self.instance || !Arc::ptr_eq(overlay, &self.overlay)
            });
    }
}

/// What is lent for the instance folder `instance` now.
pub(crate) fn lent(instance: &Path) -> Option<Arc<Overlay>> {
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(lent, _)| lent == instance)
        .map(|(_, overlay)| overlay.clone())
}
