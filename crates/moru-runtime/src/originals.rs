//! While the desktop app has a translation in an instance, exports and
//! publications of jobs from the same source language on that instance read
//! it as it was before: the app lends the files it replaced, and the ones it
//! added as missing, for as long as it works on such a job. A job from
//! another source language reads the applied text as it is.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use moru_core::archive::Overlay;

type Key = (PathBuf, String);

static LENT: Mutex<Vec<(Key, Arc<Overlay>)>> = Mutex::new(Vec::new());

/// Originals lent for one instance and source language; returned when dropped.
pub struct Lent {
    key: Key,
    overlay: Arc<Overlay>,
}

fn key(instance: &Path, source: &str) -> Key {
    (instance.to_owned(), source.to_ascii_lowercase())
}

/// Lend `overlay` to the exports and publications of jobs translating from
/// `source` on the instance folder `instance` until the result drops.
pub fn lend(instance: &Path, source: &str, overlay: Overlay) -> Lent {
    let lent = Lent {
        key: key(instance, source),
        overlay: Arc::new(overlay),
    };
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((lent.key.clone(), lent.overlay.clone()));
    lent
}

impl Drop for Lent {
    fn drop(&mut self) {
        LENT.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, overlay)| *key != self.key || !Arc::ptr_eq(overlay, &self.overlay));
    }
}

/// What is lent for jobs translating from `source` on `instance` now.
pub(crate) fn lent(instance: &Path, source: &str) -> Option<Arc<Overlay>> {
    let wanted = key(instance, source);
    LENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(key, _)| *key == wanted)
        .map(|(_, overlay)| overlay.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_jobs_from_the_applied_source_language_read_the_originals() {
        let instance = Path::new("/instances/originals-test");
        let mut overlay = Overlay::default();
        overlay.insert("config/a.snbt".into(), Some(b"original".to_vec()));
        let held = lend(instance, "en_us", overlay);
        assert!(lent(instance, "EN_US").is_some());
        // A ko_kr → ja_jp job reads the applied Korean as its source.
        assert!(lent(instance, "ko_kr").is_none());
        assert!(lent(Path::new("/instances/other"), "en_us").is_none());
        drop(held);
        assert!(lent(instance, "en_us").is_none());
    }
}
