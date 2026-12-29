//! Filesystem monitoring.
//!
//! `notify` reports every low-level operation: copying one episode produces
//! hundreds of write events, and merely *opening* a file (the player does that
//! all the time) is an event of its own. Rescanning a library for each of them
//! would be hopeless, so this module reduces the stream in three steps:
//!
//! 1. **Filter** - events that cannot change the library (reads, permission
//!    changes, hidden/temporary files, non-video files) are dropped
//!    ([`is_relevant`], [`classify`]).
//! 2. **Map** - each remaining path is mapped to the smallest unit worth
//!    re-reading: one `Title,category` folder ([`Target::MediaFolder`]), a
//!    directory that may *contain* such folders ([`Target::Subtree`]), or - when
//!    events were lost - the whole root ([`Target::FullRescan`]).
//! 3. **Debounce** - targets are collected until they have been quiet for the
//!    configured interval ([`Coalescer`]); a covering target swallows the ones
//!    below it, so a thousand file events become one folder re-listing.
//!
//! Deciding *what changed* is the consumer's job (it compares the listing with
//! the database); a file that is still being written is held back with the
//! help of [`StabilityTracker`]. Live events can be missed (network shares, the
//! OS watch limit, a sleeping laptop), which is why the application also runs a
//! periodic reconciliation; roots that cannot be watched are reported as
//! [`WatcherEvent::Degraded`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode, CreateKind, MetadataKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use super::parser;
use super::scanner::{self, ScannedFile};

// ---------------------------------------------------------------------------
// Targets and classification
// ---------------------------------------------------------------------------

/// The smallest thing that has to be re-read after some filesystem activity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// Re-read the whole root (events were lost, or the root itself changed).
    FullRescan,
    /// A directory that may contain media folders (a grouping folder appeared,
    /// moved or vanished).
    Subtree(PathBuf),
    /// A `Title,category` folder whose content - or existence - changed.
    MediaFolder(PathBuf),
}

fn has_video_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(parser::is_video_extension)
        .unwrap_or(false)
}

/// Maps a changed path below `root` to the target that has to be re-read, or
/// `None` when the change cannot matter to the library.
///
/// `is_dir` tells whether the path is (or was) a directory; for paths that no
/// longer exist the caller guesses from the event kind or the missing extension.
pub fn classify(root: &Path, path: &Path, is_dir: bool, max_depth: u32) -> Option<Target> {
    let rel = path.strip_prefix(root).ok()?;
    let comps: Vec<&str> = rel
        .components()
        .map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    if comps.is_empty() {
        // The root itself was touched (removed, renamed, remounted).
        return Some(Target::FullRescan);
    }
    // Hidden, temporary or operating-system entries anywhere on the way are noise.
    if comps.iter().any(|c| parser::is_ignorable_name(c)) {
        return None;
    }
    if comps.iter().any(|c| scanner::is_ignored_dir(c)) {
        return None;
    }
    let limit = comps.len().min(max_depth.max(1) as usize);
    for (i, name) in comps.iter().enumerate().take(limit) {
        let last = i == comps.len() - 1;
        // A *file* whose name merely contains a comma is not a media folder.
        if last && !is_dir && has_video_extension(path) {
            break;
        }
        if parser::parse_folder_name(name).is_ok() {
            let mut folder = root.to_path_buf();
            for c in &comps[..=i] {
                folder.push(c);
            }
            if last {
                return Some(Target::MediaFolder(folder));
            }
            // Something inside the media folder: only videos and directories
            // (season folders) can change the library.
            return if is_dir || has_video_extension(path) {
                Some(Target::MediaFolder(folder))
            } else {
                None
            };
        }
    }
    // Not inside a media folder. A directory may still *hold* media folders.
    if is_dir && comps.len() < max_depth.max(1) as usize {
        return Some(Target::Subtree(path.to_path_buf()));
    }
    None
}

/// Whether an event of this kind can change what is on disk. Opening, reading
/// and permission changes are ignored: the player generates them constantly.
pub fn is_relevant(kind: &EventKind) -> bool {
    match kind {
        // A finished write is the best "the copy is done" hint there is.
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::AccessTime
            | MetadataKind::Permissions
            | MetadataKind::Ownership
            | MetadataKind::Extended,
        )) => false,
        EventKind::Other => false,
        _ => true,
    }
}

fn dir_hint(kind: &EventKind, path: &Path) -> bool {
    match kind {
        EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => true,
        EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => false,
        _ => path.is_dir() || (!path.exists() && path.extension().is_none()),
    }
}

// ---------------------------------------------------------------------------
// Debouncing
// ---------------------------------------------------------------------------

/// Collects targets and releases them once they have been quiet for a while.
/// Time is passed in, so the logic is testable without sleeping.
#[derive(Debug)]
pub struct Coalescer {
    quiet: Duration,
    /// `(root id, target) -> moment it may be released`
    pending: HashMap<(i64, Target), Instant>,
}

impl Coalescer {
    pub fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            pending: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Registers activity: the target is released once nothing else happened for
    /// the quiet period.
    pub fn push(&mut self, root: i64, target: Target, now: Instant) {
        self.push_at(root, target, now + self.quiet);
    }

    /// Registers a target that may be released at `ready_at` at the earliest.
    pub fn push_at(&mut self, root: i64, target: Target, ready_at: Instant) {
        // Covered by something that is already waiting: that one just gets later.
        let covering: Vec<(i64, Target)> = self
            .pending
            .keys()
            .filter(|(r, t)| *r == root && covers(t, &target))
            .cloned()
            .collect();
        if let Some(key) = covering.into_iter().next() {
            if let Some(at) = self.pending.get_mut(&key) {
                *at = (*at).max(ready_at);
            }
            return;
        }
        // The new target swallows everything it covers.
        let covered: Vec<(i64, Target)> = self
            .pending
            .keys()
            .filter(|(r, t)| *r == root && covers(&target, t))
            .cloned()
            .collect();
        let mut at = ready_at;
        for key in covered {
            if let Some(old) = self.pending.remove(&key) {
                at = at.max(old);
            }
        }
        self.pending.insert((root, target), at);
    }

    /// Removes and returns every target that is due, in a stable order.
    pub fn take_ready(&mut self, now: Instant) -> Vec<(i64, Target)> {
        let mut ready: Vec<(i64, Target)> = self
            .pending
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for k in &ready {
            self.pending.remove(k);
        }
        ready.sort();
        ready
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().min().copied()
    }
}

/// `outer` makes `inner` redundant.
fn covers(outer: &Target, inner: &Target) -> bool {
    match (outer, inner) {
        (Target::FullRescan, _) => true,
        (Target::Subtree(a), Target::Subtree(b) | Target::MediaFolder(b)) => b.starts_with(a),
        (Target::MediaFolder(a), Target::MediaFolder(b)) => a == b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Stability of files that are still being written
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    size: i64,
    mtime_ms: i64,
    since: Instant,
}

/// A file counts as complete when its size and modification time have not
/// changed for a while. Copy tools may preserve the original modification time,
/// so recency alone proves nothing - observing the file twice does.
#[derive(Debug, Default)]
pub struct StabilityTracker {
    seen: HashMap<String, Snapshot>,
}

impl StabilityTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the current state of `files` and returns those that are *not*
    /// stable yet (never seen before, changed since the last look, or unchanged
    /// for less than `stable_for`).
    pub fn unstable<'a>(
        &mut self,
        files: impl IntoIterator<Item = &'a ScannedFile>,
        now: Instant,
        stable_for: Duration,
    ) -> HashSet<String> {
        files
            .into_iter()
            .filter(|f| self.observe(&f.path, f.size, f.mtime_ms, now, stable_for))
            .map(|f| f.path.clone())
            .collect()
    }

    /// The same look for a folder that holds no video yet (just created, and
    /// possibly about to receive its episodes). `true` = not settled.
    pub fn folder_unsettled(
        &mut self,
        folder: &str,
        modified_ms: i64,
        now: Instant,
        stable_for: Duration,
    ) -> bool {
        // a folder and a file never share a key
        self.observe(&format!("{folder}/"), -1, modified_ms, now, stable_for)
    }

    /// Records one observation. `true` while the thing is not stable yet: never
    /// seen before, changed since the last look, or unchanged for less than
    /// `stable_for`.
    fn observe(
        &mut self,
        key: &str,
        size: i64,
        mtime_ms: i64,
        now: Instant,
        stable_for: Duration,
    ) -> bool {
        match self.seen.get(key) {
            Some(s) if s.size == size && s.mtime_ms == mtime_ms => {
                now.duration_since(s.since) < stable_for
            }
            _ => {
                self.seen.insert(
                    key.to_string(),
                    Snapshot {
                        size,
                        mtime_ms,
                        since: now,
                    },
                );
                true
            }
        }
    }

    /// Stops tracking a file (it was imported, or it vanished).
    pub fn forget(&mut self, path: &str) {
        self.seen.remove(path);
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// Drops entries nobody looked at for a long time.
    pub fn prune(&mut self, now: Instant, max_age: Duration) {
        self.seen
            .retain(|_, s| now.duration_since(s.since) < max_age);
    }
}

/// Files modified within the last `window_ms` - a cheap stand-in for the
/// stability check during bulk scans, where files are not observed twice.
pub fn recently_modified<'a>(
    files: impl IntoIterator<Item = &'a ScannedFile>,
    now_ms: i64,
    window_ms: i64,
) -> HashSet<String> {
    files
        .into_iter()
        .filter(|f| now_ms - f.mtime_ms < window_ms)
        .map(|f| f.path.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// The live watcher
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedRoot {
    pub id: i64,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct WatchConfig {
    /// Quiet period after the last event before a target is released.
    pub debounce: Duration,
    pub max_depth: u32,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(2000),
            max_depth: 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchBatch {
    pub root_id: i64,
    pub root_path: PathBuf,
    pub targets: Vec<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatcherEvent {
    Batch(WatchBatch),
    /// Live monitoring is not possible for this root. Periodic reconciliation
    /// keeps the library correct, just less promptly.
    Degraded {
        root_id: i64,
        reason: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatcherStatus {
    /// Roots that are being watched live.
    pub watching: Vec<i64>,
    pub degraded: Vec<(i64, String)>,
}

enum Command {
    SetRoots(Vec<WatchedRoot>),
    Requeue {
        root_id: i64,
        target: Target,
        after: Duration,
    },
    Raw(notify::Result<notify::Event>),
}

pub struct LibraryWatcher {
    cmd: mpsc::UnboundedSender<Command>,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    status: Arc<Mutex<WatcherStatus>>,
}

impl LibraryWatcher {
    /// Starts the watcher task. Batches and degradation notices arrive on `out`.
    pub fn start(cfg: WatchConfig, out: mpsc::UnboundedSender<WatcherEvent>) -> Self {
        let (cmd, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let status = Arc::new(Mutex::new(WatcherStatus::default()));
        let task = tokio::spawn(run(
            cfg,
            rx,
            cmd.clone(),
            out,
            cancel.clone(),
            status.clone(),
        ));
        Self {
            cmd,
            cancel,
            task: Some(task),
            status,
        }
    }

    /// Declares the complete set of roots to watch. Safe to call repeatedly: roots
    /// that are already watched are left alone, roots that previously could not be
    /// watched are tried again.
    pub fn set_roots(&self, roots: Vec<WatchedRoot>) {
        let _ = self.cmd.send(Command::SetRoots(roots));
    }

    /// Asks for `target` to be looked at again after `after` (a file was still
    /// being written when it was last examined).
    pub fn requeue(&self, root_id: i64, target: Target, after: Duration) {
        let _ = self.cmd.send(Command::Requeue {
            root_id,
            target,
            after,
        });
    }

    pub fn status(&self) -> WatcherStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn describe_watch_error(e: &notify::Error) -> String {
    let text = e.to_string();
    let limit = matches!(&e.kind, notify::ErrorKind::MaxFilesWatch)
        || text.to_lowercase().contains("no space left")
        || text.to_lowercase().contains("limit");
    if limit {
        "The operating system's limit for watched folders was reached (on Linux: fs.inotify.max_user_watches). \
         NOIR relies on periodic scans for this folder."
            .to_string()
    } else {
        format!("Live monitoring is unavailable ({text}). NOIR relies on periodic scans for this folder.")
    }
}

async fn run(
    cfg: WatchConfig,
    mut rx: mpsc::UnboundedReceiver<Command>,
    cmd_tx: mpsc::UnboundedSender<Command>,
    out: mpsc::UnboundedSender<WatcherEvent>,
    cancel: CancellationToken,
    status: Arc<Mutex<WatcherStatus>>,
) {
    let mut co = Coalescer::new(cfg.debounce);
    let mut roots: Vec<WatchedRoot> = Vec::new();
    let mut watched: HashSet<i64> = HashSet::new();
    let mut watcher: Option<RecommendedWatcher> = None;

    loop {
        let deadline = co.next_deadline();
        let sleeper = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Command::SetRoots(new_roots) => {
                        if watcher.is_none() && !new_roots.is_empty() {
                            let tx = cmd_tx.clone();
                            match notify::recommended_watcher(move |res| {
                                let _ = tx.send(Command::Raw(res));
                            }) {
                                Ok(w) => watcher = Some(w),
                                Err(e) => {
                                    let reason = describe_watch_error(&e);
                                    warn!(error = %e, "cannot start the filesystem watcher");
                                    for r in &new_roots {
                                        let _ = out.send(WatcherEvent::Degraded { root_id: r.id, reason: reason.clone() });
                                    }
                                    set_status(&status, &watched, &new_roots.iter().map(|r| (r.id, reason.clone())).collect::<Vec<_>>());
                                    roots = new_roots;
                                    continue;
                                }
                            }
                        }
                        let mut degraded: Vec<(i64, String)> = Vec::new();
                        if let Some(w) = watcher.as_mut() {
                            // roots that are gone (or moved to another path)
                            for old in roots.iter().filter(|o| !new_roots.contains(o)) {
                                if watched.remove(&old.id) {
                                    let _ = w.unwatch(&old.path);
                                }
                            }
                            for r in &new_roots {
                                if watched.contains(&r.id) {
                                    continue;
                                }
                                match w.watch(&r.path, RecursiveMode::Recursive) {
                                    Ok(()) => {
                                        info!(root = %r.path.display(), "watching library folder");
                                        watched.insert(r.id);
                                    }
                                    Err(e) => {
                                        let reason = describe_watch_error(&e);
                                        warn!(root = %r.path.display(), error = %e, "cannot watch library folder");
                                        let _ = out.send(WatcherEvent::Degraded { root_id: r.id, reason: reason.clone() });
                                        degraded.push((r.id, reason));
                                    }
                                }
                            }
                        }
                        set_status(&status, &watched, &degraded);
                        roots = new_roots;
                    }
                    Command::Requeue { root_id, target, after } => {
                        co.push_at(root_id, target, Instant::now() + after);
                    }
                    Command::Raw(Ok(event)) => handle_event(&cfg, &roots, &mut co, event),
                    Command::Raw(Err(e)) => {
                        // Events may have been lost: look at everything.
                        warn!(error = %e, "filesystem watcher error; scheduling a full rescan");
                        let now = Instant::now();
                        for r in &roots {
                            co.push(r.id, Target::FullRescan, now);
                        }
                    }
                }
            }
            _ = sleeper => {}
        }

        let ready = co.take_ready(Instant::now());
        if ready.is_empty() {
            continue;
        }
        let mut by_root: Vec<(i64, Vec<Target>)> = Vec::new();
        for (root_id, target) in ready {
            match by_root.last_mut() {
                Some((id, targets)) if *id == root_id => targets.push(target),
                _ => by_root.push((root_id, vec![target])),
            }
        }
        for (root_id, targets) in by_root {
            let Some(root) = roots.iter().find(|r| r.id == root_id) else {
                continue;
            };
            debug!(
                root = root_id,
                targets = targets.len(),
                "releasing filesystem changes"
            );
            if out
                .send(WatcherEvent::Batch(WatchBatch {
                    root_id,
                    root_path: root.path.clone(),
                    targets,
                }))
                .is_err()
            {
                return;
            }
        }
    }
    drop(watcher);
}

fn set_status(
    status: &Arc<Mutex<WatcherStatus>>,
    watched: &HashSet<i64>,
    degraded: &[(i64, String)],
) {
    if let Ok(mut s) = status.lock() {
        let mut ids: Vec<i64> = watched.iter().copied().collect();
        ids.sort_unstable();
        s.watching = ids;
        s.degraded = degraded.to_vec();
    }
}

fn handle_event(
    cfg: &WatchConfig,
    roots: &[WatchedRoot],
    co: &mut Coalescer,
    event: notify::Event,
) {
    let now = Instant::now();
    if event.need_rescan() {
        for r in roots {
            co.push(r.id, Target::FullRescan, now);
        }
        return;
    }
    if !is_relevant(&event.kind) {
        return;
    }
    for path in &event.paths {
        // The longest matching root wins when roots are nested.
        let Some(root) = roots
            .iter()
            .filter(|r| path.starts_with(&r.path))
            .max_by_key(|r| r.path.components().count())
        else {
            continue;
        };
        let is_dir = dir_hint(&event.kind, path);
        if let Some(target) = classify(&root.path, path, is_dir, cfg.max_depth) {
            debug!(path = %path.display(), ?target, "filesystem change");
            co.push(root.id, target, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::parser::{Numbering, ParseSource, ParsedEpisode};
    use notify::event::{DataChange, RenameMode};

    fn root() -> PathBuf {
        PathBuf::from("/media/library")
    }

    fn cls(rel: &str, is_dir: bool) -> Option<Target> {
        classify(&root(), &root().join(rel), is_dir, 6)
    }

    fn folder(rel: &str) -> Option<Target> {
        Some(Target::MediaFolder(root().join(rel)))
    }

    #[test]
    fn video_files_map_to_their_media_folder() {
        assert_eq!(
            cls("Cyberpunk Edgerunners,anime/S01E03.mkv", false),
            folder("Cyberpunk Edgerunners,anime")
        );
        assert_eq!(
            cls("Mr Robot,series/S2/E01.mp4", false),
            folder("Mr Robot,series")
        );
        assert_eq!(
            cls("Shows/Mr Robot,series/Season 1/E01.mkv", false),
            folder("Shows/Mr Robot,series")
        );
        // extension matching is case-insensitive
        assert_eq!(
            cls("The Matrix,movie/The.Matrix.MKV", false),
            folder("The Matrix,movie")
        );
    }

    #[test]
    fn media_folders_and_season_directories_map_to_the_media_folder() {
        assert_eq!(cls("Mr Robot,series", true), folder("Mr Robot,series"));
        assert_eq!(cls("Mr Robot,series/S2", true), folder("Mr Robot,series"));
        assert_eq!(
            cls("Mr Robot,series/Season 02/Extras", true),
            folder("Mr Robot,series")
        );
    }

    #[test]
    fn non_video_files_inside_a_media_folder_are_noise() {
        assert_eq!(cls("Show,series/S01E01.srt", false), None);
        assert_eq!(cls("Show,series/poster.jpg", false), None);
        assert_eq!(cls("Show,series/info.nfo", false), None);
    }

    #[test]
    fn hidden_temporary_and_system_entries_are_ignored() {
        assert_eq!(cls("Show,series/.S01E01.mkv.swp", false), None);
        assert_eq!(cls("Show,series/S01E01.mkv.part", false), None);
        assert_eq!(cls("Show,series/S01E01.mkv.crdownload", false), None);
        assert_eq!(cls("Show,series/~S01E01.mkv", false), None);
        assert_eq!(cls(".Trash-1000/Show,series/S01E01.mkv", false), None);
        assert_eq!(cls("@eaDir/Show,series", true), None);
        assert_eq!(cls("Show,series/@eaDir/thumb.mkv", false), None);
    }

    #[test]
    fn a_finished_download_is_noticed_through_the_rename() {
        // `x.mkv.part` -> `x.mkv`: the source is noise, the destination is a video.
        assert_eq!(cls("Show,series/S01E04.mkv.part", false), None);
        assert_eq!(cls("Show,series/S01E04.mkv", false), folder("Show,series"));
    }

    #[test]
    fn grouping_directories_become_subtrees() {
        assert_eq!(
            cls("Shows", true),
            Some(Target::Subtree(root().join("Shows")))
        );
        assert_eq!(
            cls("Shows/2024", true),
            Some(Target::Subtree(root().join("Shows/2024")))
        );
        // loose files outside media folders never matter
        assert_eq!(cls("movie.mkv", false), None);
        assert_eq!(cls("Shows/movie.mkv", false), None);
        // beyond the scan depth nothing would be found anyway
        let deep = classify(&root(), &root().join("a/b/c/d/e/f"), true, 6);
        assert_eq!(deep, None);
    }

    #[test]
    fn a_video_file_with_a_comma_in_its_name_is_not_a_media_folder() {
        assert_eq!(cls("Hello, anime.mkv", false), None);
        assert_eq!(cls("Misc/Fate, anime.mkv", false), None);
    }

    #[test]
    fn touching_the_root_itself_means_a_full_rescan() {
        assert_eq!(
            classify(&root(), &root(), true, 6),
            Some(Target::FullRescan)
        );
    }

    #[test]
    fn paths_outside_the_root_are_ignored() {
        assert_eq!(
            classify(
                &root(),
                Path::new("/elsewhere/Show,series/S01E01.mkv"),
                false,
                6
            ),
            None
        );
    }

    #[test]
    fn only_events_that_can_change_the_library_are_relevant() {
        use notify::event::{AccessKind, AccessMode, CreateKind};
        assert!(is_relevant(&EventKind::Create(CreateKind::File)));
        assert!(is_relevant(&EventKind::Remove(RemoveKind::File)));
        assert!(is_relevant(&EventKind::Modify(ModifyKind::Data(
            DataChange::Any
        ))));
        assert!(is_relevant(&EventKind::Modify(ModifyKind::Name(
            RenameMode::Both
        ))));
        assert!(is_relevant(&EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        // the player opening or reading files must never trigger rescans
        assert!(!is_relevant(&EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(!is_relevant(&EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
        assert!(!is_relevant(&EventKind::Access(AccessKind::Read)));
        assert!(!is_relevant(&EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::Permissions
        ))));
        assert!(!is_relevant(&EventKind::Modify(ModifyKind::Metadata(
            MetadataKind::AccessTime
        ))));
    }

    // --- coalescer -------------------------------------------------------

    #[test]
    fn a_burst_of_events_becomes_one_target_released_after_the_quiet_period() {
        let t0 = Instant::now();
        let mut co = Coalescer::new(Duration::from_millis(2000));
        let t = Target::MediaFolder(root().join("Show,series"));
        for i in 0..500 {
            co.push(1, t.clone(), t0 + Duration::from_millis(i * 4)); // a 2 second copy
        }
        assert_eq!(co.len(), 1);
        // still "noisy" 1.9 s after the last event
        assert!(co
            .take_ready(t0 + Duration::from_millis(1996 + 1900))
            .is_empty());
        let ready = co.take_ready(t0 + Duration::from_millis(1996 + 2001));
        assert_eq!(ready, vec![(1, t)]);
        assert!(co.is_empty());
    }

    #[test]
    fn a_covering_target_swallows_the_ones_below_it() {
        let t0 = Instant::now();
        let mut co = Coalescer::new(Duration::from_millis(100));
        let shows = root().join("Shows");
        co.push(1, Target::MediaFolder(shows.join("A,series")), t0);
        co.push(1, Target::MediaFolder(shows.join("B,series")), t0);
        co.push(1, Target::Subtree(shows.clone()), t0);
        assert_eq!(co.len(), 1);
        // further events below it only extend its quiet period
        co.push(
            1,
            Target::MediaFolder(shows.join("C,series")),
            t0 + Duration::from_millis(50),
        );
        assert_eq!(co.len(), 1);
        assert!(co.take_ready(t0 + Duration::from_millis(120)).is_empty());
        assert_eq!(
            co.take_ready(t0 + Duration::from_millis(160)),
            vec![(1, Target::Subtree(shows))]
        );

        co.push(1, Target::MediaFolder(root().join("X,movie")), t0);
        co.push(1, Target::FullRescan, t0);
        co.push(1, Target::MediaFolder(root().join("Y,movie")), t0);
        assert_eq!(co.len(), 1);
    }

    #[test]
    fn roots_are_independent_and_output_is_ordered() {
        let t0 = Instant::now();
        let mut co = Coalescer::new(Duration::from_millis(10));
        co.push(2, Target::MediaFolder(root().join("B,series")), t0);
        co.push(1, Target::MediaFolder(root().join("A,series")), t0);
        co.push(1, Target::FullRescan, t0);
        assert_eq!(co.len(), 2, "FullRescan of root 1 does not affect root 2");
        let ready = co.take_ready(t0 + Duration::from_secs(1));
        assert_eq!(ready[0], (1, Target::FullRescan));
        assert_eq!(ready[1].0, 2);
    }

    #[test]
    fn requeued_targets_wait_for_their_own_delay() {
        let t0 = Instant::now();
        let mut co = Coalescer::new(Duration::from_millis(100));
        let t = Target::MediaFolder(root().join("Show,series"));
        co.push_at(1, t.clone(), t0 + Duration::from_secs(5));
        assert!(co.take_ready(t0 + Duration::from_secs(4)).is_empty());
        assert_eq!(co.next_deadline(), Some(t0 + Duration::from_secs(5)));
        assert_eq!(co.take_ready(t0 + Duration::from_secs(5)).len(), 1);
        assert_eq!(co.next_deadline(), None);
    }

    // --- stability ---------------------------------------------------------

    fn file(path: &str, size: i64, mtime_ms: i64) -> ScannedFile {
        ScannedFile {
            path: path.into(),
            rel_path: path.into(),
            file_name: path.into(),
            size,
            mtime_ms,
            file_key: None,
            parsed: ParsedEpisode {
                season: None,
                episode: None,
                episode_end: None,
                numbering: Numbering::None,
                source: ParseSource::Fallback,
                title: None,
                is_extra: false,
            },
        }
    }

    #[test]
    fn a_file_is_stable_only_after_it_stopped_changing_for_long_enough() {
        let t0 = Instant::now();
        let stable_for = Duration::from_secs(3);
        let mut tr = StabilityTracker::new();
        let f = file("/m/Show,series/S01E01.mkv", 100, 1);

        assert!(
            tr.unstable([&f], t0, stable_for).contains(&f.path),
            "first sight is never stable"
        );
        assert!(tr
            .unstable([&f], t0 + Duration::from_secs(2), stable_for)
            .contains(&f.path));
        assert!(tr
            .unstable([&f], t0 + Duration::from_secs(3), stable_for)
            .is_empty());

        // it grows again (a second copy over the same name): the clock starts over
        let grown = file("/m/Show,series/S01E01.mkv", 200, 2);
        assert!(!tr
            .unstable([&grown], t0 + Duration::from_secs(4), stable_for)
            .is_empty());
        assert!(!tr
            .unstable([&grown], t0 + Duration::from_secs(6), stable_for)
            .is_empty());
        assert!(tr
            .unstable([&grown], t0 + Duration::from_secs(7), stable_for)
            .is_empty());
    }

    #[test]
    fn an_old_modification_time_does_not_prove_stability() {
        // `cp -p` / rsync -t keep the source's mtime while the file is still growing.
        let t0 = Instant::now();
        let mut tr = StabilityTracker::new();
        let early = file("/m/a.mkv", 10, 1_000);
        let later = file("/m/a.mkv", 5_000, 1_000);
        assert!(!tr.unstable([&early], t0, Duration::from_secs(3)).is_empty());
        assert!(!tr
            .unstable(
                [&later],
                t0 + Duration::from_secs(5),
                Duration::from_secs(3)
            )
            .is_empty());
    }

    #[test]
    fn forgetting_and_pruning_release_memory() {
        let t0 = Instant::now();
        let mut tr = StabilityTracker::new();
        let a = file("/m/a.mkv", 1, 1);
        let b = file("/m/b.mkv", 1, 1);
        tr.unstable([&a, &b], t0, Duration::from_secs(1));
        assert_eq!(tr.len(), 2);
        tr.forget(&a.path);
        assert_eq!(tr.len(), 1);
        tr.prune(t0 + Duration::from_secs(3600), Duration::from_secs(600));
        assert!(tr.is_empty());
    }

    #[test]
    fn recent_modification_is_a_cheap_instability_signal() {
        let old = file("/m/old.mkv", 1, 1_000);
        let fresh = file("/m/fresh.mkv", 1, 99_000);
        let set = recently_modified([&old, &fresh], 100_000, 3_000);
        assert!(set.contains("/m/fresh.mkv"));
        assert!(!set.contains("/m/old.mkv"));
    }

    // --- the real thing: inotify / FSEvents / ReadDirectoryChangesW ----------

    async fn next_batch(
        rx: &mut mpsc::UnboundedReceiver<WatcherEvent>,
        within: Duration,
    ) -> Option<WatchBatch> {
        match tokio::time::timeout(within, rx.recv()).await {
            Ok(Some(WatcherEvent::Batch(b))) => Some(b),
            Ok(Some(WatcherEvent::Degraded { reason, .. })) => panic!("watcher degraded: {reason}"),
            Ok(None) | Err(_) => None,
        }
    }

    #[tokio::test]
    async fn live_events_are_debounced_into_one_batch_per_media_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = scanner::normalize_root(dir.path()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = LibraryWatcher::start(
            WatchConfig {
                debounce: Duration::from_millis(300),
                max_depth: 6,
            },
            tx,
        );
        w.set_roots(vec![WatchedRoot {
            id: 7,
            path: root.clone(),
        }]);
        tokio::time::sleep(Duration::from_millis(300)).await; // let the watch be established

        // A "copy": many writes to one new episode, plus a second show.
        let show = root.join("Show,series");
        std::fs::create_dir_all(&show).unwrap();
        for i in 0..20 {
            std::fs::write(show.join("S01E01.mkv"), vec![0u8; 1000 * (i + 1)]).unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::create_dir_all(root.join("Other,movie")).unwrap();
        std::fs::write(root.join("Other,movie/Other.2020.mkv"), b"x").unwrap();
        std::fs::write(show.join("S01E01.srt"), b"subtitle").unwrap(); // noise

        // Each folder is debounced on its own, so the two may be released in separate batches.
        let mut released: Vec<PathBuf> = Vec::new();
        while released.len() < 2 {
            let batch = next_batch(&mut rx, Duration::from_secs(10))
                .await
                .expect("batches within 10 s");
            assert_eq!(batch.root_id, 7);
            for t in batch.targets {
                match t {
                    Target::MediaFolder(p) => released.push(p),
                    other => panic!("unexpected target {other:?}"),
                }
            }
        }
        released.sort();
        assert_eq!(
            released,
            vec![root.join("Other,movie"), root.join("Show,series")],
            "each folder exactly once - twenty writes must not produce twenty releases"
        );

        // nothing further arrives for the same burst
        assert!(next_batch(&mut rx, Duration::from_millis(900))
            .await
            .is_none());

        // reading a file (what the player does) is not a change
        let _ = std::fs::read(show.join("S01E01.mkv")).unwrap();
        assert!(
            next_batch(&mut rx, Duration::from_millis(900))
                .await
                .is_none(),
            "reads must not trigger scans"
        );

        // removing it is
        std::fs::remove_file(show.join("S01E01.mkv")).unwrap();
        let batch = next_batch(&mut rx, Duration::from_secs(10))
            .await
            .expect("a batch for the removal");
        assert!(batch.targets.contains(&Target::MediaFolder(show.clone())));

        let st = w.status();
        assert_eq!(st.watching, vec![7]);
        assert!(st.degraded.is_empty());
        w.shutdown().await;
    }

    #[tokio::test]
    async fn requeued_targets_come_back_after_their_delay() {
        let dir = tempfile::tempdir().unwrap();
        let root = scanner::normalize_root(dir.path()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = LibraryWatcher::start(
            WatchConfig {
                debounce: Duration::from_millis(100),
                max_depth: 6,
            },
            tx,
        );
        w.set_roots(vec![WatchedRoot {
            id: 1,
            path: root.clone(),
        }]);
        let target = Target::MediaFolder(root.join("Show,series"));
        let asked = Instant::now();
        w.requeue(1, target.clone(), Duration::from_millis(600));
        let batch = next_batch(&mut rx, Duration::from_secs(5))
            .await
            .expect("requeued batch");
        assert!(
            asked.elapsed() >= Duration::from_millis(550),
            "released too early: {:?}",
            asked.elapsed()
        );
        assert_eq!(batch.targets, vec![target]);
        w.shutdown().await;
    }

    #[tokio::test]
    async fn an_unavailable_root_is_reported_as_degraded_not_fatal() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = LibraryWatcher::start(WatchConfig::default(), tx);
        w.set_roots(vec![WatchedRoot {
            id: 3,
            path: PathBuf::from("/definitely/not/a/real/library/folder"),
        }]);
        match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Some(WatcherEvent::Degraded { root_id, reason })) => {
                assert_eq!(root_id, 3);
                assert!(reason.contains("periodic"), "{reason}");
            }
            other => panic!("expected a degraded notice, got {other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let st = w.status();
        assert!(st.watching.is_empty());
        assert_eq!(st.degraded.len(), 1);
        w.shutdown().await;
    }
}
