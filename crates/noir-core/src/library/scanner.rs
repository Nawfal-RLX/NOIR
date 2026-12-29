//! Filesystem scanning. Pure I/O + parsing: nothing here touches the database,
//! so the scanner can run on a blocking thread and be tested against temporary
//! directory fixtures.
//!
//! * [`scan_root`] walks a library root, finds every `Title,category` folder
//!   (descending through ordinary "grouping" directories) and lists the video
//!   files inside each one.
//! * [`scan_media_folder`] lists a single media folder; the watcher and the
//!   incremental sync use it to avoid rescanning the whole library.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use thiserror::Error;
use walkdir::WalkDir;

use super::identity;
use super::parser::{self, FolderParseError, ParsedEpisode, ParsedFolder};
use crate::models::{Category, ScanWarning};

#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Maximum directory depth, both when looking for media folders below a
    /// root and when listing files inside one media folder.
    pub max_depth: u32,
    pub follow_links: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_depth: 6,
            follow_links: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// Absolute path (valid UTF-8; other names are reported as warnings).
    pub path: String,
    /// Path relative to the media folder, always `/` separated.
    pub rel_path: String,
    pub file_name: String,
    pub size: i64,
    pub mtime_ms: i64,
    /// Filesystem identity (`dev:inode` on Unix) used to follow renames/moves.
    pub file_key: Option<String>,
    pub parsed: ParsedEpisode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFolder {
    pub path: String,
    pub name: String,
    pub parsed: ParsedFolder,
    pub files: Vec<ScannedFile>,
    /// When anything inside the folder (the folder itself or a sub-folder) last
    /// changed, in milliseconds. A folder that was only just created - and may be
    /// about to receive its episodes - is recognised by this.
    pub modified_ms: i64,
}

impl ScannedFolder {
    pub fn category(&self) -> Category {
        self.parsed.category
    }
}

#[derive(Debug, Default)]
pub struct RootScan {
    pub folders: Vec<ScannedFolder>,
    pub warnings: Vec<ScanWarning>,
    pub dirs_visited: u32,
    pub files_seen: u32,
}

#[derive(Debug, Clone)]
pub struct ScanTick {
    pub folders: u32,
    pub files: u32,
    pub current: String,
}

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("the library folder is not accessible: {0}")]
    RootUnavailable(String),
    #[error("the scan was cancelled")]
    Cancelled,
}

fn is_cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn warn(path: &Path, message: impl Into<String>) -> ScanWarning {
    ScanWarning {
        path: path.to_string_lossy().into_owned(),
        message: message.into(),
    }
}

/// Directories that never contain library content.
pub(crate) fn is_ignored_dir(name: &str) -> bool {
    parser::is_ignorable_name(name)
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "@eadir"
                | "$recycle.bin"
                | "system volume information"
                | "lost+found"
                | ".git"
                | "node_modules"
                | "#recycle"
        )
}

fn mtime_ms(md: &fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Walks `root`, returning every categorised media folder and its video files.
///
/// The callback is invoked after each media folder so callers can publish
/// progress; it must be cheap.
pub fn scan_root(
    root: &Path,
    opts: &ScanOptions,
    cancel: &AtomicBool,
    on_tick: &mut dyn FnMut(&ScanTick),
) -> Result<RootScan, ScanError> {
    let root_md = fs::metadata(root).map_err(|e| ScanError::RootUnavailable(e.to_string()))?;
    if !root_md.is_dir() {
        return Err(ScanError::RootUnavailable("not a directory".into()));
    }
    // Make sure it is listable at all (permissions) before reporting success.
    fs::read_dir(root).map_err(|e| ScanError::RootUnavailable(e.to_string()))?;

    let mut out = RootScan::default();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<(PathBuf, u32)> = vec![(root.to_path_buf(), 0)];
    if let Ok(c) = fs::canonicalize(root) {
        visited.insert(c);
    }

    while let Some((dir, depth)) = stack.pop() {
        if is_cancelled(cancel) {
            return Err(ScanError::Cancelled);
        }
        out.dirs_visited += 1;
        let entries = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                out.warnings
                    .push(warn(&dir, format!("Cannot read folder: {e}")));
                continue;
            }
        };
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                out.warnings
                    .push(warn(&path, "Name is not valid UTF-8 and was skipped"));
                continue;
            };
            if is_ignored_dir(&name) {
                continue;
            }
            // `metadata` follows symlinks; broken links simply fail here.
            let Ok(md) = fs::metadata(&path) else {
                continue;
            };
            if md.is_dir() {
                children.push((name, path));
            } else if parser::is_video_file(&path) {
                out.files_seen += 1; // loose file next to media folders: counted, never imported
            }
        }
        children.sort_by_key(|c| c.0.to_lowercase());
        // Reverse so that popping from the stack yields alphabetical order.
        let mut grouping: Vec<(PathBuf, u32)> = Vec::new();
        for (name, path) in children {
            match parser::parse_folder_name(&name) {
                Ok(parsed) => {
                    if let Ok(c) = fs::canonicalize(&path) {
                        if !visited.insert(c) {
                            out.warnings.push(warn(
                                &path,
                                "Skipped: this folder was already scanned through another link",
                            ));
                            continue;
                        }
                    }
                    let folder = scan_media_folder_inner(
                        &path,
                        name,
                        parsed,
                        opts,
                        cancel,
                        &mut out.warnings,
                    )?;
                    out.files_seen += folder.files.len() as u32;
                    out.folders.push(folder);
                    on_tick(&ScanTick {
                        folders: out.folders.len() as u32,
                        files: out.files_seen,
                        current: path.to_string_lossy().into_owned(),
                    });
                }
                Err(FolderParseError::NoSeparator) => {
                    if depth + 1 < opts.max_depth {
                        if let Ok(c) = fs::canonicalize(&path) {
                            if !visited.insert(c) {
                                continue;
                            }
                        }
                        grouping.push((path, depth + 1));
                    }
                }
                Err(other) => {
                    out.warnings.push(warn(&path, other.describe()));
                }
            }
        }
        grouping.reverse();
        stack.extend(grouping);
    }
    Ok(out)
}

/// Lists the video files of one media folder (`path` must be a `Title,category` directory).
pub fn scan_media_folder(
    path: &Path,
    opts: &ScanOptions,
) -> Result<(ScannedFolder, Vec<ScanWarning>), ScanError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ScanError::RootUnavailable("folder name is not valid UTF-8".into()))?
        .to_string();
    let parsed =
        parser::parse_folder_name(&name).map_err(|e| ScanError::RootUnavailable(e.describe()))?;
    if !fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) {
        return Err(ScanError::RootUnavailable(format!(
            "{} is not a directory",
            path.display()
        )));
    }
    let mut warnings = Vec::new();
    let cancel = AtomicBool::new(false);
    let folder = scan_media_folder_inner(path, name, parsed, opts, &cancel, &mut warnings)?;
    Ok((folder, warnings))
}

fn scan_media_folder_inner(
    path: &Path,
    name: String,
    parsed: ParsedFolder,
    opts: &ScanOptions,
    cancel: &AtomicBool,
    warnings: &mut Vec<ScanWarning>,
) -> Result<ScannedFolder, ScanError> {
    let mut files = Vec::new();
    let mut modified_ms = 0i64;
    let walker = WalkDir::new(path)
        .follow_links(opts.follow_links)
        .max_depth(opts.max_depth as usize)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            match e.file_name().to_str() {
                Some(n) => !(e.file_type().is_dir() && is_ignored_dir(n)),
                None => true,
            }
        });
    for (i, entry) in walker.enumerate() {
        if i % 256 == 0 && is_cancelled(cancel) {
            return Err(ScanError::Cancelled);
        }
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                let p = err.path().unwrap_or(path);
                warnings.push(warn(p, format!("Cannot read: {err}")));
                continue;
            }
        };
        if entry.file_type().is_dir() {
            if let Ok(md) = entry.metadata() {
                modified_ms = modified_ms.max(mtime_ms(&md));
            }
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let file_path = entry.path();
        if !parser::is_video_file(file_path) {
            continue;
        }
        let Some(abs) = file_path.to_str() else {
            warnings.push(warn(file_path, "Name is not valid UTF-8 and was skipped"));
            continue;
        };
        let md = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                warnings.push(warn(file_path, format!("Cannot read file details: {e}")));
                continue;
            }
        };
        let rel = file_path.strip_prefix(path).unwrap_or(file_path);
        let comps = parser::components_of(rel);
        let comp_refs: Vec<&str> = comps.iter().map(String::as_str).collect();
        let parsed_ep = parser::parse_episode(&comp_refs, parsed.category);
        files.push(ScannedFile {
            path: abs.to_string(),
            rel_path: comps.join("/"),
            file_name: comps.last().cloned().unwrap_or_default(),
            size: md.len() as i64,
            mtime_ms: mtime_ms(&md),
            file_key: identity::file_identity(file_path, &md),
            parsed: parsed_ep,
        });
    }
    Ok(ScannedFolder {
        path: path.to_string_lossy().into_owned(),
        name,
        parsed,
        files,
        modified_ms,
    })
}

/// Canonical, absolute form used for stored root paths and shown by the folder chooser.
///
/// On Windows `std::fs::canonicalize` answers in the "verbatim" form, `\\?\C:\Movies` (and
/// `\\?\UNC\server\share\Movies` for a network share). That is not what the person typed or sees in
/// Explorer, it would make one folder look like two (`C:\Movies` and `\\?\C:\Movies` compare
/// unequal), and it does not accept `/` as a separator. `dunce` gives the ordinary form whenever it
/// names the same place, and the verbatim one only when it must (names Windows would misread).
/// Everywhere else this is plain `canonicalize`.
pub fn normalize_root(path: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::library::parser::Numbering;
    use std::fs::{create_dir_all, write};

    pub(crate) fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            create_dir_all(parent).unwrap();
        }
        write(p, b"not really a video").unwrap();
    }

    /// The tree from the specification plus assorted noise.
    pub(crate) fn spec_tree(root: &Path) {
        for f in [
            "Cyberpunk Edgerunners,anime/S01E01.mkv",
            "Cyberpunk Edgerunners,anime/S01E02.mkv",
            "Cyberpunk Edgerunners,anime/S01E03.mkv",
            "Cyberpunk Edgerunners,anime/S2/S02E01.mkv",
            "Cyberpunk Edgerunners,anime/S2/S02E02.mkv",
            "Cyberpunk Edgerunners,anime/S2/S02E03.mkv",
            "Demon Slayer - Mugen Train,anime-movie/Demon.Slayer.Mugen.Train.mkv",
            "The Matrix (1999),movie/The.Matrix.1999.mkv",
            "mr.robot,series/S01E01.mkv",
            "mr.robot,series/S01E02.mkv",
            "mr.robot,series/S2/S02E01.mkv",
            "mr.robot,series/S2/S02E02.mkv",
        ] {
            touch(root, f);
        }
        create_dir_all(root.join("Seitokai ni mo Ana wa Aru,anime")).unwrap();
    }

    fn scan(root: &Path) -> RootScan {
        let cancel = AtomicBool::new(false);
        scan_root(root, &ScanOptions::default(), &cancel, &mut |_| {}).unwrap()
    }

    #[test]
    fn finds_every_documented_folder_and_nested_season_directories() {
        let dir = tempfile::tempdir().unwrap();
        spec_tree(dir.path());
        let scan = scan(dir.path());
        let names: Vec<&str> = scan.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(scan.folders.len(), 5, "{names:?}");

        let cp = scan
            .folders
            .iter()
            .find(|f| f.parsed.title == "Cyberpunk Edgerunners")
            .unwrap();
        assert_eq!(cp.parsed.category, Category::Anime);
        assert_eq!(cp.files.len(), 6);
        let s2: Vec<_> = cp
            .files
            .iter()
            .filter(|f| f.rel_path.starts_with("S2/"))
            .collect();
        assert_eq!(s2.len(), 3);
        assert!(
            s2.iter().all(|f| f.parsed.season == Some(2)),
            "S2 directory must not become a show"
        );
        assert!(scan.folders.iter().all(|f| f.parsed.title != "S2"));

        let seitokai = scan
            .folders
            .iter()
            .find(|f| f.parsed.title.starts_with("Seitokai"))
            .unwrap();
        assert!(
            seitokai.files.is_empty(),
            "an empty show folder is still reported"
        );

        let matrix = scan
            .folders
            .iter()
            .find(|f| f.parsed.title == "The Matrix")
            .unwrap();
        assert_eq!(matrix.parsed.year, Some(1999));
        assert_eq!(matrix.files.len(), 1);

        let mr = scan
            .folders
            .iter()
            .find(|f| f.parsed.title == "Mr Robot")
            .unwrap();
        assert_eq!(mr.parsed.category, Category::Series);
        assert_eq!(
            mr.files
                .iter()
                .filter(|f| f.parsed.season == Some(2))
                .count(),
            2
        );
    }

    #[test]
    fn ignores_noise_and_reports_unknown_categories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, "Show,series/S01E01.mkv");
        touch(root, "Show,series/S01E01.srt");
        touch(root, "Show,series/.DS_Store");
        touch(root, "Show,series/Thumbs.db");
        touch(root, "Show,series/notes.txt");
        touch(root, "Show,series/S01E02.mkv.part");
        touch(root, "Show,series/._S01E03.mkv");
        touch(root, "Show,series/@eaDir/S01E09.mkv");
        touch(root, "Docs,documentary/a.mkv");
        touch(root, "random loose file.mkv");
        let scan = scan(root);
        assert_eq!(scan.folders.len(), 1);
        assert_eq!(
            scan.folders[0].files.len(),
            1,
            "{:?}",
            scan.folders[0].files
        );
        assert!(
            scan.warnings
                .iter()
                .any(|w| w.message.contains("documentary")),
            "{:?}",
            scan.warnings
        );
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        for (i, ext) in ["MKV", "Mp4", "AVI", "mov", "WEBM", "m4v", "TS"]
            .iter()
            .enumerate()
        {
            touch(dir.path(), &format!("Shows,series/S01E0{}.{ext}", i + 1));
        }
        assert_eq!(scan(dir.path()).folders[0].files.len(), 7);
    }

    #[test]
    fn descends_through_grouping_directories() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "Anime/Winter 2024/Frieren,anime/S01E01.mkv");
        touch(dir.path(), "Films/Heat (1995),movie/Heat.1995.mkv");
        let scan = scan(dir.path());
        let mut titles: Vec<_> = scan
            .folders
            .iter()
            .map(|f| f.parsed.title.clone())
            .collect();
        titles.sort();
        assert_eq!(titles, vec!["Frieren", "Heat"]);
    }

    #[test]
    fn media_folder_scan_lists_a_single_folder() {
        let dir = tempfile::tempdir().unwrap();
        spec_tree(dir.path());
        let (folder, warnings) =
            scan_media_folder(&dir.path().join("mr.robot,series"), &ScanOptions::default())
                .unwrap();
        assert!(warnings.is_empty());
        assert_eq!(folder.files.len(), 4);
        assert!(folder
            .files
            .iter()
            .all(|f| f.parsed.numbering == Numbering::Season));
    }

    #[test]
    fn missing_root_is_an_error_not_an_empty_library() {
        let cancel = AtomicBool::new(false);
        let r = scan_root(
            Path::new("/definitely/not/here"),
            &ScanOptions::default(),
            &cancel,
            &mut |_| {},
        );
        assert!(matches!(r, Err(ScanError::RootUnavailable(_))));
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        spec_tree(dir.path());
        let cancel = AtomicBool::new(true);
        let r = scan_root(dir.path(), &ScanOptions::default(), &cancel, &mut |_| {});
        assert!(matches!(r, Err(ScanError::Cancelled)));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_do_not_hang_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "Show,series/S01E01.mkv");
        std::os::unix::fs::symlink(dir.path(), dir.path().join("Show,series/loop")).unwrap();
        let scan = scan(dir.path());
        assert_eq!(scan.folders.len(), 1);
    }

    #[test]
    fn file_identity_survives_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "Show,series/S01E01.mkv");
        let before = scan(dir.path()).folders[0].files[0].file_key.clone();
        fs::rename(
            crate::testutil::join_rel(dir.path(), "Show,series/S01E01.mkv"),
            crate::testutil::join_rel(dir.path(), "Show,series/Show - S01E01 - Pilot.mkv"),
        )
        .unwrap();
        let after = scan(dir.path()).folders[0].files[0].file_key.clone();
        assert!(before.is_some());
        assert_eq!(before, after);
    }
}
