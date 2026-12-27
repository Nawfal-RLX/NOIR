//! The window's full-screen state, as the window manager has it.
//!
//! Tauri's window layer only knows about full-screen changes it asked for itself. When the window manager makes the
//! window full screen on its own - i3's `fullscreen toggle`, a tiling manager's key binding, a button on a panel - it
//! goes on answering "not full screen", and everything in the player that goes by that answer is wrong: the button's
//! label, what Esc does (it leaves the player instead of leaving full screen), whether leaving the player also leaves
//! full screen.
//!
//! On Linux the state is therefore taken from GTK, which follows the window manager's own
//! (`_NET_WM_STATE_FULLSCREEN`): every change of it, whoever asked for it, is remembered here and told to the page as
//! the `window-fullscreen` event, and [`window_is_fullscreen`] answers from what was remembered. Elsewhere the
//! window layer's own answer is used, as before.

use tauri::AppHandle;

/// What GTK last said about the main window.
#[cfg(target_os = "linux")]
static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the main window is full screen now.
#[tauri::command]
pub fn window_is_fullscreen(window: tauri::WebviewWindow) -> bool {
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        ON.load(std::sync::atomic::Ordering::Acquire)
    }
    #[cfg(not(target_os = "linux"))]
    {
        window.is_fullscreen().unwrap_or(false)
    }
}

/// Starts telling the page whenever the window manager changes the full-screen state of the main window.
pub fn follow(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    linux::follow(app);
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

#[cfg(target_os = "linux")]
mod linux {
    use super::ON;
    use gtk::gdk::WindowState;
    use gtk::prelude::*;
    use std::sync::atomic::Ordering;
    use tauri::{AppHandle, Emitter, Manager};
    use tracing::{debug, warn};

    /// The window event the page listens to (see `onFullscreenChange` in `src/services/transport.ts`). Its payload is
    /// `true` or `false`.
    const EVENT: &str = "window-fullscreen";

    pub fn follow(app: &AppHandle) {
        let Some(window) = app.get_webview_window("main") else {
            warn!("there is no main window whose full-screen state could be followed");
            return;
        };
        let top = match window.gtk_window() {
            Ok(top) => top,
            Err(e) => {
                warn!(error = %e, "the window's full-screen state cannot be followed");
                return;
            }
        };
        if let Some(surface) = top.window() {
            ON.store(
                surface.state().contains(WindowState::FULLSCREEN),
                Ordering::Release,
            );
        }
        let app = app.clone();
        top.connect_window_state_event(move |_, event| {
            if event.changed_mask().contains(WindowState::FULLSCREEN) {
                let on = event.new_window_state().contains(WindowState::FULLSCREEN);
                ON.store(on, Ordering::Release);
                debug!(on, "the window's full-screen state changed");
                if let Err(e) = app.emit(EVENT, on) {
                    warn!(error = %e, "the page could not be told about the full-screen change");
                }
            }
            glib::Propagation::Proceed
        });
    }
}
