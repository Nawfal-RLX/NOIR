//! Log files and the log level.
//!
//! NOIR writes a daily log file (the last week is kept) next to its data. The
//! level is a setting and takes effect at once. Nothing secret is ever passed to
//! the logger - credentials are redacted at the HTTP layer - and
//! [`tail`] masks the stored credential again before showing lines to the user.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, reload, EnvFilter, Registry};

use crate::errors::Result;

static HANDLE: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

/// Keeps the background log writer alive; dropping it flushes the file.
pub struct LogGuard {
    _file: WorkerGuard,
}

/// Our own crates log at the chosen level, everything else at `warn`.
/// `NOIR_LOG` (an `EnvFilter` expression) replaces this for development.
fn filter(level: &str) -> EnvFilter {
    if let Ok(custom) = std::env::var("NOIR_LOG") {
        if let Ok(f) = EnvFilter::try_new(custom) {
            return f;
        }
    }
    let level = match level {
        "error" | "warn" | "info" | "debug" | "trace" => level,
        _ => "info",
    };
    EnvFilter::try_new(format!(
        "warn,noir_core={level},noir_lib={level},noir_desktop={level},noir_devserver={level}"
    ))
    .unwrap_or_else(|_| EnvFilter::new("warn"))
}

/// Starts logging to `<logs_dir>/noir.<date>.log`, and to stderr when `stderr`
/// is set. Only the first call in a process has an effect.
pub fn init(logs_dir: &Path, level: &str, stderr: bool) -> Option<LogGuard> {
    if HANDLE.get().is_some() {
        return None;
    }
    std::fs::create_dir_all(logs_dir).ok()?;
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("noir")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs_dir)
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let (filter, handle) = reload::Layer::new(filter(level));
    let file_layer = fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_target(true);
    let registry = Registry::default().with(filter).with(file_layer);
    let installed = if stderr {
        registry
            .with(fmt::layer().with_writer(std::io::stderr).with_target(false))
            .try_init()
    } else {
        registry.try_init()
    };
    if installed.is_err() {
        // somebody else (a test harness) owns the global subscriber
        return None;
    }
    let _ = HANDLE.set(handle);
    Some(LogGuard { _file: guard })
}

/// Applies a new level from Settings.
pub fn set_level(level: &str) {
    if let Some(handle) = HANDLE.get() {
        let _ = handle.reload(filter(level));
    }
}

/// The newest log file in `logs_dir`.
fn newest(logs_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs_dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("noir") && n.ends_with(".log")
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// The last `lines` lines of the newest log file (at most 2000), with `secret`
/// masked wherever it appears.
pub fn tail(logs_dir: &Path, lines: usize, secret: Option<&str>) -> Result<Vec<String>> {
    let lines = lines.clamp(1, 2000);
    let Some(path) = newest(logs_dir) else {
        return Ok(Vec::new());
    };
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    // lines are short; 512 bytes each is generous
    let window = (lines as u64 * 512).min(len);
    file.seek(SeekFrom::Start(len - window))?;
    let mut raw = Vec::with_capacity(window as usize);
    file.take(window).read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let mut all: Vec<&str> = text.lines().collect();
    if window < len && !all.is_empty() {
        all.remove(0); // a line cut in half
    }
    let start = all.len().saturating_sub(lines);
    Ok(all[start..]
        .iter()
        .map(|l| match secret.filter(|s| s.len() >= 8) {
            Some(s) => l.replace(s, "[hidden]"),
            None => (*l).to_string(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_is_short_masked_and_empty_without_logs() {
        let dir = tempfile::tempdir().unwrap();
        assert!(tail(dir.path(), 10, None).unwrap().is_empty());

        let lines: Vec<String> = (1..=100)
            .map(|i| format!("2026-11-01 INFO line {i} token=abcdef123456"))
            .collect();
        std::fs::write(dir.path().join("noir.2026-11-01.log"), lines.join("\n")).unwrap();
        std::fs::write(dir.path().join("unrelated.txt"), "x").unwrap();

        let t = tail(dir.path(), 3, Some("abcdef123456")).unwrap();
        assert_eq!(t.len(), 3);
        assert!(
            t[2].contains("line 100") && t[2].contains("[hidden]"),
            "{t:?}"
        );
        assert!(!t.iter().any(|l| l.contains("abcdef123456")));
        // asking for more than exists returns what exists
        assert_eq!(tail(dir.path(), 500, None).unwrap().len(), 100);
        // a short "secret" is not masked (it would shred ordinary text)
        assert!(tail(dir.path(), 1, Some("INFO")).unwrap()[0].contains("INFO"));
    }

    #[test]
    fn unknown_levels_fall_back_to_info() {
        // building the filter must not panic or reject anything
        for l in ["error", "warn", "info", "debug", "trace", "loud", ""] {
            let _ = filter(l);
        }
    }
}
