//! App updates. A signed release is found and downloaded in the background,
//! then installed only when the person asks and nothing a restart would cut
//! short is running.
// The portable QA host never updates itself; only the native app reads the
// update state.
#![cfg_attr(not(feature = "native"), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use moru_translate::JobControl;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{Inner, Workbench, lock};

#[cfg(feature = "native")]
mod native;
#[cfg(feature = "native")]
pub use native::Updates;

#[cfg(test)]
mod tests;

/// What a restart would cut short, the most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Blocker {
    Publishing,
    Applying,
    Translating,
    /// Other work: an export, a review, a tool, a picture or a world copy.
    Working,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    #[default]
    Idle,
    /// Known but not downloaded: the download failed and waits for the
    /// next check.
    Available,
    Downloading,
    Ready,
    /// The check itself failed.
    Error,
}

/// What the window shows of an update.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UpdateView {
    pub(crate) phase: Phase,
    pub(crate) version: Option<String>,
    /// While ready: what installing waits for.
    pub(crate) blocked: Option<Blocker>,
    pub(crate) error: Option<String>,
}

/// Work a lease alone doesn't name.
#[derive(Clone, Copy)]
pub(crate) enum Activity {
    Publishing,
    Applying,
}

#[derive(Default)]
pub(crate) struct RestartGate {
    /// Set while an update installs and the app restarts: no work starts.
    closed: AtomicBool,
    publishing: AtomicUsize,
    applying: AtomicUsize,
}

impl RestartGate {
    pub(crate) fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn count(&self, activity: Activity) -> &AtomicUsize {
        match activity {
            Activity::Publishing => &self.publishing,
            Activity::Applying => &self.applying,
        }
    }
}

/// One publication or apply, counted while it runs.
pub(crate) struct Busy {
    inner: Arc<Inner>,
    activity: Activity,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.inner
            .restart
            .count(self.activity)
            .fetch_sub(1, Ordering::SeqCst);
    }
}

/// Why a restart can't begin now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotNow {
    /// Work a restart would cut short.
    Busy(Blocker),
    /// An install already closed the gate.
    Installing,
}

/// Keeps work from starting until the app exits; dropped when installing
/// failed, it lets work start again.
pub(crate) struct Restart(Option<Arc<Inner>>);

impl Restart {
    /// Without a workbench (it failed to open) nothing can run.
    pub(crate) fn unguarded() -> Self {
        Self(None)
    }
}

impl Drop for Restart {
    fn drop(&mut self) {
        if let Some(inner) = &self.0 {
            inner.restart.closed.store(false, Ordering::SeqCst);
        }
    }
}

impl Workbench {
    pub(crate) fn busy(&self, activity: Activity) -> Busy {
        self.0
            .restart
            .count(activity)
            .fetch_add(1, Ordering::SeqCst);
        Busy {
            inner: self.0.clone(),
            activity,
        }
    }

    /// What a restart would cut short now.
    pub(crate) fn restart_blocker(&self) -> Option<Blocker> {
        self.blocker_among(&lock(&self.0.operations))
    }

    /// Close the gate unless work runs, here or in another app on the same
    /// data, or an install already closed it. Leases check the gate under the
    /// same lock, so nothing starts between this check and the exit.
    pub(crate) fn begin_restart(&self) -> Result<Restart, NotNow> {
        let operations = lock(&self.0.operations);
        if self.0.restart.closed() {
            return Err(NotNow::Installing);
        }
        if let Some(blocker) = self.blocker_among(&operations) {
            return Err(NotNow::Busy(blocker));
        }
        self.0.restart.closed.store(true, Ordering::SeqCst);
        Ok(Restart(Some(self.0.clone())))
    }

    fn blocker_among(
        &self,
        operations: &HashMap<String, Option<(Uuid, JobControl)>>,
    ) -> Option<Blocker> {
        let gate = &self.0.restart;
        blocker(
            operations
                .iter()
                .map(|(key, control)| (key.as_str(), control.is_some())),
            gate.publishing.load(Ordering::SeqCst) > 0,
            gate.applying.load(Ordering::SeqCst) > 0,
        )
        .or_else(|| self.blocker_elsewhere())
    }

    /// Work another app on the same data holds; the installer would close
    /// that app too. Asked only while this app holds no lease that locks and,
    /// under the operations lock, takes none: every lock held now is another
    /// app's.
    fn blocker_elsewhere(&self) -> Option<Blocker> {
        let held = crate::jobs::lock::held(&self.jobs_dir());
        if held.iter().any(|name| name == crate::apply::GATE) {
            Some(Blocker::Applying)
        } else {
            (!held.is_empty()).then_some(Blocker::Working)
        }
    }
}

/// `leases`: each lease's key and whether it is a run, a translation or a
/// retranslation. Keys starting with `$` (a chat turn, a sign-in) only wait
/// on a person, so a restart just ends the wait.
fn blocker<'a>(
    leases: impl IntoIterator<Item = (&'a str, bool)>,
    publishing: bool,
    applying: bool,
) -> Option<Blocker> {
    if publishing {
        return Some(Blocker::Publishing);
    }
    if applying {
        return Some(Blocker::Applying);
    }
    let mut working = false;
    for (key, runs) in leases {
        if runs {
            return Some(Blocker::Translating);
        }
        working |= !key.starts_with('$');
    }
    working.then_some(Blocker::Working)
}

/// A release build carries the updater's public key and feed. Preview and
/// development builds have neither and never look for updates.
pub fn updates_configured(plugins: &HashMap<String, Value>) -> bool {
    let Some(updater) = plugins.get("updater") else {
        return false;
    };
    let key = updater
        .get("pubkey")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty());
    let feed = updater
        .get("endpoints")
        .and_then(Value::as_array)
        .is_some_and(|feed| !feed.is_empty() && feed.iter().all(Value::is_string));
    key && feed
}
