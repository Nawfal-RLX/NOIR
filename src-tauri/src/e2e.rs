//! Test-only remote control for the end-to-end harness (feature `e2e`, never in releases).
//!
//! With `NOIR_E2E_DIR` set, the shell watches `<dir>/cmd.js`: each time the file appears its
//! content is run in the main window and the file is removed. The script can report back through
//! the `e2e_log` command, which appends a line to `<dir>/out.log`. That is enough to drive the
//! real desktop window (navigate, call the engine, read what the page shows) from a shell script.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use tauri::{App, Manager};

fn dir() -> Option<PathBuf> {
    std::env::var_os("NOIR_E2E_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn start(app: &App) {
    let Some(dir) = dir() else {
        return;
    };
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    std::thread::spawn(move || loop {
        let file = dir.join("cmd.js");
        if let Ok(code) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            if let Err(e) = window.eval(code) {
                tracing::warn!(error = %e, "e2e: could not run the script");
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    });
}

/// `invoke('e2e_log', { message })`
#[tauri::command]
pub fn e2e_log(message: String) {
    let Some(dir) = dir() else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("out.log"))
    {
        let _ = writeln!(f, "{message}");
    }
}
