//! The updater plugin's side: check, download, install and restart.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, Updater, UpdaterExt};
use tokio::time::Instant;

use super::{Blocker, NotNow, Phase, Restart, UpdateView};
use crate::{Workbench, lock};

const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// After a failed check or download.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);
/// While an update is ready, how soon the window learns what it waits for.
const BLOCKER_EVERY: Duration = Duration::from_secs(2);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// A download may be slow, never silent.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// The window's handle on updates; empty in builds that never update.
pub struct Updates(Option<Arc<Shared>>);

struct Shared {
    app: AppHandle,
    /// `None` when the workbench failed to open: then nothing can run.
    workbench: Option<Workbench>,
    view: Mutex<UpdateView>,
    /// The verified package of the ready version.
    package: Mutex<Option<(Update, Vec<u8>)>>,
    window: Mutex<Option<Channel<UpdateView>>>,
}

impl Updates {
    pub fn off() -> Self {
        Self(None)
    }

    /// Check now and every six hours; download what the feed offers.
    pub fn start(app: &AppHandle, workbench: Option<Workbench>) -> Self {
        let shared = Arc::new(Shared {
            app: app.clone(),
            workbench,
            view: Mutex::default(),
            package: Mutex::new(None),
            window: Mutex::new(None),
        });
        tauri::async_runtime::spawn(shared.clone().run());
        Self(Some(shared))
    }

    /// The update as it stands, then every change through `channel`;
    /// `None` in builds that never update.
    pub fn watch(&self, channel: Channel<UpdateView>) -> Option<UpdateView> {
        let shared = self.0.as_ref()?;
        *lock(&shared.window) = Some(channel);
        Some(shared.push())
    }

    /// Install the ready update and restart. While work a restart would cut
    /// short runs, nothing happens and the view says what it waits for.
    pub async fn install(&self) -> Result<UpdateView, String> {
        let shared = self
            .0
            .as_ref()
            .ok_or("This build does not update itself.")?;
        let restart = match shared.workbench.as_ref().map(Workbench::begin_restart) {
            Some(Ok(restart)) => restart,
            Some(Err(NotNow::Busy(_))) => return Ok(shared.push()),
            // The first install holds the gate; this one leaves it closed.
            Some(Err(NotNow::Installing)) => {
                return Err("The update is already installing.".into());
            }
            None => Restart::unguarded(),
        };
        let (update, package) = lock(&shared.package)
            .take()
            .ok_or("No downloaded update is ready.")?;
        let app = shared.app.clone();
        let (update, package, error) = tauri::async_runtime::spawn_blocking(move || {
            let _restart = restart;
            match update.install(&package) {
                // Windows never gets here: its installer takes over and
                // starts the new version.
                Ok(()) => app.restart(),
                Err(error) => {
                    // Windows hides every window before starting the
                    // installer; the failure must still be seen.
                    if cfg!(windows) {
                        reveal(&app);
                    }
                    (update, package, error.to_string())
                }
            }
        })
        .await
        .map_err(|error| error.to_string())?;
        // Kept for another try: the package itself was verified.
        *lock(&shared.package) = Some((update, package));
        Err(error)
    }
}

fn reveal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

impl Shared {
    async fn run(self: Arc<Self>) {
        let updater = self
            .app
            .updater_builder()
            .timeout(CHECK_TIMEOUT)
            .configure_client(|client| client.read_timeout(READ_TIMEOUT))
            .build();
        let updater = match updater {
            Ok(updater) => updater,
            Err(error) => {
                return self.set(UpdateView {
                    phase: Phase::Error,
                    error: Some(error.to_string()),
                    ..Default::default()
                });
            }
        };
        let mut next_check = Instant::now();
        loop {
            if Instant::now() >= next_check {
                self.check(&updater).await;
                let failed = matches!(lock(&self.view).phase, Phase::Error | Phase::Available);
                next_check = Instant::now() + if failed { RETRY_AFTER } else { CHECK_EVERY };
            }
            let ready = lock(&self.view).phase == Phase::Ready;
            if !ready {
                tokio::time::sleep_until(next_check).await;
                continue;
            }
            tokio::time::sleep_until(next_check.min(Instant::now() + BLOCKER_EVERY)).await;
            let stale = {
                let view = lock(&self.view);
                view.blocked != self.blocked(view.phase)
            };
            if stale {
                self.push();
            }
        }
    }

    async fn check(&self, updater: &Updater) {
        let update = match updater.check().await {
            Ok(Some(update)) => update,
            // The feed decides: an update it no longer offers is dropped.
            Ok(None) => {
                *lock(&self.package) = None;
                return self.set(UpdateView::default());
            }
            Err(error) => {
                // Offline: a downloaded update stays ready.
                let ready = lock(&self.view).phase == Phase::Ready;
                if !ready {
                    self.set(UpdateView {
                        phase: Phase::Error,
                        error: Some(error.to_string()),
                        ..Default::default()
                    });
                }
                return;
            }
        };
        let downloaded = lock(&self.package)
            .as_ref()
            .is_some_and(|(ready, _)| ready.version == update.version);
        if downloaded {
            return;
        }
        *lock(&self.package) = None;
        let version = Some(update.version.clone());
        self.set(UpdateView {
            phase: Phase::Downloading,
            version: version.clone(),
            ..Default::default()
        });
        match update.download(|_, _| {}, || {}).await {
            Ok(package) => {
                *lock(&self.package) = Some((update, package));
                self.set(UpdateView {
                    phase: Phase::Ready,
                    version,
                    ..Default::default()
                });
            }
            Err(error) => self.set(UpdateView {
                phase: Phase::Available,
                version,
                error: Some(error.to_string()),
                ..Default::default()
            }),
        }
    }

    /// What installing waits for, once an update is ready.
    fn blocked(&self, phase: Phase) -> Option<Blocker> {
        if phase != Phase::Ready {
            return None;
        }
        self.workbench.as_ref().and_then(Workbench::restart_blocker)
    }

    fn set(&self, view: UpdateView) {
        *lock(&self.view) = view;
        self.push();
    }

    /// Bring what installing waits for up to date and send the view.
    fn push(&self) -> UpdateView {
        let view = {
            let mut view = lock(&self.view);
            view.blocked = self.blocked(view.phase);
            view.clone()
        };
        if let Some(window) = lock(&self.window).as_ref() {
            // A reloaded window asks again.
            let _ = window.send(view.clone());
        }
        view
    }
}
