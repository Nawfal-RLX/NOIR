//! Turns what is on disk into library content.
//!
//! One routine does the thinking for every route into the library - the first
//! import, a manual rescan, "Update New Episodes", the file watcher, the periodic
//! reconciliation and the *Import* button on a toast: [`Importer::process_folder`].
//! It compares one scanned folder with the database and then, depending on the
//! [`Policy`] and the user's settings, imports it, remembers it as a pending
//! discovery, or leaves it alone. In every case renames, moves, vanished and
//! returning files are reconciled silently, and files that are still being copied
//! are held back until they settle.
//!
//! Nothing here deletes anything: files and folders that disappear are marked
//! missing, so history, favourites and metadata survive an unplugged drive.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Notify;
use tracing::{debug, warn};

use crate::config::{Settings, SettingsStore};
use crate::database::repo::media;
use crate::database::repo::roots::{self, RootRow};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::library::discovery::{self, Action, Detected, Detection};
use crate::library::organizer::{self, ApplyOptions, FolderApply, FolderPlan};
use crate::library::scanner::{self, ScanError, ScanOptions, ScanTick, ScannedFile, ScannedFolder};
use crate::library::watcher::{self, StabilityTracker, Target};
use crate::models::{DiscoveryEvent, DiscoveryKind, ScanWarning};
use crate::services::events::{Event, EventBus};
use crate::util::{now_ms, now_secs};

// ---------------------------------------------------------------------------
// Policy and stability
// ---------------------------------------------------------------------------

/// Who asked, and therefore what may be imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// An explicit user action (first import, "Rescan", the Import button): every
    /// new item and episode on disk is imported, whatever the toggles say.
    Everything,
    /// A synchronisation the user confirmed: only the checked kinds are imported.
    Selected { new_media: bool, new_episodes: bool },
    /// Background monitoring: the "Update …" toggles and "Automatic import"
    /// decide; what needs a decision becomes a pending discovery.
    Automatic,
}

enum Verdict {
    Import { notify: bool },
    Ask { notify: bool },
    Leave,
}

fn verdict(policy: Policy, kind: DiscoveryKind, settings: &Settings) -> Verdict {
    match policy {
        Policy::Everything => Verdict::Import { notify: false },
        Policy::Selected {
            new_media,
            new_episodes,
        } => {
            let wanted = match kind {
                DiscoveryKind::NewMedia => new_media,
                DiscoveryKind::NewEpisodes => new_episodes,
            };
            if wanted {
                Verdict::Import { notify: false }
            } else {
                Verdict::Leave
            }
        }
        Policy::Automatic => match discovery::decide(kind, settings) {
            Action::Skip => Verdict::Leave,
            Action::Ask { notify } => Verdict::Ask { notify },
            Action::Import { notify } => Verdict::Import { notify },
        },
    }
}

/// How to tell whether a new file is still being written.
pub enum Stability<'a> {
    /// Everything on disk is complete (explicit imports, tests).
    Settled,
    /// Files modified within the window may still be growing. A single look is all a
    /// bulk scan gets, so recency is the best evidence it has.
    RecentlyModified { now_ms: i64, window_ms: i64 },
    /// Files are observed over time; one that has not changed for `stable_for` is done.
    Observed {
        tracker: &'a mut StabilityTracker,
        stable_for: Duration,
    },
}

impl Stability<'_> {
    /// Whether a folder without any video was changed so recently that its
    /// episodes may still be on their way.
    pub fn folder_unsettled(&mut self, folder: &ScannedFolder) -> bool {
        match self {
            Stability::Settled => false,
            Stability::RecentlyModified { now_ms, window_ms } => {
                *now_ms - folder.modified_ms < *window_ms
            }
            Stability::Observed {
                tracker,
                stable_for,
            } => tracker.folder_unsettled(
                &folder.path,
                folder.modified_ms,
                Instant::now(),
                *stable_for,
            ),
        }
    }

    pub fn unstable<'f>(
        &mut self,
        files: impl IntoIterator<Item = &'f ScannedFile>,
    ) -> HashSet<String> {
        match self {
            Stability::Settled => HashSet::new(),
            Stability::RecentlyModified { now_ms, window_ms } => {
                watcher::recently_modified(files, *now_ms, *window_ms)
            }
            Stability::Observed {
                tracker,
                stable_for,
            } => tracker.unstable(files, Instant::now(), *stable_for),
        }
    }
}

/// The stability rule for scans that look at the library once.
pub fn bulk_stability(settings: &Settings) -> Stability<'static> {
    Stability::RecentlyModified {
        now_ms: now_ms(),
        window_ms: i64::from(settings.performance.file_stable_ms),
    }
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FolderOutcome {
    /// Nothing new (housekeeping may still have happened).
    #[default]
    Unchanged,
    /// A new item entered the library.
    ImportedMedia,
    /// New episodes (or files) were added to an item that already existed.
    ImportedEpisodes,
    /// Waiting for the user: a pending discovery was recorded.
    Pending,
    /// New content exists but the matching setting / operation is off.
    Left,
    /// New content covered by an ignore decision.
    Ignored,
    /// New, but every file is still being written.
    Deferred,
}

#[derive(Debug, Clone, Default)]
pub struct FolderReport {
    pub path: String,
    pub media_id: Option<i64>,
    pub outcome: FolderOutcome,
    /// What changed in the library, when anything was written.
    pub apply: Option<FolderApply>,
    /// Files held back because they are still being written.
    pub unstable: u32,
    pub discovery_id: Option<i64>,
}

/// Totals over many folders.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub folders: u32,
    pub items_created: u32,
    pub items_updated: u32,
    pub items_missing: u32,
    pub episodes_added: u32,
    pub files_added: u32,
    pub files_moved: u32,
    pub files_restored: u32,
    pub files_missing: u32,
    pub unassigned_files: u32,
    pub pending: u32,
    pub left: u32,
    pub ignored: u32,
    pub deferred: u32,
    pub failed: u32,
    /// Items whose data changed.
    pub changed_media: BTreeSet<i64>,
    /// Items created or given new episodes by this run (the ones worth matching).
    pub imported_media: BTreeSet<i64>,
    /// Items that already existed and were given new episodes by this run.
    pub grown_media: BTreeSet<i64>,
}

impl Tally {
    pub fn add(&mut self, r: &FolderReport) {
        self.folders += 1;
        if let Some(a) = &r.apply {
            self.episodes_added += a.new_episodes;
            self.files_added += a.new_files;
            self.files_moved += a.moved_files;
            self.files_restored += a.restored_files;
            self.files_missing += a.missing_files;
            self.unassigned_files += a.unassigned_files;
            if a.created {
                self.items_created += 1;
            }
            if a.changed() {
                self.changed_media.insert(a.media_id);
                if !a.created {
                    self.items_updated += 1;
                }
            }
            if a.created || a.new_episodes > 0 {
                self.imported_media.insert(a.media_id);
            }
            if !a.created && a.new_episodes > 0 {
                self.grown_media.insert(a.media_id);
            }
        }
        match r.outcome {
            FolderOutcome::Pending => self.pending += 1,
            FolderOutcome::Left => self.left += 1,
            FolderOutcome::Ignored => self.ignored += 1,
            FolderOutcome::Deferred => self.deferred += 1,
            _ => {}
        }
    }

    pub fn merge(&mut self, other: &Tally) {
        self.folders += other.folders;
        self.items_created += other.items_created;
        self.items_updated += other.items_updated;
        self.items_missing += other.items_missing;
        self.episodes_added += other.episodes_added;
        self.files_added += other.files_added;
        self.files_moved += other.files_moved;
        self.files_restored += other.files_restored;
        self.files_missing += other.files_missing;
        self.unassigned_files += other.unassigned_files;
        self.pending += other.pending;
        self.left += other.left;
        self.ignored += other.ignored;
        self.deferred += other.deferred;
        self.failed += other.failed;
        self.changed_media.extend(&other.changed_media);
        self.imported_media.extend(&other.imported_media);
        self.grown_media.extend(&other.grown_media);
    }

    /// Something in the library changed.
    pub fn changed(&self) -> bool {
        !self.changed_media.is_empty() || self.items_missing > 0 || self.items_created > 0
    }
}

#[derive(Debug, Clone, Default)]
pub struct RootProgress {
    pub folders_discovered: u32,
    pub files_discovered: u32,
    pub folders_processed: u32,
    pub folders_total: u32,
    /// Problems met so far (unreadable folders, folders that could not be imported).
    pub warnings: u32,
    pub current: Option<String>,
    pub tally: Tally,
}

/// Cancellation and progress reporting for a root scan.
pub struct RootRun<'a> {
    pub cancel: Arc<AtomicBool>,
    pub on_progress: Option<&'a (dyn Fn(&RootProgress) + Send + Sync)>,
}

impl<'a> RootRun<'a> {
    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self {
            cancel,
            on_progress: None,
        }
    }

    pub fn with_progress(mut self, f: &'a (dyn Fn(&RootProgress) + Send + Sync)) -> Self {
        self.on_progress = Some(f);
        self
    }

    fn report(&self, p: &RootProgress) {
        if let Some(f) = self.on_progress {
            f(p);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Default for RootRun<'_> {
    fn default() -> Self {
        Self::new(Arc::new(AtomicBool::new(false)))
    }
}

#[derive(Debug, Clone, Default)]
pub struct RootOutcome {
    /// The root could be read. When it cannot (unplugged drive, permissions) its
    /// items are marked missing instead.
    pub available: bool,
    pub folders: u32,
    pub files: u32,
    pub tally: Tally,
    pub warnings: Vec<ScanWarning>,
    /// Folders with files that were still being written; look at them again later.
    pub unsettled: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct BatchOutcome {
    pub tally: Tally,
    pub requeue: Vec<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub media_id: Option<i64>,
    pub created: bool,
    pub episodes_added: u32,
    pub files_added: u32,
}

// ---------------------------------------------------------------------------
// The importer
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Importer {
    db: Db,
    settings: Arc<SettingsStore>,
    events: EventBus,
    /// Wakes the metadata worker: there may be something new to match.
    poke: Arc<Notify>,
}

impl Importer {
    pub fn new(db: Db, settings: Arc<SettingsStore>, events: EventBus, poke: Arc<Notify>) -> Self {
        Self {
            db,
            settings,
            events,
            poke,
        }
    }

    pub fn scan_options(&self) -> ScanOptions {
        ScanOptions {
            max_depth: self.settings.get().performance.max_scan_depth,
            follow_links: true,
        }
    }

    // --- one folder ---------------------------------------------------------

    /// Reconciles one scanned media folder with the library; see the module docs.
    pub async fn process_folder(
        &self,
        root_id: i64,
        folder: &ScannedFolder,
        policy: Policy,
        stability: &mut Stability<'_>,
    ) -> Result<FolderReport> {
        let settings = self.settings.get();
        let (plan, detected, unstable) = {
            let mut conn = self.db.pool().acquire().await?;
            let plan = organizer::plan_folder(&mut conn, root_id, folder).await?;
            // only files the library has not seen yet need the "still copying?" check
            let unstable = stability.unstable(plan.new_files.iter().map(|&i| &folder.files[i]));
            let detected =
                discovery::detect_with_plan(&mut conn, root_id, folder, &plan, &unstable).await?;
            (plan, detected, unstable)
        };
        let mut report = FolderReport {
            path: folder.path.clone(),
            media_id: plan.media_id,
            unstable: unstable.len() as u32,
            ..FolderReport::default()
        };

        // A show without a single episode is still a show and can be imported. But a
        // folder that was only just created is probably about to receive its files:
        // give it a moment instead of announcing (or importing) an empty one.
        if plan.media_id.is_none() && folder.files.is_empty() && stability.folder_unsettled(folder)
        {
            report.outcome = FolderOutcome::Deferred;
            return Ok(report);
        }

        let ignored = matches!(detected, Detected::Ignored);
        match detected {
            Detected::Nothing | Detected::Ignored => {
                // Whatever was pending for this folder is settled - unless the only
                // reason nothing shows is that files are still being copied.
                if unstable.is_empty() {
                    discovery::resolve_folder(&self.db, &folder.path, "obsolete").await?;
                }
                report.apply = self.housekeeping(root_id, folder, &plan, &unstable).await?;
                report.outcome = if ignored {
                    FolderOutcome::Ignored
                } else {
                    FolderOutcome::Unchanged
                };
            }
            Detected::Found(found) => match verdict(policy, found.kind, &settings) {
                Verdict::Leave => {
                    report.apply = self.housekeeping(root_id, folder, &plan, &unstable).await?;
                    report.outcome = FolderOutcome::Left;
                }
                Verdict::Ask { notify } => {
                    report.apply = self.housekeeping(root_id, folder, &plan, &unstable).await?;
                    let rec = discovery::record(&self.db, &found).await?;
                    report.discovery_id = Some(rec.id);
                    report.outcome = FolderOutcome::Pending;
                    // one toast per discovery - again only when more files arrive
                    if notify && (rec.created || rec.grew) {
                        let dto = discovery::get(&self.db, rec.id).await?;
                        discovery::mark_notified(&self.db, rec.id).await?;
                        self.events.emit(Event::Discovery(DiscoveryEvent {
                            discovery: dto,
                            auto_imported: false,
                            notify: true,
                            episodes_added: 0,
                        }));
                    }
                }
                Verdict::Import { notify } => {
                    self.import_found(
                        root_id,
                        folder,
                        &plan,
                        &unstable,
                        &found,
                        notify,
                        &mut report,
                    )
                    .await?;
                }
            },
        }
        Ok(report)
    }

    /// Imports what [`discovery::detect_with_plan`] found.
    #[allow(clippy::too_many_arguments)]
    async fn import_found(
        &self,
        root_id: i64,
        folder: &ScannedFolder,
        plan: &FolderPlan,
        unstable: &HashSet<String>,
        found: &Detection,
        notify: bool,
        report: &mut FolderReport,
    ) -> Result<()> {
        if plan.media_id.is_none()
            && !folder.files.is_empty()
            && unstable.len() >= folder.files.len()
        {
            // A brand-new folder whose every file is still being copied: creating an
            // empty item now would show a movie nobody can play yet.
            report.outcome = FolderOutcome::Deferred;
            return Ok(());
        }
        // A toast needs something to point at.
        let recorded = if notify {
            Some(discovery::record(&self.db, found).await?)
        } else {
            None
        };
        let mut skip = unstable.clone();
        skip.extend(self.ignored_paths(folder, found.kind).await?);
        let opts = ApplyOptions {
            create_items: true,
            add_new_files: true,
            flag_new_episodes: true,
            skip_paths: skip,
            now: now_secs(),
        };
        let Some(applied) = organizer::apply_folder(&self.db, root_id, folder, &opts).await? else {
            return Ok(());
        };
        report.media_id = Some(applied.media_id);
        report.outcome = if applied.created {
            FolderOutcome::ImportedMedia
        } else if applied.new_files > 0 || applied.new_episodes > 0 {
            FolderOutcome::ImportedEpisodes
        } else {
            FolderOutcome::Unchanged
        };
        discovery::resolve_folder(&self.db, &folder.path, "imported").await?;
        if let Some(rec) = recorded {
            let dto = discovery::get(&self.db, rec.id).await?;
            self.events.emit(Event::Discovery(DiscoveryEvent {
                discovery: dto,
                auto_imported: true,
                notify: true,
                episodes_added: applied.new_episodes,
            }));
        }
        report.apply = Some(applied);
        Ok(())
    }

    /// Housekeeping that never needs a decision: follow renames and moves, mark
    /// vanished files missing, restore returning ones, take in replacement encodes
    /// and bonus material. New episodes - and anything still being copied - stay out.
    async fn housekeeping(
        &self,
        root_id: i64,
        folder: &ScannedFolder,
        plan: &FolderPlan,
        unstable: &HashSet<String>,
    ) -> Result<Option<FolderApply>> {
        if plan.media_id.is_none() {
            return Ok(None);
        }
        let mut hold_back = unstable.clone();
        hold_back.extend(
            plan.new_episode_files
                .iter()
                .map(|&i| folder.files[i].path.clone()),
        );
        organizer::apply_folder(&self.db, root_id, folder, &ApplyOptions::quiet(hold_back)).await
    }

    /// Absolute paths of new files the user chose to ignore.
    async fn ignored_paths(
        &self,
        folder: &ScannedFolder,
        kind: DiscoveryKind,
    ) -> Result<HashSet<String>> {
        if kind != DiscoveryKind::NewEpisodes {
            return Ok(HashSet::new());
        }
        let mut conn = self.db.pool().acquire().await?;
        let rel = discovery::ignored_files(&mut conn, kind, &folder.path)
            .await?
            .unwrap_or_default();
        Ok(folder
            .files
            .iter()
            .filter(|f| rel.contains(&f.rel_path))
            .map(|f| f.path.clone())
            .collect())
    }

    // --- whole roots --------------------------------------------------------

    /// Walks a library root and reconciles every media folder in it.
    ///
    /// Folders that cannot be processed are reported as warnings and do not stop
    /// the scan. A root that cannot be read at all marks its items missing; nothing
    /// is ever deleted. `Err(NoirError::Cancelled)` is returned when the run was
    /// cancelled; whatever was imported until then stays.
    pub async fn scan_root(
        &self,
        root: &RootRow,
        policy: Policy,
        stability: &mut Stability<'_>,
        run: &RootRun<'_>,
    ) -> Result<RootOutcome> {
        let scan = match self.walk(Path::new(&root.path), run).await? {
            Some(scan) => scan,
            None => {
                let n = organizer::apply_missing_root(&self.db, root.id).await?;
                let mut out = RootOutcome::default();
                out.tally.items_missing = n;
                if n > 0 {
                    out.tally.changed_media = media::list_by_root(self.db.pool(), root.id)
                        .await?
                        .into_iter()
                        .map(|m| m.id)
                        .collect();
                }
                out.warnings.push(ScanWarning {
                    path: root.path.clone(),
                    message: "The library folder is not accessible. Its items are marked as missing and come back when the folder does.".into(),
                });
                discovery::revalidate_pending(&self.db, root.id, &[]).await?;
                return Ok(out);
            }
        };

        let mut out = RootOutcome {
            available: true,
            folders: scan.folders.len() as u32,
            files: scan.files_seen,
            warnings: scan.warnings,
            ..RootOutcome::default()
        };
        let mut progress = RootProgress {
            folders_discovered: out.folders,
            files_discovered: out.files,
            folders_total: out.folders,
            warnings: out.warnings.len() as u32,
            ..RootProgress::default()
        };
        let mut seen: HashSet<String> = HashSet::new();
        for folder in &scan.folders {
            if run.cancelled() {
                return Err(NoirError::Cancelled);
            }
            seen.insert(folder.path.clone());
            progress.current = Some(folder.path.clone());
            match self
                .process_folder(root.id, folder, policy, stability)
                .await
            {
                Ok(r) => {
                    if r.unstable > 0 || r.outcome == FolderOutcome::Deferred {
                        out.unsettled.push(PathBuf::from(&folder.path));
                    }
                    out.tally.add(&r);
                }
                Err(e) => {
                    warn!(folder = %folder.path, error = %e, "could not process folder");
                    out.tally.failed += 1;
                    out.warnings.push(ScanWarning {
                        path: folder.path.clone(),
                        message: format!("Could not be imported: {e}"),
                    });
                }
            }
            progress.folders_processed += 1;
            progress.warnings = out.warnings.len() as u32;
            progress.tally = out.tally.clone();
            run.report(&progress);
        }
        if run.cancelled() {
            return Err(NoirError::Cancelled);
        }
        // Everything under the root that this walk did not find has gone away.
        let missing = self
            .mark_missing_under(root.id, Path::new(&root.path), Some(&seen))
            .await?;
        out.tally.items_missing += missing.len() as u32;
        out.tally.changed_media.extend(missing);
        discovery::revalidate_pending(&self.db, root.id, &scan.folders).await?;
        progress.tally = out.tally.clone();
        run.report(&progress);
        Ok(out)
    }

    /// Lists a directory on a blocking thread. `None` = not readable.
    pub async fn walk(&self, dir: &Path, run: &RootRun<'_>) -> Result<Option<scanner::RootScan>> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ScanTick>();
        let path = dir.to_path_buf();
        let cancel = run.cancel.clone();
        let opts = self.scan_options();
        let handle = tokio::task::spawn_blocking(move || {
            scanner::scan_root(&path, &opts, &cancel, &mut |t| {
                let _ = tx.send(t.clone());
            })
        });
        tokio::pin!(handle);
        let mut progress = RootProgress::default();
        let result = loop {
            tokio::select! {
                Some(tick) = rx.recv() => {
                    progress.folders_discovered = tick.folders;
                    progress.files_discovered = tick.files;
                    progress.current = Some(tick.current);
                    run.report(&progress);
                }
                res = &mut handle => {
                    break res.map_err(|e| NoirError::other(format!("the scan task failed: {e}")))?;
                }
            }
        };
        match result {
            Ok(scan) => Ok(Some(scan)),
            Err(ScanError::Cancelled) => Err(NoirError::Cancelled),
            Err(ScanError::RootUnavailable(why)) => {
                debug!(dir = %dir.display(), %why, "library folder is not readable");
                Ok(None)
            }
        }
    }

    /// Lists one media folder; `None` when it is gone (or no longer a media folder).
    pub async fn read_folder(&self, path: &Path) -> Option<ScannedFolder> {
        let path = path.to_path_buf();
        let opts = self.scan_options();
        tokio::task::spawn_blocking(move || scanner::scan_media_folder(&path, &opts).ok())
            .await
            .ok()
            .flatten()
            .map(|(folder, _)| folder)
    }

    /// Marks the items of `root_id` below `prefix` missing. With `seen`, items whose
    /// folder is in it are kept; without, every item below the prefix goes. Returns
    /// the ids that were newly marked.
    async fn mark_missing_under(
        &self,
        root_id: i64,
        prefix: &Path,
        seen: Option<&HashSet<String>>,
    ) -> Result<Vec<i64>> {
        let mut marked = Vec::new();
        for item in media::list_by_root(self.db.pool(), root_id).await? {
            if !Path::new(&item.folder_path).starts_with(prefix) {
                continue;
            }
            if seen.is_some_and(|s| s.contains(&item.folder_path)) {
                continue;
            }
            if !item.missing_on_disk {
                organizer::apply_missing_folder(&self.db, item.id).await?;
                marked.push(item.id);
            }
        }
        Ok(marked)
    }

    // --- file watcher -------------------------------------------------------

    /// Reacts to a batch of file system activity below one root.
    pub async fn handle_batch(
        &self,
        root: &RootRow,
        targets: &[Target],
        tracker: &mut StabilityTracker,
    ) -> Result<BatchOutcome> {
        let settings = self.settings.get();
        let mut out = BatchOutcome::default();
        if !root.enabled || !settings.library.monitor_filesystem {
            return Ok(out);
        }
        let stable_for = Duration::from_millis(u64::from(settings.performance.file_stable_ms));

        // Events were lost, or the root itself changed: look at everything.
        if targets.iter().any(|t| matches!(t, Target::FullRescan)) {
            let mut st = Stability::Observed {
                tracker,
                stable_for,
            };
            let res = self
                .scan_root(root, Policy::Automatic, &mut st, &RootRun::default())
                .await?;
            out.requeue = res.unsettled.into_iter().map(Target::MediaFolder).collect();
            out.tally = res.tally;
            return Ok(out);
        }

        let mut vanished: Vec<PathBuf> = Vec::new();
        for target in targets {
            match target {
                Target::FullRescan => {}
                Target::MediaFolder(path) => {
                    let Some(folder) = self.read_folder(path).await else {
                        vanished.push(path.clone());
                        continue;
                    };
                    let mut st = Stability::Observed {
                        tracker: &mut *tracker,
                        stable_for,
                    };
                    self.process_into(root.id, &folder, &mut st, &mut out, target.clone())
                        .await;
                }
                Target::Subtree(dir) => {
                    if !dir.is_dir() {
                        vanished.push(dir.clone());
                        continue;
                    }
                    let run = RootRun::default();
                    let Some(scan) = self.walk(dir, &run).await? else {
                        vanished.push(dir.clone());
                        continue;
                    };
                    let mut seen = HashSet::new();
                    for folder in &scan.folders {
                        seen.insert(folder.path.clone());
                        let mut st = Stability::Observed {
                            tracker: &mut *tracker,
                            stable_for,
                        };
                        self.process_into(
                            root.id,
                            folder,
                            &mut st,
                            &mut out,
                            Target::MediaFolder(PathBuf::from(&folder.path)),
                        )
                        .await;
                    }
                    let missing = self.mark_missing_under(root.id, dir, Some(&seen)).await?;
                    out.tally.items_missing += missing.len() as u32;
                    out.tally.changed_media.extend(missing);
                }
            }
        }
        // Handled last: a folder that was renamed shows up as one that vanished and
        // one that appeared, and the appearance relocates the item.
        for path in vanished {
            let missing = self.mark_missing_under(root.id, &path, None).await?;
            out.tally.items_missing += missing.len() as u32;
            out.tally.changed_media.extend(missing);
            self.obsolete_pending_under(root.id, &path).await?;
        }
        tracker.prune(Instant::now(), Duration::from_secs(6 * 3600));
        Ok(out)
    }

    async fn process_into(
        &self,
        root_id: i64,
        folder: &ScannedFolder,
        stability: &mut Stability<'_>,
        out: &mut BatchOutcome,
        retry: Target,
    ) {
        match self
            .process_folder(root_id, folder, Policy::Automatic, stability)
            .await
        {
            Ok(r) => {
                if r.unstable > 0 || r.outcome == FolderOutcome::Deferred {
                    out.requeue.push(retry);
                }
                out.tally.add(&r);
            }
            Err(e) => {
                warn!(folder = %folder.path, error = %e, "could not process folder");
                out.tally.failed += 1;
            }
        }
    }

    async fn obsolete_pending_under(&self, root_id: i64, prefix: &Path) -> Result<()> {
        for d in discovery::list(&self.db, Some("pending")).await? {
            if d.root_id == root_id && Path::new(&d.folder_path).starts_with(prefix) {
                discovery::set_state(&self.db, d.id, "obsolete").await?;
            }
        }
        Ok(())
    }

    // --- decisions the user takes ------------------------------------------

    /// The *Import* button: brings in what a pending discovery describes (files the
    /// user ignored earlier stay out).
    pub async fn import_discovery(&self, id: i64) -> Result<ImportResult> {
        let d = discovery::get(&self.db, id).await?;
        if d.state != "pending" {
            return Err(NoirError::Conflict(
                "This item has already been imported or ignored.".into(),
            ));
        }
        let Some(folder) = self.read_folder(Path::new(&d.folder_path)).await else {
            discovery::set_state(&self.db, id, "obsolete").await?;
            self.announce_pending().await;
            return Err(NoirError::not_found("The folder (it is no longer on disk)"));
        };
        let mut st = Stability::Settled;
        let report = self
            .process_folder(d.root_id, &folder, Policy::Everything, &mut st)
            .await?;
        let mut tally = Tally::default();
        tally.add(&report);
        self.announce(&tally, "import").await;
        let applied = report.apply.unwrap_or_default();
        if !matches!(
            report.outcome,
            FolderOutcome::ImportedMedia | FolderOutcome::ImportedEpisodes
        ) {
            return Err(NoirError::Conflict(
                "There is nothing new left to import in this folder.".into(),
            ));
        }
        Ok(ImportResult {
            media_id: report.media_id,
            created: applied.created,
            episodes_added: applied.new_episodes,
            files_added: applied.new_files,
        })
    }

    // --- announcing ---------------------------------------------------------

    pub async fn announce_pending(&self) {
        if let Ok(pending) = discovery::pending_count(&self.db).await {
            self.events.emit(Event::DiscoveriesChanged { pending });
        }
    }

    /// Tells the UI what changed and wakes the metadata worker.
    pub async fn announce(&self, tally: &Tally, reason: &str) {
        if tally.changed() {
            self.events
                .library_changed(tally.changed_media.iter().copied().collect(), reason);
        }
        if !tally.imported_media.is_empty() {
            self.poke.notify_one();
        }
        self.announce_pending().await;
    }
}

/// Resolves the root a discovery belongs to (used by the engine's commands).
pub async fn root_of(db: &Db, id: i64) -> Result<RootRow> {
    roots::get(db.pool(), id)
        .await?
        .ok_or_else(|| NoirError::not_found("library folder"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::counters;
    use crate::models::{Category, DiscoveryKind};
    use crate::testutil as t;
    use tempfile::TempDir;

    struct Fx {
        _dir: TempDir,
        db: Db,
        settings: Arc<SettingsStore>,
        events: EventBus,
        importer: Importer,
        root: RootRow,
    }

    impl Fx {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root_path = crate::library::scanner::normalize_root(dir.path()).unwrap();
            let db = Db::open_in_memory().await.unwrap();
            let root_id = {
                let mut conn = db.pool().acquire().await.unwrap();
                roots::insert(&mut conn, root_path.to_str().unwrap(), None, 1)
                    .await
                    .unwrap()
            };
            let settings = Arc::new(SettingsStore::load(&db).await.unwrap());
            let events = EventBus::new();
            let importer = Importer::new(
                db.clone(),
                settings.clone(),
                events.clone(),
                Arc::new(Notify::new()),
            );
            let root = roots::get(db.pool(), root_id).await.unwrap().unwrap();
            Self {
                _dir: dir,
                db,
                settings,
                events,
                importer,
                root,
            }
        }

        fn path(&self) -> PathBuf {
            self.root.path.clone().into()
        }

        fn add(&self, files: &[&str]) {
            t::tree(&self.path(), files);
            t::age_files(&self.path(), 3600);
        }

        async fn scan(&self, policy: Policy) -> RootOutcome {
            self.importer
                .scan_root(
                    &self.root,
                    policy,
                    &mut Stability::Settled,
                    &RootRun::default(),
                )
                .await
                .unwrap()
        }

        async fn patch(&self, patch: serde_json::Value) {
            self.settings.update(patch).await.unwrap();
        }

        async fn count(&self, table: &str) -> i64 {
            sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(self.db.pool())
                .await
                .unwrap()
        }

        async fn media_id(&self, folder: &str) -> i64 {
            sqlx::query_scalar("SELECT id FROM media_items WHERE folder_name = ?")
                .bind(folder)
                .fetch_one(self.db.pool())
                .await
                .unwrap()
        }

        async fn assert_consistent(&self) {
            let bad = counters::verify_all(self.db.pool()).await.unwrap();
            assert!(bad.is_empty(), "counters out of sync: {bad:?}");
        }

        /// Runs a watcher batch the way the engine does: files seen for the first
        /// time are looked at again once they had time to settle.
        async fn settled_batch(
            &self,
            tracker: &mut StabilityTracker,
            targets: &[Target],
        ) -> BatchOutcome {
            let first = self
                .importer
                .handle_batch(&self.root, targets, tracker)
                .await
                .unwrap();
            if first.requeue.is_empty() {
                return first;
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
            let mut second = self
                .importer
                .handle_batch(&self.root, &first.requeue, tracker)
                .await
                .unwrap();
            second.tally.merge(&first.tally);
            second
        }

        fn drain(rx: &mut tokio::sync::broadcast::Receiver<Arc<Event>>) -> Vec<Arc<Event>> {
            let mut out = Vec::new();
            while let Ok(e) = rx.try_recv() {
                out.push(e);
            }
            out
        }
    }

    const LIBRARY: &[&str] = &[
        "Dune (2021),movie/Dune.2021.1080p.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv",
        "Breaking Bad,series/Season 2/Breaking.Bad.S02E01.mkv",
        "Naruto,anime/Naruto - 001.mkv",
        "Naruto,anime/Naruto - 002.mkv",
        "Akira (1988),anime-movie/Akira.mkv",
    ];

    #[tokio::test]
    async fn the_first_import_creates_everything_and_repeating_it_changes_nothing() {
        let fx = Fx::new().await;
        fx.add(LIBRARY);
        let first = fx.scan(Policy::Everything).await;
        assert!(first.available);
        assert_eq!((first.folders, first.tally.items_created), (4, 4));
        assert_eq!(first.tally.episodes_added, 7);
        assert_eq!(
            (
                fx.count("media_items").await,
                fx.count("episodes").await,
                fx.count("file_entries").await
            ),
            (4, 7, 7)
        );
        fx.assert_consistent().await;

        let bb = fx.media_id("Breaking Bad,series").await;
        let (local, new): (i64, i64) = sqlx::query_as(
            "SELECT local_episode_count, new_local_count FROM media_items WHERE id = ?",
        )
        .bind(bb)
        .fetch_one(fx.db.pool())
        .await
        .unwrap();
        assert_eq!(
            (local, new),
            (3, 0),
            "the first import is not 'new episodes'"
        );

        let before: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, folder_path FROM media_items ORDER BY id")
                .fetch_all(fx.db.pool())
                .await
                .unwrap();
        let second = fx.scan(Policy::Everything).await;
        assert_eq!(second.tally.items_created, 0);
        assert!(!second.tally.changed(), "{:?}", second.tally);
        let after: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, folder_path FROM media_items ORDER BY id")
                .fetch_all(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(before, after, "no duplicates and no new ids");
        assert_eq!(
            (fx.count("episodes").await, fx.count("file_entries").await),
            (7, 7)
        );
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn new_shows_are_offered_and_the_toast_is_sent_exactly_once() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[..2]);
        fx.scan(Policy::Everything).await;
        let mut rx = fx.events.subscribe();

        fx.add(&[
            "Severance,series/Season 1/Severance.S01E01.mkv",
            "Severance,series/Season 1/Severance.S01E02.mkv",
        ]);
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!((out.tally.pending, out.tally.items_created), (1, 0));
        assert_eq!(
            fx.count("media_items").await,
            2,
            "an item is not created before the user agrees"
        );

        let toasts: Vec<_> = Fx::drain(&mut rx)
            .into_iter()
            .filter_map(|e| match &*e {
                Event::Discovery(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(toasts.len(), 1);
        let d = &toasts[0];
        assert!(d.notify && !d.auto_imported);
        assert_eq!(
            (
                d.discovery.kind,
                d.discovery.title.as_str(),
                d.discovery.category,
                d.discovery.file_count,
                d.discovery.episode_count
            ),
            (DiscoveryKind::NewMedia, "Severance", Category::Series, 2, 2)
        );

        // another look at the same content: still pending, still one record, no new toast
        fx.scan(Policy::Automatic).await;
        fx.scan(Policy::Automatic).await;
        assert!(Fx::drain(&mut rx)
            .iter()
            .all(|e| !matches!(&**e, Event::Discovery(_))));
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 1);
        assert_eq!(fx.count("discoveries").await, 1);

        // Import: the item appears with both episodes
        let res = fx.importer.import_discovery(d.discovery.id).await.unwrap();
        assert!(res.created && res.episodes_added == 2);
        assert_eq!(fx.count("media_items").await, 3);
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 0);
        assert!(matches!(
            fx.importer.import_discovery(d.discovery.id).await,
            Err(NoirError::Conflict(_))
        ));
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn new_episodes_of_a_known_show_never_duplicate_it() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..4]);
        fx.scan(Policy::Everything).await;
        let bb = fx.media_id("Breaking Bad,series").await;

        fx.add(&[
            "Breaking Bad,series/Season 2/Breaking.Bad.S02E02.mkv",
            "Breaking Bad,series/Season 2/Breaking.Bad.S02E03.mkv",
        ]);
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!(out.tally.pending, 1);
        assert_eq!(fx.count("media_items").await, 1);
        assert_eq!(
            fx.count("episodes").await,
            3,
            "nothing is imported before the user agrees"
        );

        let pending = discovery::list(&fx.db, Some("pending")).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            (
                pending[0].kind,
                pending[0].media_id,
                pending[0].file_count,
                pending[0].episode_count
            ),
            (DiscoveryKind::NewEpisodes, Some(bb), 2, 2)
        );

        let res = fx.importer.import_discovery(pending[0].id).await.unwrap();
        assert_eq!(
            (res.created, res.episodes_added, res.media_id),
            (false, 2, Some(bb))
        );
        assert_eq!(
            (fx.count("media_items").await, fx.count("episodes").await),
            (1, 5)
        );
        // they are flagged as new, so the New Episodes shelf can show them
        let (local, new): (i64, i64) = sqlx::query_as(
            "SELECT local_episode_count, new_local_count FROM media_items WHERE id = ?",
        )
        .bind(bb)
        .fetch_one(fx.db.pool())
        .await
        .unwrap();
        assert_eq!((local, new), (5, 2));
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn automatic_import_brings_content_in_and_says_so() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[..1]);
        fx.scan(Policy::Everything).await;
        fx.patch(serde_json::json!({"library": {"autoImport": true}}))
            .await;
        let mut rx = fx.events.subscribe();

        fx.add(&LIBRARY[4..6]);
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!((out.tally.items_created, out.tally.pending), (1, 0));
        assert_eq!(fx.count("media_items").await, 2);
        let toasts: Vec<_> = Fx::drain(&mut rx)
            .into_iter()
            .filter_map(|e| match &*e {
                Event::Discovery(d) => Some(d.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].auto_imported && toasts[0].notify);
        assert_eq!(toasts[0].discovery.state, "imported");
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 0);

        // with notifications off the same import is silent
        fx.patch(serde_json::json!({"notifications": {"enabled": false}}))
            .await;
        fx.add(&LIBRARY[6..]);
        fx.scan(Policy::Automatic).await;
        assert_eq!(fx.count("media_items").await, 3);
        assert!(Fx::drain(&mut rx)
            .iter()
            .all(|e| !matches!(&**e, Event::Discovery(_))));
    }

    #[tokio::test]
    async fn the_update_toggles_only_limit_automatic_monitoring() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..4]);
        fx.scan(Policy::Everything).await;
        fx.patch(
            serde_json::json!({"sync": {"updateNewEpisodes": false, "updateNewShows": false}}),
        )
        .await;
        let mut rx = fx.events.subscribe();

        fx.add(&[
            "Breaking Bad,series/Season 2/Breaking.Bad.S02E02.mkv",
            "Naruto,anime/Naruto - 001.mkv",
        ]);
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!(
            (out.tally.left, out.tally.pending, out.tally.items_created),
            (2, 0, 0)
        );
        assert_eq!(
            (
                fx.count("media_items").await,
                fx.count("episodes").await,
                fx.count("discoveries").await
            ),
            (1, 3, 0)
        );
        assert!(Fx::drain(&mut rx)
            .iter()
            .all(|e| !matches!(&**e, Event::Discovery(_))));

        // a confirmed synchronisation imports only what was ticked
        let out = fx
            .scan(Policy::Selected {
                new_media: false,
                new_episodes: true,
            })
            .await;
        assert_eq!(
            (
                out.tally.episodes_added,
                out.tally.items_created,
                out.tally.left
            ),
            (1, 0, 1)
        );
        assert_eq!(fx.count("media_items").await, 1);
        let out = fx
            .scan(Policy::Selected {
                new_media: true,
                new_episodes: false,
            })
            .await;
        assert_eq!((out.tally.items_created, out.tally.episodes_added), (1, 1));
        assert_eq!(fx.count("media_items").await, 2);
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn an_explicit_rescan_imports_what_automatic_monitoring_was_told_to_leave() {
        let fx = Fx::new().await;
        fx.patch(serde_json::json!({"sync": {"updateNewShows": false}}))
            .await;
        fx.add(LIBRARY);
        assert_eq!(fx.scan(Policy::Automatic).await.tally.items_created, 0);
        assert_eq!(fx.count("media_items").await, 0);
        assert_eq!(fx.scan(Policy::Everything).await.tally.items_created, 4);
    }

    #[tokio::test]
    async fn ignored_content_stays_ignored_until_something_changes_or_it_is_reset() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..3]);
        fx.scan(Policy::Everything).await;

        // a new show is ignored: more files in the same folder do not bring it back
        fx.add(&["Severance,series/Severance.S01E01.mkv"]);
        fx.scan(Policy::Automatic).await;
        let d = discovery::list(&fx.db, Some("pending"))
            .await
            .unwrap()
            .remove(0);
        discovery::ignore(&fx.db, d.id).await.unwrap();
        let mut rx = fx.events.subscribe();
        fx.add(&["Severance,series/Severance.S01E02.mkv"]);
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!((out.tally.ignored, out.tally.pending), (1, 0));
        assert_eq!(
            fx.scan(Policy::Everything).await.tally.items_created,
            0,
            "even an explicit rescan respects it"
        );
        assert!(Fx::drain(&mut rx)
            .iter()
            .all(|e| !matches!(&**e, Event::Discovery(_))));
        assert_eq!(fx.count("media_items").await, 1);

        // resetting the ignored list makes it importable again
        assert_eq!(discovery::reset_ignored(&fx.db).await.unwrap(), 1);
        fx.scan(Policy::Automatic).await;
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 1);

        // ignored *episodes* cover exactly the files that were pending
        fx.add(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E03.mkv"]);
        fx.scan(Policy::Automatic).await;
        let eps = discovery::list(&fx.db, Some("pending"))
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.kind == DiscoveryKind::NewEpisodes)
            .unwrap();
        discovery::ignore(&fx.db, eps.id).await.unwrap();
        fx.scan(Policy::Automatic).await;
        assert!(discovery::list(&fx.db, Some("pending"))
            .await
            .unwrap()
            .iter()
            .all(|d| d.kind == DiscoveryKind::NewMedia));
        fx.add(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E04.mkv"]);
        fx.scan(Policy::Automatic).await;
        let again = discovery::list(&fx.db, Some("pending"))
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.kind == DiscoveryKind::NewEpisodes)
            .unwrap();
        assert_eq!(
            again.files.iter().map(|f| f.episode).collect::<Vec<_>>(),
            [Some(4)],
            "only the file that was not part of the decision"
        );
        let res = fx.importer.import_discovery(again.id).await.unwrap();
        assert_eq!(res.episodes_added, 1);
        let present: Vec<i64> = sqlx::query_scalar("SELECT parsed_episode FROM file_entries WHERE media_item_id = (SELECT id FROM media_items WHERE folder_name = 'Breaking Bad,series') ORDER BY parsed_episode")
            .fetch_all(fx.db.pool())
            .await
            .unwrap();
        assert_eq!(
            present,
            [1, 2, 4],
            "the ignored episode 3 stayed out, even though the whole folder was imported"
        );
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn files_that_are_still_being_copied_wait_until_they_settle() {
        let fx = Fx::new().await;
        // brand-new, so every file counts as "recently modified"
        t::tree(&fx.path(), &["Dune (2021),movie/Dune.mkv"]);
        let settings = fx.settings.get();
        let mut st = bulk_stability(&settings);
        let out = fx
            .importer
            .scan_root(&fx.root, Policy::Everything, &mut st, &RootRun::default())
            .await
            .unwrap();
        assert_eq!((out.tally.deferred, out.tally.items_created), (1, 0));
        assert_eq!(out.unsettled.len(), 1);
        assert_eq!(
            fx.count("media_items").await,
            0,
            "no empty item while the file is still arriving"
        );
        assert_eq!(fx.count("discoveries").await, 0);

        // watched over time: first sighting is unsettled, a later one is stable
        let mut tracker = StabilityTracker::new();
        let target = Target::MediaFolder(fx.path().join("Dune (2021),movie"));
        fx.patch(serde_json::json!({"performance": {"fileStableMs": 500}}))
            .await;
        let batch = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert_eq!(batch.requeue, vec![target.clone()]);
        assert_eq!(fx.count("media_items").await, 0);
        tokio::time::sleep(Duration::from_millis(700)).await;
        fx.patch(serde_json::json!({"library": {"autoImport": true}}))
            .await;
        let batch = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert!(batch.requeue.is_empty());
        assert_eq!(batch.tally.items_created, 1);
        assert_eq!(fx.count("media_items").await, 1);
    }

    #[tokio::test]
    async fn a_growing_file_is_not_imported_into_an_existing_show_either() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..2]);
        fx.scan(Policy::Everything).await;
        fx.patch(serde_json::json!({"library": {"autoImport": true}, "performance": {"fileStableMs": 500}})).await;
        let mut tracker = StabilityTracker::new();
        let folder = fx.path().join("Breaking Bad,series");
        let target = Target::MediaFolder(folder.clone());
        let file = folder.join("Season 1/Breaking.Bad.S01E02.mkv");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"partial").unwrap();

        let b1 = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert_eq!(b1.requeue.len(), 1);
        std::fs::write(&file, b"partial and still growing").unwrap(); // changed since the last look
        tokio::time::sleep(Duration::from_millis(600)).await;
        let b2 = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert_eq!(b2.requeue.len(), 1, "it changed, so the clock starts again");
        assert_eq!(fx.count("episodes").await, 1);
        tokio::time::sleep(Duration::from_millis(600)).await;
        let b3 = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert!(b3.requeue.is_empty());
        assert_eq!(b3.tally.episodes_added, 1);
        assert_eq!(fx.count("episodes").await, 2);
    }

    #[tokio::test]
    async fn renamed_folders_and_moved_files_keep_their_history() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..4]);
        fx.scan(Policy::Everything).await;
        let bb = fx.media_id("Breaking Bad,series").await;
        let ep: i64 = sqlx::query_scalar("SELECT id FROM episodes WHERE media_item_id = ? AND season_number = 1 AND episode_number = 2")
            .bind(bb)
            .fetch_one(fx.db.pool())
            .await
            .unwrap();
        crate::services::watch::set_episode_watched(&fx.db, ep, true)
            .await
            .unwrap();
        crate::services::watch::set_favorite(&fx.db, bb, true)
            .await
            .unwrap();

        // the folder is renamed, one file is moved to a different season folder
        let old = fx.path().join("Breaking Bad,series");
        let new = fx.path().join("Breaking Bad (2008),series");
        std::fs::rename(&old, &new).unwrap();
        std::fs::rename(
            new.join("Season 2/Breaking.Bad.S02E01.mkv"),
            new.join("Season 1/Breaking.Bad.S02E01.mkv"),
        )
        .unwrap();
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!(out.tally.items_created, 0);
        assert_eq!(fx.count("media_items").await, 1, "same item, no duplicate");
        let (id, path, missing): (i64, String, bool) =
            sqlx::query_as("SELECT id, folder_path, missing_on_disk FROM media_items")
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(
            (id, path.as_str(), missing),
            (bb, new.to_str().unwrap(), false)
        );
        let watched: bool =
            sqlx::query_scalar("SELECT watched FROM watch_progress WHERE episode_id = ?")
                .bind(ep)
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert!(watched);
        assert_eq!(fx.count("favorites").await, 1);
        let (files, present): (i64, i64) =
            sqlx::query_as("SELECT COUNT(*), SUM(status = 'present') FROM file_entries")
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(
            (files, present),
            (3, 3),
            "the moved file is the same file, not a new one"
        );
        assert_eq!(
            fx.count("discoveries").await,
            0,
            "renames are housekeeping, not discoveries"
        );
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn vanished_content_is_marked_missing_never_deleted_and_comes_back() {
        let fx = Fx::new().await;
        fx.add(LIBRARY);
        fx.scan(Policy::Everything).await;
        let naruto = fx.media_id("Naruto,anime").await;
        let ep: i64 = sqlx::query_scalar(
            "SELECT id FROM episodes WHERE media_item_id = ? AND episode_number = 1",
        )
        .bind(naruto)
        .fetch_one(fx.db.pool())
        .await
        .unwrap();
        crate::services::watch::set_episode_watched(&fx.db, ep, true)
            .await
            .unwrap();

        // one file of Breaking Bad and the whole Naruto folder disappear
        std::fs::remove_file(
            fx.path()
                .join("Breaking Bad,series/Season 2/Breaking.Bad.S02E01.mkv"),
        )
        .unwrap();
        let hidden = fx.path().join("Naruto,anime");
        let parking = tempfile::tempdir().unwrap();
        let parked = parking.path().join("Naruto,anime");
        std::fs::rename(&hidden, &parked).unwrap();
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!((out.tally.items_missing, out.tally.files_missing), (1, 1));
        assert_eq!(fx.count("media_items").await, 4, "nothing is deleted");
        assert_eq!(fx.count("file_entries").await, 7);
        let flags: Vec<(String, bool)> = sqlx::query_as(
            "SELECT folder_name, missing_on_disk FROM media_items ORDER BY folder_name",
        )
        .fetch_all(fx.db.pool())
        .await
        .unwrap();
        assert_eq!(
            flags,
            [
                ("Akira (1988),anime-movie".into(), false),
                ("Breaking Bad,series".into(), false),
                ("Dune (2021),movie".into(), false),
                ("Naruto,anime".into(), true)
            ]
        );
        assert_eq!(fx.count("watch_progress").await, 1, "history survives");
        fx.assert_consistent().await;

        // the folder comes back (a reconnected drive): everything is restored
        std::fs::rename(&parked, &hidden).unwrap();
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!(out.tally.files_restored, 2);
        let missing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM media_items WHERE missing_on_disk = 1")
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(missing, 0);
        assert_eq!(fx.count("episodes").await, 7);
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn an_unreadable_library_folder_marks_its_items_missing() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[..2]);
        fx.scan(Policy::Everything).await;
        let parking = tempfile::tempdir().unwrap();
        let gone = parking.path().join("library");
        std::fs::rename(fx.path(), &gone).unwrap();
        let out = fx.scan(Policy::Automatic).await;
        assert!(!out.available);
        assert_eq!(out.tally.items_missing, 2);
        assert!(!out.warnings.is_empty());
        assert_eq!(fx.count("media_items").await, 2);
        std::fs::rename(&gone, fx.path()).unwrap();
        fx.scan(Policy::Automatic).await;
        let missing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM media_items WHERE missing_on_disk = 1")
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(missing, 0);
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn watcher_batches_handle_folders_subtrees_and_removals() {
        let fx = Fx::new().await;
        fx.patch(serde_json::json!({"library": {"autoImport": true}, "performance": {"fileStableMs": 500}})).await;
        fx.add(&LIBRARY[1..2]);
        fx.scan(Policy::Everything).await;
        let mut tracker = StabilityTracker::new();

        // a new episode in a known show
        fx.add(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv"]);
        let b = fx
            .settled_batch(
                &mut tracker,
                &[Target::MediaFolder(fx.path().join("Breaking Bad,series"))],
            )
            .await;
        assert_eq!(
            (b.tally.episodes_added, b.tally.imported_media.len()),
            (1, 1)
        );

        // a grouping folder holding two new shows appears
        fx.add(&[
            "Anime/Naruto,anime/Naruto - 001.mkv",
            "Anime/Akira (1988),anime-movie/Akira.mkv",
            "Anime/readme.txt",
        ]);
        let b = fx
            .settled_batch(&mut tracker, &[Target::Subtree(fx.path().join("Anime"))])
            .await;
        assert_eq!(b.tally.items_created, 2);
        assert_eq!(fx.count("media_items").await, 3);

        // and then it is removed again
        std::fs::remove_dir_all(fx.path().join("Anime")).unwrap();
        let b = fx
            .settled_batch(&mut tracker, &[Target::Subtree(fx.path().join("Anime"))])
            .await;
        assert_eq!(b.tally.items_missing, 2);
        assert_eq!(
            fx.count("media_items").await,
            3,
            "marked missing, not deleted"
        );
        let missing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM media_items WHERE missing_on_disk = 1")
                .fetch_one(fx.db.pool())
                .await
                .unwrap();
        assert_eq!(missing, 2);

        // events were lost: a full rescan reconciles whatever happened meanwhile
        std::fs::remove_file(
            fx.path()
                .join("Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv"),
        )
        .unwrap();
        let b = fx.settled_batch(&mut tracker, &[Target::FullRescan]).await;
        assert_eq!(b.tally.files_missing, 1);
        fx.assert_consistent().await;

        // monitoring switched off: batches are ignored
        fx.patch(serde_json::json!({"library": {"monitorFilesystem": false}}))
            .await;
        fx.add(&["Dune (2021),movie/Dune.mkv"]);
        let b = fx
            .importer
            .handle_batch(&fx.root, &[Target::FullRescan], &mut tracker)
            .await
            .unwrap();
        assert!(!b.tally.changed());
        assert_eq!(fx.count("media_items").await, 3);
    }

    #[tokio::test]
    async fn pending_discoveries_do_not_outlive_their_files() {
        let fx = Fx::new().await;
        fx.add(&LIBRARY[1..2]);
        fx.scan(Policy::Everything).await;
        fx.add(&["Severance,series/Severance.S01E01.mkv"]);
        fx.scan(Policy::Automatic).await;
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 1);
        let id = discovery::list(&fx.db, Some("pending")).await.unwrap()[0].id;

        std::fs::remove_dir_all(fx.path().join("Severance,series")).unwrap();
        fx.scan(Policy::Automatic).await;
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 0);
        assert_eq!(discovery::get(&fx.db, id).await.unwrap().state, "obsolete");
        assert!(matches!(
            fx.importer.import_discovery(id).await,
            Err(NoirError::Conflict(_))
        ));

        // importing a pending discovery whose folder just vanished says so
        fx.add(&["Severance,series/Severance.S01E01.mkv"]);
        fx.scan(Policy::Automatic).await;
        let id = discovery::list(&fx.db, Some("pending")).await.unwrap()[0].id;
        std::fs::remove_dir_all(fx.path().join("Severance,series")).unwrap();
        assert!(matches!(
            fx.importer.import_discovery(id).await,
            Err(NoirError::NotFound(_))
        ));
        assert_eq!(discovery::pending_count(&fx.db).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn folders_without_a_category_are_not_content() {
        let fx = Fx::new().await;
        std::fs::create_dir_all(fx.path().join("Random Folder/Whatever")).unwrap();
        fx.add(&["Random Folder/Whatever/clip.mkv", "loose.mkv"]);
        let out = fx.scan(Policy::Everything).await;
        assert_eq!(out.tally.items_created, 0);
        assert_eq!(
            (fx.count("media_items").await, fx.count("discoveries").await),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn a_show_without_episodes_is_discovered_importable_and_filled_in_later() {
        let fx = Fx::new().await;
        std::fs::create_dir_all(fx.path().join("Empty Show,anime")).unwrap();
        std::fs::create_dir_all(fx.path().join("Dune (2021),movie")).unwrap();
        t::age_files(&fx.path(), 3600);
        let mut rx = fx.events.subscribe();

        // announced like any other new show - once
        let out = fx.scan(Policy::Automatic).await;
        assert_eq!((out.tally.pending, out.tally.items_created), (2, 0));
        fx.scan(Policy::Automatic).await;
        let toasts: Vec<_> = Fx::drain(&mut rx)
            .into_iter()
            .filter_map(|e| match &*e {
                Event::Discovery(d) => Some(d.discovery.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(toasts.len(), 2, "one toast each, not one per scan");
        assert!(toasts.iter().all(|d| d.file_count == 0));

        // importing creates the entries, with nothing to play yet
        let show = toasts.iter().find(|d| d.title == "Empty Show").unwrap();
        let imported = fx.importer.import_discovery(show.id).await.unwrap();
        assert!(imported.created);
        let id = fx.media_id("Empty Show,anime").await;
        let (local, watched, category): (i64, i64, String) = sqlx::query_as(
            "SELECT local_episode_count, watched_local_count, category FROM media_items WHERE id = ?",
        )
        .bind(id)
        .fetch_one(fx.db.pool())
        .await
        .unwrap();
        assert_eq!((local, watched, category.as_str()), (0, 0, "anime"));
        fx.assert_consistent().await;

        // an explicit rescan takes the other one in as well
        assert_eq!(fx.scan(Policy::Everything).await.tally.items_created, 1);
        assert_eq!(fx.count("media_items").await, 2);

        // the episodes arrive later: they belong to the show that is already there
        fx.add(&["Empty Show,anime/Empty Show - 01.mkv"]);
        let out = fx.scan(Policy::Everything).await;
        assert_eq!((out.tally.items_created, out.tally.episodes_added), (0, 1));
        assert_eq!(fx.count("media_items").await, 2);
        assert_eq!(fx.count("episodes").await, 1);
        fx.assert_consistent().await;
    }

    #[tokio::test]
    async fn a_folder_that_was_only_just_created_gets_a_moment_before_it_counts() {
        let fx = Fx::new().await;
        // created just now: the episodes are probably being copied in
        std::fs::create_dir_all(fx.path().join("Fresh Show,series")).unwrap();

        let mut recent = bulk_stability(&fx.settings.get());
        let out = fx
            .importer
            .scan_root(
                &fx.root,
                Policy::Everything,
                &mut recent,
                &RootRun::default(),
            )
            .await
            .unwrap();
        assert_eq!((out.tally.items_created, out.tally.deferred), (0, 1));
        assert_eq!(out.unsettled, vec![fx.path().join("Fresh Show,series")]);
        assert_eq!(fx.count("media_items").await, 0);

        // watched over time: unstable on the first look, settled once nothing changed
        let mut tracker = StabilityTracker::new();
        let folder = fx
            .importer
            .read_folder(&fx.path().join("Fresh Show,series"))
            .await
            .unwrap();
        let look = |tracker: &mut StabilityTracker| {
            Stability::Observed {
                tracker,
                stable_for: Duration::ZERO,
            }
            .folder_unsettled(&folder)
        };
        assert!(look(&mut tracker), "first sight is never settled");
        assert!(!look(&mut tracker), "unchanged since: settled");

        // after the quiet period (or on an explicit request) it is a show like any other
        t::age_files(&fx.path(), 3600);
        let out = fx
            .importer
            .scan_root(
                &fx.root,
                Policy::Everything,
                &mut bulk_stability(&fx.settings.get()),
                &RootRun::default(),
            )
            .await
            .unwrap();
        assert_eq!((out.tally.items_created, out.tally.deferred), (1, 0));
    }

    #[tokio::test]
    async fn the_watcher_waits_for_a_new_empty_folder_to_settle_and_then_announces_it() {
        let fx = Fx::new().await;
        fx.patch(serde_json::json!({"performance": {"fileStableMs": 500}}))
            .await;
        std::fs::create_dir_all(fx.path().join("Fresh Show,series")).unwrap();
        let mut tracker = StabilityTracker::new();
        let target = Target::MediaFolder(fx.path().join("Fresh Show,series"));

        let first = fx
            .importer
            .handle_batch(&fx.root, std::slice::from_ref(&target), &mut tracker)
            .await
            .unwrap();
        assert_eq!(first.requeue, vec![target.clone()], "look again later");
        assert_eq!(fx.count("discoveries").await, 0);

        tokio::time::sleep(Duration::from_millis(700)).await;
        let second = fx
            .importer
            .handle_batch(&fx.root, &[target], &mut tracker)
            .await
            .unwrap();
        assert!(second.requeue.is_empty());
        assert_eq!(
            (second.tally.pending, fx.count("discoveries").await),
            (1, 1)
        );
    }

    #[tokio::test]
    async fn cancelling_a_scan_stops_it_and_keeps_what_was_imported() {
        let fx = Fx::new().await;
        fx.add(LIBRARY);
        let cancel = Arc::new(AtomicBool::new(true));
        let res = fx
            .importer
            .scan_root(
                &fx.root,
                Policy::Everything,
                &mut Stability::Settled,
                &RootRun::new(cancel),
            )
            .await;
        assert!(matches!(res, Err(NoirError::Cancelled)));
        assert_eq!(fx.count("media_items").await, 0);

        // cancelled part way: the cancel flag flips after the first folder was imported
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let progress = move |p: &RootProgress| {
            if p.folders_processed >= 1 {
                flag.store(true, Ordering::Relaxed);
            }
        };
        let res = fx
            .importer
            .scan_root(
                &fx.root,
                Policy::Everything,
                &mut Stability::Settled,
                &RootRun::new(cancel).with_progress(&progress),
            )
            .await;
        assert!(matches!(res, Err(NoirError::Cancelled)));
        assert_eq!(fx.count("media_items").await, 1);
        fx.assert_consistent().await;
        // and the next scan finishes the job without duplicates
        fx.scan(Policy::Everything).await;
        assert_eq!(fx.count("media_items").await, 4);
    }

    #[tokio::test]
    async fn progress_reports_discovery_and_import() {
        let fx = Fx::new().await;
        fx.add(LIBRARY);
        let seen = Arc::new(std::sync::Mutex::new(Vec::<RootProgress>::new()));
        let sink = seen.clone();
        let progress = move |p: &RootProgress| sink.lock().unwrap().push(p.clone());
        fx.importer
            .scan_root(
                &fx.root,
                Policy::Everything,
                &mut Stability::Settled,
                &RootRun::default().with_progress(&progress),
            )
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(
            (
                last.folders_total,
                last.folders_processed,
                last.tally.items_created
            ),
            (4, 4, 4)
        );
        assert!(seen
            .windows(2)
            .all(|w| w[0].folders_processed <= w[1].folders_processed));
    }
}
