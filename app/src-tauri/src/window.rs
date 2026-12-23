//! The one window of the app, and the tray icon that stands for it while it is
//! closed and jobs go on.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};

use moru_desktop::{DropEvent, Workbench};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, DragDropEvent, Manager, Window, WindowEvent};

const MAIN: &str = "main";
const TRAY: &str = "moru";

/// The window is closed and only its jobs are here. The window itself says so
/// some time later.
static AWAY: AtomicBool = AtomicBool::new(false);

/// Whether the person has the window in front of them.
pub fn watched(app: &AppHandle) -> bool {
    !AWAY.load(Ordering::Relaxed)
        && app
            .get_webview_window(MAIN)
            .is_some_and(|window| window.is_focused().unwrap_or(false))
}

/// Show the window, in front of whatever else is open. A click on a
/// notification and a second start come from threads of their own, and a tray
/// icon may only be touched from the main one.
pub fn bring_back(app: &AppHandle) {
    let back = app.clone();
    let asked = app.run_on_main_thread(move || {
        if let Some(window) = back.get_webview_window(MAIN) {
            AWAY.store(false, Ordering::Relaxed);
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
            #[expect(clippy::disallowed_methods, reason = "this is the main thread")]
            back.remove_tray_by_id(TRAY);
        }
    });
    if let Err(error) = asked {
        moru_core::warn!("the window did not come back: {error}");
    }
}

pub fn on_event(window: &Window, event: &WindowEvent, workbench: &Workbench) {
    match event {
        WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => workbench.drag(DropEvent::Over),
        WindowEvent::DragDrop(DragDropEvent::Leave) => workbench.drag(DropEvent::Left),
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
            workbench.dropped(paths.clone());
        }
        WindowEvent::CloseRequested { api, .. } => {
            // Without work the last window takes the app with it, as ever.
            if let Some(job) = workbench.at_work() {
                api.prevent_close();
                leave_working(window, workbench, &job);
            }
        }
        _ => {}
    }
}

/// Close the window and leave the jobs going. The tray icon has it back, and
/// so has a click on a notification or starting moru again.
fn leave_working(window: &Window, workbench: &Workbench, job: &str) {
    AWAY.store(true, Ordering::Relaxed);
    let _ = window.hide();
    let app = window.app_handle();
    // On Linux the library for it panics when the system has none.
    match catch_unwind(AssertUnwindSafe(|| show_tray(app, workbench.tray_words()))) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => moru_core::warn!("there is no tray icon: {error}"),
        Err(_) => moru_core::warn!("there is no tray icon on this system"),
    }
    workbench.tell_background(job);
}

fn show_tray(app: &AppHandle, [open, quit]: [&str; 2]) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", open, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit, true, None::<&str>)?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("moru")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        // A click opens the menu on a Mac and the window everywhere else.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => bring_back(app),
            // A run that is cut short goes on once moru starts again.
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                bring_back(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}
