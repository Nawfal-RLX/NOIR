//! Filesystem locations used by the application.

use std::path::{Path, PathBuf};

/// A file with this name next to the program turns on portable mode (see [`AppPaths::portable_beside`]).
pub const PORTABLE_MARKER: &str = "noir-portable.txt";
/// Where portable mode keeps the data, beside the program.
pub const PORTABLE_DIR: &str = "NOIR-Data";

#[derive(Debug, Clone)]
pub struct AppPaths {
    /// SQLite database and other durable state.
    pub data_dir: PathBuf,
    /// Re-creatable data: downloaded artwork.
    pub cache_dir: PathBuf,
    /// Small configuration files (credentials).
    pub config_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf, config_dir: PathBuf) -> Self {
        let logs_dir = data_dir.join("logs");
        Self {
            data_dir,
            cache_dir,
            config_dir,
            logs_dir,
        }
    }

    /// Everything below one base directory (tests, dev server).
    pub fn under(base: &Path) -> Self {
        Self::new(base.join("data"), base.join("cache"), base.join("config"))
    }

    /// Portable use: when the marker file [`PORTABLE_MARKER`] sits in `exe_dir` (the folder the program
    /// runs from), everything NOIR keeps lives in `NOIR-Data` beside it, so the folder can be moved
    /// with its data, or carried on a USB stick, and nothing is left behind on the computer.
    pub fn portable_beside(exe_dir: &Path) -> Option<Self> {
        exe_dir
            .join(PORTABLE_MARKER)
            .is_file()
            .then(|| Self::under(&exe_dir.join(PORTABLE_DIR)))
    }

    /// Portable mode on Windows also keeps the web view's own profile (cookies, caches) beside the
    /// program, instead of under `%LOCALAPPDATA%`; this is that folder, or `None` outside portable
    /// mode. (WebView2 takes it from the `WEBVIEW2_USER_DATA_FOLDER` variable, which overrides the
    /// folder Tauri would otherwise choose.)
    pub fn portable_webview_dir(exe_dir: &Path) -> Option<PathBuf> {
        exe_dir
            .join(PORTABLE_MARKER)
            .is_file()
            .then(|| exe_dir.join(PORTABLE_DIR).join("webview"))
    }

    /// Conventional per-user locations for headless use (no Tauri available).
    pub fn platform_default() -> Self {
        const APP: &str = "noir";
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(target_os = "windows")]
        {
            let appdata = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or(home.clone());
            let local = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or(home);
            Self::new(
                appdata.join(APP),
                local.join(APP).join("cache"),
                appdata.join(APP).join("config"),
            )
        }
        #[cfg(target_os = "macos")]
        {
            let lib = home.join("Library");
            Self::new(
                lib.join("Application Support").join(APP),
                lib.join("Caches").join(APP),
                lib.join("Application Support").join(APP).join("config"),
            )
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let xdg = |var: &str, fallback: &str| {
                std::env::var_os(var)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .unwrap_or_else(|| home.join(fallback))
            };
            Self::new(
                xdg("XDG_DATA_HOME", ".local/share").join(APP),
                xdg("XDG_CACHE_HOME", ".cache").join(APP),
                xdg("XDG_CONFIG_HOME", ".config").join(APP),
            )
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("noir.db")
    }

    pub fn artwork_dir(&self) -> PathBuf {
        self.cache_dir.join("artwork")
    }

    /// Where a screenshot waits between being taken and being saved.
    pub fn captures_dir(&self) -> PathBuf {
        self.cache_dir.join("captures")
    }

    pub fn secrets_path(&self) -> PathBuf {
        self.config_dir.join("secrets.json")
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for d in [
            &self.data_dir,
            &self.cache_dir,
            &self.config_dir,
            &self.logs_dir,
        ] {
            std::fs::create_dir_all(d)?;
        }
        std::fs::create_dir_all(self.artwork_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_needs_the_marker_and_keeps_everything_beside_the_program() {
        let dir = tempfile::tempdir().unwrap();
        assert!(AppPaths::portable_beside(dir.path()).is_none());
        // a folder with the right name is not a marker
        std::fs::create_dir(dir.path().join(PORTABLE_MARKER)).unwrap();
        assert!(AppPaths::portable_beside(dir.path()).is_none());
        std::fs::remove_dir(dir.path().join(PORTABLE_MARKER)).unwrap();
        std::fs::write(dir.path().join(PORTABLE_MARKER), "portable").unwrap();
        let paths = AppPaths::portable_beside(dir.path()).expect("the marker is there");
        let base = dir.path().join(PORTABLE_DIR);
        for p in [
            &paths.data_dir,
            &paths.cache_dir,
            &paths.config_dir,
            &paths.logs_dir,
        ] {
            assert!(
                p.starts_with(&base),
                "{} is not under {}",
                p.display(),
                base.display()
            );
        }
    }

    #[test]
    fn the_web_view_profile_goes_beside_the_program_only_in_portable_mode() {
        let dir = tempfile::tempdir().unwrap();
        assert!(AppPaths::portable_webview_dir(dir.path()).is_none());
        std::fs::write(dir.path().join(PORTABLE_MARKER), "portable").unwrap();
        assert_eq!(
            AppPaths::portable_webview_dir(dir.path()),
            Some(dir.path().join(PORTABLE_DIR).join("webview"))
        );
    }

    #[test]
    fn derives_child_paths() {
        let p = AppPaths::under(Path::new("/tmp/x"));
        assert_eq!(p.db_path(), PathBuf::from("/tmp/x/data/noir.db"));
        assert_eq!(p.artwork_dir(), PathBuf::from("/tmp/x/cache/artwork"));
        assert_eq!(
            p.secrets_path(),
            PathBuf::from("/tmp/x/config/secrets.json")
        );
    }
}
