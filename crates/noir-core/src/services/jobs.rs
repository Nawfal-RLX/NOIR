//! Library scans as jobs: they run in the background, report live progress
//! (walking, importing, matching metadata, downloading artwork), can be cancelled
//! and leave a history behind.
//!
//! A job only *observes* the metadata and artwork phases - the background worker
//! does that work whether or not a scan is running - so a scan that finds the
//! provider unreachable simply finishes and the worker catches up later.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::{QueryBuilder, Sqlite};
use tracing::{info, warn};

use crate::config::SettingsStore;
use crate::database::repo::roots::{self, RootRow};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::library::watcher::Target;
use crate::metadata::MetadataService;
use crate::models::{JobPhase, ScanProgress, ScanWarning};
use crate::services::events::{Event, EventBus};
use crate::services::importer::{bulk_stability, Importer, Policy, RootProgress, RootRun, Tally};
use crate::util::now_secs;

/// Asks the file watcher to look at a folder again later.
pub type RequeueFn = Arc<dyn Fn(i64, Target, Duration) + Send + Sync>;

/// `id, root_id, kind, state, started_at, finished_at, stats, error` of a recorded scan.
type JobRow = (
    i64,
    Option<i64>,
    String,
    String,
    i64,
    Option<i64>,
    String,
    Option<String>,
);

const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
const HISTORY: usize = 8;

/// How long a scan watches the background workers before it lets go.
#[derive(Debug, Clone, Copy)]
pub struct JobTuning {
    /// Stop waiting for the matcher after this long; it carries on in the background.
    pub match_wait_max: Duration,
    /// ... or when nothing changed for this long (rate limited, backing off).
    pub match_stall: Duration,
    pub artwork_wait_max: Duration,
    pub artwork_stall: Duration,
    pub poll: Duration,
}

impl Default for JobTuning {
    fn default() -> Self {
        Self {
            match_wait_max: Duration::from_secs(20 * 60),
            match_stall: Duration::from_secs(90),
            artwork_wait_max: Duration::from_secs(10 * 60),
            artwork_stall: Duration::from_secs(45),
            poll: Duration::from_millis(500),
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Base {
    folders: u32,
    files: u32,
    identified: u32,
    warnings: u32,
}

struct Live {
    progress: ScanProgress,
    base: Base,
    last_emit: Instant,
}

struct Running {
    /// `None` = every enabled root.
    root_id: Option<i64>,
    policy: Policy,
    cancel: Arc<AtomicBool>,
    live: Arc<Mutex<Live>>,
}

pub struct Jobs {
    db: Db,
    settings: Arc<SettingsStore>,
    events: EventBus,
    importer: Importer,
    metadata: Arc<MetadataService>,
    tuning: JobTuning,
    /// Scans and synchronisations rewrite the library: one at a time.
    gate: tokio::sync::Mutex<()>,
    running: Mutex<HashMap<i64, Running>>,
    recent: Mutex<VecDeque<ScanProgress>>,
    requeue: Mutex<Option<RequeueFn>>,
}

impl Jobs {
    pub fn new(
        db: Db,
        settings: Arc<SettingsStore>,
        events: EventBus,
        importer: Importer,
        metadata: Arc<MetadataService>,
        tuning: JobTuning,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            settings,
            events,
            importer,
            metadata,
            tuning,
            gate: tokio::sync::Mutex::new(()),
            running: Mutex::new(HashMap::new()),
            recent: Mutex::new(VecDeque::new()),
            requeue: Mutex::new(None),
        })
    }

    pub fn gate(&self) -> &tokio::sync::Mutex<()> {
        &self.gate
    }

    pub fn set_requeue(&self, f: Option<RequeueFn>) {
        *self.requeue.lock().unwrap() = f;
    }

    /// Jobs that were running when the application stopped did not finish.
    pub async fn recover(&self) -> Result<()> {
        sqlx::query(
            "UPDATE scan_jobs SET state = 'interrupted', finished_at = ? WHERE state = 'running'",
        )
        .bind(now_secs())
        .execute(self.db.pool())
        .await?;
        sqlx::query(
            "UPDATE sync_jobs SET state = 'interrupted', finished_at = ? WHERE state = 'running'",
        )
        .bind(now_secs())
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        !self.running.lock().unwrap().is_empty()
    }

    /// Running jobs first, then the most recent finished ones.
    pub fn status(&self) -> Vec<ScanProgress> {
        let mut out: Vec<ScanProgress> = self
            .running
            .lock()
            .unwrap()
            .values()
            .map(|r| r.live.lock().unwrap().progress.clone())
            .collect();
        out.sort_by_key(|p| std::cmp::Reverse(p.job_id));
        let running: Vec<i64> = out.iter().map(|p| p.job_id).collect();
        out.extend(
            self.recent
                .lock()
                .unwrap()
                .iter()
                .filter(|p| !running.contains(&p.job_id))
                .cloned(),
        );
        out
    }

    pub fn cancel(&self, job_id: i64) -> bool {
        match self.running.lock().unwrap().get(&job_id) {
            Some(r) => {
                r.cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    pub fn cancel_all(&self) {
        for r in self.running.lock().unwrap().values() {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Starts a scan of one root (`Some`) or of every enabled root (`None`) and
    /// returns the job id immediately. A job that already covers the request with
    /// the same policy is joined instead of starting a second one.
    pub async fn start_scan(
        self: &Arc<Self>,
        root_id: Option<i64>,
        policy: Policy,
        kind: &str,
    ) -> Result<i64> {
        let all = roots::list(self.db.pool()).await?;
        let targets: Vec<RootRow> = match root_id {
            Some(id) => {
                let root = all
                    .into_iter()
                    .find(|r| r.id == id)
                    .ok_or_else(|| NoirError::not_found("library folder"))?;
                if !root.enabled {
                    return Err(NoirError::Conflict(
                        "This library folder is switched off. Enable it first.".into(),
                    ));
                }
                vec![root]
            }
            None => all.into_iter().filter(|r| r.enabled).collect(),
        };
        if targets.is_empty() {
            return Err(NoirError::Conflict(
                "There is no library folder to scan. Add one first.".into(),
            ));
        }
        {
            let running = self.running.lock().unwrap();
            let covering = running
                .iter()
                .find(|(_, r)| r.policy == policy && (r.root_id.is_none() || r.root_id == root_id));
            if let Some((id, _)) = covering {
                return Ok(*id);
            }
        }

        let started_at = now_secs();
        let res = sqlx::query(
            "INSERT INTO scan_jobs(root_id, kind, state, started_at) VALUES (?, ?, 'running', ?)",
        )
        .bind(root_id)
        .bind(kind)
        .bind(started_at)
        .execute(self.db.pool())
        .await?;
        let job_id = res.last_insert_rowid();
        let progress = ScanProgress {
            job_id,
            root_id,
            kind: kind.to_string(),
            phase: JobPhase::Walking,
            folders_discovered: 0,
            files_discovered: 0,
            items_identified: 0,
            metadata_matched: 0,
            metadata_pending: 0,
            artwork_downloaded: 0,
            needs_review: 0,
            warnings: 0,
            current: None,
            state: "running".into(),
            error: None,
            started_at,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let live = Arc::new(Mutex::new(Live {
            progress: progress.clone(),
            base: Base::default(),
            last_emit: Instant::now(),
        }));
        self.running.lock().unwrap().insert(
            job_id,
            Running {
                root_id,
                policy,
                cancel: cancel.clone(),
                live: live.clone(),
            },
        );
        self.events.emit(Event::ScanProgress(progress));

        let jobs = self.clone();
        tokio::spawn(async move {
            jobs.run(job_id, targets, policy, cancel, live).await;
        });
        Ok(job_id)
    }

    fn emit_now(&self, live: &Arc<Mutex<Live>>) {
        let snapshot = {
            let mut l = live.lock().unwrap();
            l.last_emit = Instant::now();
            l.progress.clone()
        };
        self.events.emit(Event::ScanProgress(snapshot));
    }

    fn update(&self, live: &Arc<Mutex<Live>>, f: impl FnOnce(&mut ScanProgress, Base)) {
        let mut l = live.lock().unwrap();
        let base = l.base;
        f(&mut l.progress, base);
    }

    async fn run(
        self: Arc<Self>,
        job_id: i64,
        targets: Vec<RootRow>,
        policy: Policy,
        cancel: Arc<AtomicBool>,
        live: Arc<Mutex<Live>>,
    ) {
        let _gate = self.gate.lock().await;
        let mut total = Tally::default();
        let mut warnings: Vec<ScanWarning> = Vec::new();
        let mut state = "completed";
        let mut error: Option<String> = None;
        let mut failures = 0usize;

        for root in &targets {
            if cancel.load(Ordering::Relaxed) {
                state = "cancelled";
                break;
            }
            let started = now_secs();
            if let Ok(mut conn) = self.db.pool().acquire().await {
                let _ = roots::scan_started(&mut conn, root.id, started).await;
            }
            let outcome = {
                let events = self.events.clone();
                let shared = live.clone();
                let callback = move |rp: &RootProgress| {
                    let snapshot = {
                        let mut l = shared.lock().unwrap();
                        let b = l.base;
                        let phase = if rp.folders_total == 0 {
                            JobPhase::Walking
                        } else {
                            JobPhase::Importing
                        };
                        // A change of phase is always worth telling the UI about at once;
                        // only the steady stream within a phase is throttled.
                        let phase_changed = l.progress.phase != phase;
                        l.progress.phase = phase;
                        l.progress.folders_discovered =
                            b.folders + rp.folders_discovered.max(rp.folders_total);
                        l.progress.files_discovered = b.files + rp.files_discovered;
                        l.progress.items_identified = b.identified + rp.folders_processed;
                        l.progress.warnings = b.warnings + rp.warnings;
                        l.progress.current = rp.current.clone();
                        if phase_changed || l.last_emit.elapsed() >= PROGRESS_INTERVAL {
                            l.last_emit = Instant::now();
                            Some(l.progress.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(p) = snapshot {
                        events.emit(Event::ScanProgress(p));
                    }
                };
                let run = RootRun::new(cancel.clone()).with_progress(&callback);
                let mut stability = bulk_stability(&self.settings.get());
                self.importer
                    .scan_root(root, policy, &mut stability, &run)
                    .await
            };
            match outcome {
                Ok(out) => {
                    {
                        let mut l = live.lock().unwrap();
                        l.base.folders += out.folders;
                        l.base.files += out.files;
                        l.base.identified += out.tally.folders;
                        l.base.warnings += out.warnings.len() as u32;
                    }
                    if let Ok(mut conn) = self.db.pool().acquire().await {
                        let _ = roots::scan_finished(&mut conn, root.id, now_secs(), out.available)
                            .await;
                    }
                    self.requeue_unsettled(root.id, &out.unsettled);
                    total.merge(&out.tally);
                    warnings.extend(out.warnings);
                }
                Err(NoirError::Cancelled) => {
                    state = "cancelled";
                    break;
                }
                Err(e) => {
                    warn!(root = %root.path, error = %e, "scan failed");
                    failures += 1;
                    error = Some(e.to_string());
                    if let Ok(mut conn) = self.db.pool().acquire().await {
                        let _ = roots::scan_finished(&mut conn, root.id, now_secs(), false).await;
                    }
                }
            }
        }
        if failures > 0 && failures == targets.len() {
            state = "failed";
        }

        // Titles that gained episodes get those episodes' details in the background
        // (a synchronisation does that itself). Asked for before the announcement,
        // which is what wakes the metadata worker.
        if !matches!(policy, Policy::Selected { .. }) && !total.grown_media.is_empty() {
            if let Err(e) = self
                .metadata
                .queue_episode_details(total.grown_media.iter().copied())
                .await
            {
                warn!(error = %e, "could not queue the details of the new episodes");
            }
        }
        // Let the UI and the metadata worker know, whatever the outcome: whatever
        // was imported before a cancellation is in the library.
        self.importer.announce(&total, "scan").await;

        if state == "completed" && !total.imported_media.is_empty() {
            let touched: Vec<i64> = total.imported_media.iter().copied().collect();
            if self.observe_matching(&live, &touched, &cancel).await {
                self.observe_artwork(&live, &touched, &cancel).await;
            }
            if cancel.load(Ordering::Relaxed) {
                state = "cancelled";
            }
        }
        self.finish(job_id, state, error, &total, &warnings, live)
            .await;
    }

    pub(crate) fn requeue_unsettled(&self, root_id: i64, folders: &[std::path::PathBuf]) {
        if folders.is_empty() {
            return;
        }
        let Some(f) = self.requeue.lock().unwrap().clone() else {
            return;
        };
        let after =
            Duration::from_millis(u64::from(self.settings.get().performance.file_stable_ms));
        for p in folders {
            f(root_id, Target::MediaFolder(p.clone()), after);
        }
    }

    async fn finish(
        &self,
        job_id: i64,
        state: &str,
        error: Option<String>,
        total: &Tally,
        warnings: &[ScanWarning],
        live: Arc<Mutex<Live>>,
    ) {
        let final_progress = {
            let mut l = live.lock().unwrap();
            l.progress.phase = JobPhase::Done;
            l.progress.state = state.to_string();
            l.progress.error = error.clone();
            l.progress.current = None;
            l.progress.clone()
        };
        let stats = serde_json::json!({
            "tally": total,
            "warnings": warnings.iter().take(50).map(|w| serde_json::json!({"path": w.path, "message": w.message})).collect::<Vec<_>>(),
            "warningCount": warnings.len(),
            "progress": final_progress,
        });
        if let Err(e) = sqlx::query(
            "UPDATE scan_jobs SET state = ?, finished_at = ?, stats = ?, error = ? WHERE id = ?",
        )
        .bind(state)
        .bind(now_secs())
        .bind(stats.to_string())
        .bind(error)
        .bind(job_id)
        .execute(self.db.pool())
        .await
        {
            warn!(error = %e, "could not record the finished scan");
        }
        info!(
            job_id,
            state,
            folders = total.folders,
            created = total.items_created,
            "scan finished"
        );
        {
            let mut recent = self.recent.lock().unwrap();
            recent.push_front(final_progress.clone());
            recent.truncate(HISTORY);
        }
        self.running.lock().unwrap().remove(&job_id);
        self.events.emit(Event::ScanProgress(final_progress));
    }

    // --- observing the background workers -------------------------------------------------

    /// Waits (bounded) while the worker matches the items this scan brought in.
    /// Returns `false` when the wait should not continue into the artwork phase.
    async fn observe_matching(
        &self,
        live: &Arc<Mutex<Live>>,
        touched: &[i64],
        cancel: &AtomicBool,
    ) -> bool {
        self.update(live, |p, _| p.phase = JobPhase::Metadata);
        let started = Instant::now();
        let mut last_change = Instant::now();
        let mut last_pending = u32::MAX;
        loop {
            let Ok((matched, pending, review)) = self.state_counts(touched).await else {
                return true;
            };
            self.update(live, |p, _| {
                p.metadata_matched = matched;
                p.metadata_pending = pending;
                p.needs_review = review;
            });
            self.emit_now(live);
            if pending == 0 {
                return true;
            }
            if pending != last_pending {
                last_pending = pending;
                last_change = Instant::now();
            }
            let offline = self.metadata.connectivity().online == Some(false);
            if cancel.load(Ordering::Relaxed)
                || offline
                || last_change.elapsed() > self.tuning.match_stall
                || started.elapsed() > self.tuning.match_wait_max
            {
                // matching carries on in the background; the library is usable now
                return !cancel.load(Ordering::Relaxed) && !offline;
            }
            tokio::time::sleep(self.tuning.poll).await;
        }
    }

    async fn observe_artwork(&self, live: &Arc<Mutex<Live>>, touched: &[i64], cancel: &AtomicBool) {
        self.update(live, |p, _| p.phase = JobPhase::Artwork);
        let started = Instant::now();
        let mut last_change = Instant::now();
        let mut last_pending = u32::MAX;
        loop {
            let Ok((ready, pending)) = self.artwork_counts(touched).await else {
                return;
            };
            self.update(live, |p, _| p.artwork_downloaded = ready);
            self.emit_now(live);
            if pending == 0 {
                return;
            }
            if pending != last_pending {
                last_pending = pending;
                last_change = Instant::now();
            }
            if cancel.load(Ordering::Relaxed)
                || self.metadata.connectivity().online == Some(false)
                || last_change.elapsed() > self.tuning.artwork_stall
                || started.elapsed() > self.tuning.artwork_wait_max
            {
                return;
            }
            tokio::time::sleep(self.tuning.poll).await;
        }
    }

    /// `(matched, pending, needs review)` among `ids`.
    async fn state_counts(&self, ids: &[i64]) -> Result<(u32, u32, u32)> {
        let (mut matched, mut pending, mut review) = (0u32, 0u32, 0u32);
        for chunk in ids.chunks(400) {
            let mut qb = QueryBuilder::<Sqlite>::new(
                "SELECT metadata_state, COUNT(*) FROM media_items WHERE id IN (",
            );
            let mut sep = qb.separated(", ");
            for id in chunk {
                sep.push_bind(*id);
            }
            sep.push_unseparated(") GROUP BY metadata_state");
            let rows: Vec<(String, i64)> = qb
                .build_query_as::<(String, i64)>()
                .fetch_all(self.db.pool())
                .await?;
            for (state, n) in rows {
                let n = n.max(0) as u32;
                match state.as_str() {
                    "matched" | "manual" => matched += n,
                    "pending" => pending += n,
                    _ => review += n,
                }
            }
        }
        Ok((matched, pending, review))
    }

    /// `(downloaded, still waiting)` artwork among the posters/backdrops of `ids`.
    async fn artwork_counts(&self, ids: &[i64]) -> Result<(u32, u32)> {
        let (mut ready, mut pending) = (0u32, 0u32);
        for chunk in ids.chunks(300) {
            let mut qb = QueryBuilder::<Sqlite>::new(
                "SELECT status, COUNT(*) FROM artwork_cache WHERE cache_key IN (
                    SELECT poster_cache_key FROM media_items WHERE poster_cache_key IS NOT NULL AND id IN (",
            );
            let mut sep = qb.separated(", ");
            for id in chunk {
                sep.push_bind(*id);
            }
            sep.push_unseparated(
                ") UNION SELECT backdrop_cache_key FROM media_items WHERE backdrop_cache_key IS NOT NULL AND id IN (",
            );
            let mut sep = qb.separated(", ");
            for id in chunk {
                sep.push_bind(*id);
            }
            sep.push_unseparated(")) GROUP BY status");
            let rows: Vec<(String, i64)> = qb
                .build_query_as::<(String, i64)>()
                .fetch_all(self.db.pool())
                .await?;
            for (status, n) in rows {
                let n = n.max(0) as u32;
                match status.as_str() {
                    "ready" => ready += n,
                    "pending" => pending += n,
                    _ => {}
                }
            }
        }
        Ok((ready, pending))
    }

    /// Past scans, newest first (for the diagnostics screen).
    pub async fn history(&self, limit: u32) -> Result<Vec<serde_json::Value>> {
        let rows: Vec<JobRow> = sqlx::query_as(
            "SELECT id, root_id, kind, state, started_at, finished_at, stats, error
                   FROM scan_jobs ORDER BY id DESC LIMIT ?",
        )
        .bind(i64::from(limit.clamp(1, 100)))
        .fetch_all(self.db.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, root_id, kind, state, started_at, finished_at, stats, error)| {
                serde_json::json!({
                    "jobId": id, "rootId": root_id, "kind": kind, "state": state,
                    "startedAt": started_at, "finishedAt": finished_at, "error": error,
                    "stats": serde_json::from_str::<serde_json::Value>(&stats).unwrap_or_default(),
                })
            })
            .collect())
    }
}

/// Convenience for tests and callers that want to wait for a job to end.
impl Jobs {
    pub async fn wait(&self, job_id: i64, timeout: Duration) -> Option<ScanProgress> {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.running.lock().unwrap().contains_key(&job_id) {
                return self
                    .recent
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|p| p.job_id == job_id)
                    .cloned();
            }
            if Instant::now() > deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// The set of items a tally says need matching, as a sorted vector.
pub fn touched_ids(tally: &Tally) -> Vec<i64> {
    tally
        .imported_media
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Kit;

    fn tuning() -> JobTuning {
        JobTuning {
            match_wait_max: Duration::from_secs(2),
            match_stall: Duration::from_millis(150),
            artwork_wait_max: Duration::from_secs(2),
            artwork_stall: Duration::from_millis(150),
            poll: Duration::from_millis(20),
        }
    }

    fn jobs(kit: &Kit) -> Arc<Jobs> {
        Jobs::new(
            kit.db.clone(),
            kit.settings.clone(),
            kit.events.clone(),
            kit.importer.clone(),
            kit.metadata.clone(),
            tuning(),
        )
    }

    const TREE: &[&str] = &[
        "Dune (2021),movie/Dune.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv",
        "Naruto,anime/Naruto - 001.mkv",
    ];

    fn progress_events(rx: &mut tokio::sync::broadcast::Receiver<Arc<Event>>) -> Vec<ScanProgress> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if let Event::ScanProgress(p) = &*e {
                out.push(p.clone());
            }
        }
        out
    }

    #[tokio::test]
    async fn a_scan_job_imports_reports_every_phase_and_is_recorded() {
        let kit = Kit::new().await;
        kit.add(TREE);
        let jobs = jobs(&kit);
        let mut rx = kit.events.subscribe();

        let id = jobs
            .start_scan(None, Policy::Everything, "initial")
            .await
            .unwrap();
        let done = jobs
            .wait(id, Duration::from_secs(20))
            .await
            .expect("job finishes");
        assert_eq!(
            (done.state.as_str(), done.phase),
            ("completed", JobPhase::Done)
        );
        assert_eq!(
            (
                done.folders_discovered,
                done.items_identified,
                done.warnings
            ),
            (3, 3, 0)
        );
        assert_eq!(done.files_discovered, 4);
        assert_eq!(kit.count("media_items").await, 3);
        // nothing could be matched (providers unreachable): the items wait, the scan does not
        assert_eq!((done.metadata_matched, done.metadata_pending), (0, 3));

        let events = progress_events(&mut rx);
        let phases: Vec<JobPhase> = events.iter().map(|p| p.phase).collect();
        let first = |ph: JobPhase| phases.iter().position(|p| *p == ph);
        let (walk, import, meta, art, fin) = (
            first(JobPhase::Walking),
            first(JobPhase::Importing),
            first(JobPhase::Metadata),
            first(JobPhase::Artwork),
            first(JobPhase::Done),
        );
        assert!(
            walk < import && import < meta && meta < art && art < fin,
            "{phases:?}"
        );
        assert!(events.iter().all(|p| p.job_id == id));
        assert_eq!(events.first().unwrap().state, "running");
        assert_eq!(events.last().unwrap().state, "completed");

        // recorded: history, root timestamps, status
        let hist = jobs.history(5).await.unwrap();
        assert_eq!(hist[0]["jobId"], id);
        assert_eq!(hist[0]["state"], "completed");
        assert_eq!(hist[0]["stats"]["tally"]["itemsCreated"], 3);
        let root = roots::get(kit.db.pool(), kit.root.id)
            .await
            .unwrap()
            .unwrap();
        assert!(root.last_successful_scan_at.is_some());
        assert_eq!(jobs.status()[0].job_id, id);
        assert!(!jobs.is_running());

        // running it again changes nothing and finishes without waiting for any matcher
        let id2 = jobs
            .start_scan(Some(kit.root.id), Policy::Everything, "rescan")
            .await
            .unwrap();
        assert_ne!(id, id2);
        let again = jobs.wait(id2, Duration::from_secs(20)).await.unwrap();
        assert_eq!(
            (again.state.as_str(), again.items_identified),
            ("completed", 3)
        );
        assert_eq!(kit.count("media_items").await, 3);
        assert_eq!(jobs.status().iter().filter(|p| p.job_id == id2).count(), 1);
    }

    #[tokio::test]
    async fn a_request_for_a_scan_that_is_already_running_joins_it() {
        let kit = Kit::new().await;
        kit.add(TREE);
        let jobs = jobs(&kit);
        let hold = jobs.gate().lock().await; // keeps the job from starting
        let a = jobs
            .start_scan(None, Policy::Automatic, "reconcile")
            .await
            .unwrap();
        let b = jobs
            .start_scan(Some(kit.root.id), Policy::Automatic, "reconcile")
            .await
            .unwrap();
        assert_eq!(a, b, "same coverage and policy: one job");
        let c = jobs
            .start_scan(None, Policy::Everything, "rescan")
            .await
            .unwrap();
        assert_ne!(
            a, c,
            "an explicit rescan is not satisfied by a background one"
        );
        assert!(jobs.is_running());
        drop(hold);
        jobs.wait(a, Duration::from_secs(20)).await.unwrap();
        jobs.wait(c, Duration::from_secs(20)).await.unwrap();
        // the automatic job honoured the settings (ask first), the explicit one imported
        assert_eq!(kit.count("media_items").await, 3);
    }

    #[tokio::test]
    async fn a_cancelled_job_stops_before_importing_anything() {
        let kit = Kit::new().await;
        kit.add(TREE);
        let jobs = jobs(&kit);
        let hold = jobs.gate().lock().await;
        let id = jobs
            .start_scan(None, Policy::Everything, "rescan")
            .await
            .unwrap();
        assert!(jobs.cancel(id));
        assert!(!jobs.cancel(id + 100));
        drop(hold);
        let done = jobs.wait(id, Duration::from_secs(20)).await.unwrap();
        assert_eq!(done.state, "cancelled");
        assert_eq!(kit.count("media_items").await, 0);
        let hist = jobs.history(1).await.unwrap();
        assert_eq!(hist[0]["state"], "cancelled");
    }

    #[tokio::test]
    async fn nothing_to_scan_is_reported_not_ignored() {
        let kit = Kit::new().await;
        let jobs = jobs(&kit);
        assert!(matches!(
            jobs.start_scan(Some(9999), Policy::Everything, "rescan")
                .await,
            Err(NoirError::NotFound(_))
        ));
        let mut conn = kit.db.pool().acquire().await.unwrap();
        roots::set_enabled(&mut conn, kit.root.id, false)
            .await
            .unwrap();
        drop(conn);
        assert!(matches!(
            jobs.start_scan(Some(kit.root.id), Policy::Everything, "rescan")
                .await,
            Err(NoirError::Conflict(_))
        ));
        assert!(matches!(
            jobs.start_scan(None, Policy::Everything, "rescan").await,
            Err(NoirError::Conflict(_))
        ));
    }

    #[tokio::test]
    async fn jobs_left_running_by_a_crash_are_marked_interrupted() {
        let kit = Kit::new().await;
        sqlx::query(
            "INSERT INTO scan_jobs(kind, state, started_at) VALUES ('rescan', 'running', 1)",
        )
        .execute(kit.db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sync_jobs(operations, state, started_at) VALUES ('{}', 'running', 1)",
        )
        .execute(kit.db.pool())
        .await
        .unwrap();
        jobs(&kit).recover().await.unwrap();
        let states: Vec<(String,)> =
            sqlx::query_as("SELECT state FROM scan_jobs UNION ALL SELECT state FROM sync_jobs")
                .fetch_all(kit.db.pool())
                .await
                .unwrap();
        assert!(states.iter().all(|s| s.0 == "interrupted"), "{states:?}");
    }

    #[tokio::test]
    async fn folders_with_files_still_being_written_are_handed_back_to_the_watcher() {
        let kit = Kit::new().await;
        crate::testutil::tree(&kit.path(), &["Dune (2021),movie/Dune.mkv"]); // brand new: not aged
        let jobs = jobs(&kit);
        let asked: Arc<Mutex<Vec<(i64, Target, Duration)>>> = Arc::default();
        let sink = asked.clone();
        jobs.set_requeue(Some(Arc::new(move |root, target, after| {
            sink.lock().unwrap().push((root, target, after));
        })));
        let id = jobs
            .start_scan(None, Policy::Everything, "rescan")
            .await
            .unwrap();
        let done = jobs.wait(id, Duration::from_secs(20)).await.unwrap();
        assert_eq!(done.state, "completed");
        assert_eq!(
            kit.count("media_items").await,
            0,
            "not imported while it is still arriving"
        );
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, kit.root.id);
        assert_eq!(
            asked[0].1,
            Target::MediaFolder(kit.path().join("Dune (2021),movie"))
        );
        assert_eq!(asked[0].2, Duration::from_millis(3000));
    }
}
