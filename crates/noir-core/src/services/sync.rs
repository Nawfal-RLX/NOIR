//! The synchronisation behind Settings → Confirm.
//!
//! Settings has one persistent switch per operation - *Update New Episodes*,
//! *Update New Shows & Movies* and *Refresh Metadata* - and a Confirm button.
//! Confirm runs the operations that are switched on and **only** those: an
//! operation that is switched off is reported as skipped and never performed,
//! whatever the caller asked for. *Refresh Metadata* runs for the titles chosen in
//! its dialog.
//!
//! The operations run one after the other and are independent of each other. A
//! failure is recorded against its operation, the next operation still runs, and
//! whatever an operation had already achieved is kept. Every operation reports
//! its own progress and a one-line summary; the run as a whole is recorded in
//! `sync_jobs` and announced with `sync-progress` events.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use tracing::{info, warn};

use crate::config::SettingsStore;
use crate::database::repo::{media, roots};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::metadata::{refresh_was_deferred, MatchOutcome, MetadataService};
use crate::models::{
    OperationKind, OperationState, OperationStatus, RefreshFields, RefreshRequest, SyncProgress,
    SyncRequest,
};
use crate::services::events::{Event, EventBus};
use crate::services::importer::{bulk_stability, Importer, Policy, RootProgress, RootRun, Tally};
use crate::services::jobs::Jobs;
use crate::util::now_secs;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
/// Problems listed per operation; the count is always exact.
const MAX_ERRORS: usize = 40;
const HISTORY: i64 = 20;

/// What *Update New Episodes* asks of the provider for the shows that gained episodes.
const NEW_EPISODE_FIELDS: RefreshFields = RefreshFields {
    details: false,
    artwork: true,
    episodes: true,
};

struct Live {
    progress: SyncProgress,
    last_emit: Instant,
}

struct Running {
    job_id: i64,
    cancel: Arc<AtomicBool>,
    live: Arc<Mutex<Live>>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    last: Option<SyncProgress>,
}

pub struct SyncService {
    db: Db,
    settings: Arc<SettingsStore>,
    events: EventBus,
    jobs: Arc<Jobs>,
    importer: Importer,
    metadata: Arc<MetadataService>,
    /// Makes "is one running? / register this one" atomic.
    start_lock: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

impl SyncService {
    pub fn new(
        db: Db,
        settings: Arc<SettingsStore>,
        events: EventBus,
        jobs: Arc<Jobs>,
        importer: Importer,
        metadata: Arc<MetadataService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            settings,
            events,
            jobs,
            importer,
            metadata,
            start_lock: tokio::sync::Mutex::new(()),
            state: Mutex::new(State::default()),
        })
    }

    pub fn is_running(&self) -> bool {
        self.state.lock().unwrap().running.is_some()
    }

    /// The run in progress, or else the last one that finished (this session, or
    /// the recorded one after a restart).
    pub async fn status(&self) -> Result<Option<SyncProgress>> {
        {
            let st = self.state.lock().unwrap();
            if let Some(r) = &st.running {
                return Ok(Some(r.live.lock().unwrap().progress.clone()));
            }
            if let Some(last) = &st.last {
                return Ok(Some(last.clone()));
            }
        }
        Ok(self.history(1).await?.into_iter().next())
    }

    /// Finished runs, newest first.
    pub async fn history(&self, limit: u32) -> Result<Vec<SyncProgress>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT summary FROM sync_jobs WHERE state != 'running' ORDER BY id DESC LIMIT ?",
        )
        .bind(i64::from(limit).clamp(1, HISTORY))
        .fetch_all(self.db.pool())
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(s,)| serde_json::from_str::<SyncProgress>(&s).ok())
            .collect())
    }

    /// Asks the run in progress to stop. What it already did stays.
    pub fn cancel(&self) -> bool {
        match &self.state.lock().unwrap().running {
            Some(r) => {
                r.cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// Waits for a run to finish (tests and the engine's blocking helpers).
    pub async fn wait(&self, job_id: i64, timeout: Duration) -> Option<SyncProgress> {
        let started = Instant::now();
        loop {
            {
                let st = self.state.lock().unwrap();
                let running = st.running.as_ref().map(|r| r.job_id);
                if running != Some(job_id) {
                    if let Some(last) = st.last.as_ref().filter(|l| l.job_id == job_id) {
                        return Some(last.clone());
                    }
                }
            }
            if started.elapsed() > timeout {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    /// Checks the request, records it and starts running it. Returns the job id at
    /// once; progress arrives as `sync-progress` events.
    pub async fn start(self: &Arc<Self>, req: SyncRequest) -> Result<i64> {
        let _start = self.start_lock.lock().await;
        if self.is_running() {
            return Err(NoirError::Conflict(
                "A synchronisation is already running.".into(),
            ));
        }
        let plan = self.plan(&req).await?;
        let started_at = now_secs();
        let operations = serde_json::to_string(&req)?;
        let job_id = sqlx::query(
            "INSERT INTO sync_jobs(operations, state, started_at) VALUES (?, 'running', ?)",
        )
        .bind(operations)
        .bind(started_at)
        .execute(self.db.pool())
        .await?
        .last_insert_rowid();

        let progress = SyncProgress {
            job_id,
            state: "running".into(),
            operations: plan.operations,
            started_at,
            finished_at: None,
        };
        let live = Arc::new(Mutex::new(Live {
            progress: progress.clone(),
            last_emit: Instant::now(),
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        self.state.lock().unwrap().running = Some(Running {
            job_id,
            cancel: cancel.clone(),
            live: live.clone(),
        });
        self.events.emit(Event::SyncProgress(progress));

        let svc = self.clone();
        tokio::spawn(async move {
            svc.run(job_id, plan.refresh, cancel, live).await;
        });
        Ok(job_id)
    }

    // --- planning -----------------------------------------------------------------------

    /// Applies the switches in Settings to the request and checks that what is left
    /// can run.
    async fn plan(&self, req: &SyncRequest) -> Result<Plan> {
        let st = self.settings.get();
        let mut operations: Vec<OperationStatus> = Vec::new();
        let mut refresh: Option<RefreshRequest> = None;
        let mut runnable = 0usize;

        let mut consider = |kind: OperationKind, asked: bool, enabled: bool| {
            if !asked {
                return false;
            }
            if enabled {
                operations.push(OperationStatus::new(kind, OperationState::Pending));
                runnable += 1;
            } else {
                let mut o = OperationStatus::new(kind, OperationState::Skipped);
                o.message = Some("Turned off in Settings, so it was not run.".into());
                operations.push(o);
            }
            enabled
        };
        consider(
            OperationKind::NewEpisodes,
            req.new_episodes,
            st.sync.update_new_episodes,
        );
        consider(
            OperationKind::NewShows,
            req.new_shows,
            st.sync.update_new_shows,
        );
        let run_refresh = consider(
            OperationKind::RefreshMetadata,
            req.refresh.is_some(),
            st.sync.refresh_metadata,
        );

        if operations.is_empty() {
            return Err(NoirError::invalid(
                "Nothing is selected. Choose at least one operation to run.",
            ));
        }
        if runnable == 0 {
            return Err(NoirError::invalid(
                "Every selected operation is turned off in Settings. Switch one on first.",
            ));
        }

        // the library operations need a library
        let wants_library = operations.iter().any(|o| {
            o.state == OperationState::Pending
                && matches!(o.kind, OperationKind::NewEpisodes | OperationKind::NewShows)
        });
        if wants_library && self.enabled_roots().await?.is_empty() {
            return Err(NoirError::invalid(
                "There is no library folder to look at. Add one in Settings → Library first.",
            ));
        }

        if run_refresh {
            let r = req.refresh.clone().unwrap_or_default();
            if !r.fields.any() {
                return Err(NoirError::invalid(
                    "Choose what to refresh: details, artwork or episodes.",
                ));
            }
            let mut ids = r.media_ids.clone();
            ids.sort_unstable();
            ids.dedup();
            if ids.is_empty() {
                return Err(NoirError::invalid("Choose at least one title to refresh."));
            }
            let mut known = Vec::with_capacity(ids.len());
            for id in ids {
                if media::get(self.db.pool(), id).await?.is_some() {
                    known.push(id);
                }
            }
            if known.is_empty() {
                return Err(NoirError::not_found("the selected titles"));
            }
            if let Some(o) = operations
                .iter_mut()
                .find(|o| o.kind == OperationKind::RefreshMetadata)
            {
                o.total = known.len() as u32;
            }
            refresh = Some(RefreshRequest {
                media_ids: known,
                fields: r.fields,
            });
        }
        Ok(Plan {
            operations,
            refresh,
        })
    }

    async fn enabled_roots(&self) -> Result<Vec<roots::RootRow>> {
        Ok(roots::list(self.db.pool())
            .await?
            .into_iter()
            .filter(|r| r.enabled)
            .collect())
    }

    // --- progress bookkeeping ---------------------------------------------------------------

    /// Changes one operation's status. The update is announced at once when `force`
    /// is set (state changes) and otherwise at most every [`PROGRESS_INTERVAL`].
    fn update(
        &self,
        live: &Arc<Mutex<Live>>,
        kind: OperationKind,
        force: bool,
        f: impl FnOnce(&mut OperationStatus),
    ) {
        let snapshot = {
            let mut l = live.lock().unwrap();
            if let Some(op) = l.progress.operations.iter_mut().find(|o| o.kind == kind) {
                f(op);
            }
            if force || l.last_emit.elapsed() >= PROGRESS_INTERVAL {
                l.last_emit = Instant::now();
                Some(l.progress.clone())
            } else {
                None
            }
        };
        if let Some(p) = snapshot {
            self.events.emit(Event::SyncProgress(p));
        }
    }

    fn is_pending(live: &Arc<Mutex<Live>>, kind: OperationKind) -> bool {
        live.lock()
            .unwrap()
            .progress
            .operations
            .iter()
            .any(|o| o.kind == kind && o.state == OperationState::Pending)
    }

    // --- the run --------------------------------------------------------------------------------

    async fn run(
        self: Arc<Self>,
        job_id: i64,
        refresh: Option<RefreshRequest>,
        cancel: Arc<AtomicBool>,
        live: Arc<Mutex<Live>>,
    ) {
        let library = [
            (
                OperationKind::NewEpisodes,
                Policy::Selected {
                    new_media: false,
                    new_episodes: true,
                },
            ),
            (
                OperationKind::NewShows,
                Policy::Selected {
                    new_media: true,
                    new_episodes: false,
                },
            ),
        ];
        for (kind, policy) in library {
            if !Self::is_pending(&live, kind) {
                continue;
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            self.library_operation(kind, policy, &cancel, &live).await;
        }
        if let Some(r) = refresh {
            if Self::is_pending(&live, OperationKind::RefreshMetadata)
                && !cancel.load(Ordering::Relaxed)
            {
                self.refresh_operation(&r, &cancel, &live).await;
            }
        }
        self.finish(job_id, &cancel, live).await;
    }

    /// One pass over the library roots that imports what the operation covers.
    async fn library_operation(
        &self,
        kind: OperationKind,
        policy: Policy,
        cancel: &Arc<AtomicBool>,
        live: &Arc<Mutex<Live>>,
    ) {
        self.update(live, kind, true, |o| {
            o.state = OperationState::Running;
            o.message = Some("Waiting for the library to be free…".into());
        });
        let roots = match self.enabled_roots().await {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => {
                self.update(live, kind, true, |o| {
                    o.state = OperationState::Skipped;
                    o.message = Some("No library folder is switched on.".into());
                });
                return;
            }
            Err(e) => {
                self.fail(live, kind, &e);
                return;
            }
        };

        // scans and synchronisations rewrite the library one at a time
        let gate = self.jobs.gate().lock().await;
        self.update(live, kind, true, |o| o.message = None);

        let mut total = Tally::default();
        let mut errors: Vec<String> = Vec::new();
        let mut failed = 0u32;
        let mut unreadable_roots = 0usize;
        let mut cancelled = false;
        let (mut done_before, mut total_before) = (0u32, 0u32);

        for root in &roots {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            if let Ok(mut conn) = self.db.pool().acquire().await {
                let _ = roots::scan_started(&mut conn, root.id, now_secs()).await;
            }
            let progress = |rp: &RootProgress| {
                let (b_done, b_total) = (done_before, total_before);
                self.update(live, kind, false, |o| {
                    o.processed = b_done + rp.folders_processed;
                    o.total = b_total + rp.folders_total;
                    o.added = match kind {
                        OperationKind::NewEpisodes => rp.tally.episodes_added,
                        _ => rp.tally.items_created,
                    };
                });
            };
            let run = RootRun::new(cancel.clone()).with_progress(&progress);
            let mut stability = bulk_stability(&self.settings.get());
            let outcome = self
                .importer
                .scan_root(root, policy, &mut stability, &run)
                .await;
            match outcome {
                Ok(out) => {
                    if let Ok(mut conn) = self.db.pool().acquire().await {
                        let _ = roots::scan_finished(&mut conn, root.id, now_secs(), out.available)
                            .await;
                    }
                    self.jobs.requeue_unsettled(root.id, &out.unsettled);
                    done_before += out.tally.folders;
                    total_before += out.folders;
                    failed += out.tally.failed;
                    if !out.available {
                        unreadable_roots += 1;
                        failed += 1;
                    }
                    for w in &out.warnings {
                        if errors.len() < MAX_ERRORS {
                            errors.push(format!("{}: {}", w.path, w.message));
                        }
                    }
                    total.merge(&out.tally);
                }
                Err(NoirError::Cancelled) => {
                    cancelled = true;
                    break;
                }
                Err(e) => {
                    warn!(root = %root.path, error = %e, "synchronisation could not read a library folder");
                    unreadable_roots += 1;
                    failed += 1;
                    if errors.len() < MAX_ERRORS {
                        errors.push(format!("{}: {e}", root.path));
                    }
                    if let Ok(mut conn) = self.db.pool().acquire().await {
                        let _ = roots::scan_finished(&mut conn, root.id, now_secs(), false).await;
                    }
                }
            }
        }
        drop(gate);
        // what was imported is in the library whatever happened next: tell the UI and
        // wake the metadata worker for the new items
        self.importer.announce(&total, "sync").await;

        let (added, updated) = match kind {
            OperationKind::NewEpisodes => (total.episodes_added, total.grown_media.len() as u32),
            _ => (total.items_created, 0),
        };
        self.update(live, kind, true, |o| {
            o.added = added;
            o.updated = updated;
            o.failed = failed;
            o.errors = errors.clone();
        });

        // New episodes: the shows that gained them get their episode details (titles,
        // descriptions, stills) from the provider - when it can be reached.
        let mut refreshed = RefreshTally::default();
        if kind == OperationKind::NewEpisodes && !cancelled && !total.grown_media.is_empty() {
            let ids: Vec<i64> = total.grown_media.iter().copied().collect();
            let n = ids.len() as u32;
            self.update(live, kind, true, |o| {
                o.total += n;
                o.message = Some("Fetching details for the new episodes…".into());
            });
            let base = done_before;
            refreshed = self
                .refresh_many(&ids, NEW_EPISODE_FIELDS, cancel, |t| {
                    self.update(live, kind, false, |o| {
                        o.processed = base + t.processed;
                    });
                })
                .await;
            cancelled = cancelled || refreshed.cancelled;
        }

        let cancelled = cancelled || cancel.load(Ordering::Relaxed);
        let state = if cancelled {
            OperationState::Cancelled
        } else if unreadable_roots == roots.len() {
            OperationState::Failed
        } else {
            OperationState::Completed
        };
        let message = match kind {
            OperationKind::NewEpisodes => new_episodes_message(&total, &refreshed, cancelled),
            _ => new_shows_message(&total, cancelled),
        };
        let (rf, rq) = (refreshed.failed, refreshed.queued);
        let rerrors = refreshed.errors;
        self.update(live, kind, true, |o| {
            o.state = state;
            o.failed += rf;
            o.queued = rq;
            for e in rerrors {
                if o.errors.len() < MAX_ERRORS {
                    o.errors.push(e);
                }
            }
            o.processed = o.total;
            o.message = Some(message);
        });
    }

    /// Refreshes the chosen titles from the providers.
    async fn refresh_operation(
        &self,
        req: &RefreshRequest,
        cancel: &Arc<AtomicBool>,
        live: &Arc<Mutex<Live>>,
    ) {
        let kind = OperationKind::RefreshMetadata;
        let total = req.media_ids.len() as u32;
        self.update(live, kind, true, |o| {
            o.state = OperationState::Running;
            o.total = total;
        });
        let t = self
            .refresh_many(&req.media_ids, req.fields, cancel, |t| {
                let (done, updated, failed, queued) = (t.processed, t.updated, t.failed, t.queued);
                self.update(live, kind, false, |o| {
                    o.processed = done;
                    o.updated = updated;
                    o.failed = failed;
                    o.queued = queued;
                });
            })
            .await;
        let cancelled = t.cancelled || cancel.load(Ordering::Relaxed);
        let state = if cancelled {
            OperationState::Cancelled
        } else if t.updated == 0 && t.queued == 0 && t.needs_choice == 0 && t.failed > 0 {
            OperationState::Failed
        } else {
            OperationState::Completed
        };
        let message = refresh_message(&t, total, cancelled);
        self.update(live, kind, true, |o| {
            o.state = state;
            o.processed = t.processed;
            o.updated = t.updated;
            o.failed = t.failed;
            o.queued = t.queued;
            o.errors = t.errors;
            o.message = Some(message);
        });
    }

    /// Refreshes many titles with the configured concurrency. A title that fails does
    /// not stop the others; each one is counted where it belongs.
    async fn refresh_many(
        &self,
        ids: &[i64],
        fields: RefreshFields,
        cancel: &AtomicBool,
        mut each: impl FnMut(&RefreshTally),
    ) -> RefreshTally {
        let concurrency = usize::from(self.settings.get().performance.metadata_concurrency).max(1);
        let mut tally = RefreshTally::default();
        let mut results = futures::stream::iter(ids.iter().copied())
            .map(|id| async move {
                if cancel.load(Ordering::Relaxed) {
                    return (id, None);
                }
                (id, Some(self.metadata.refresh(id, fields, true).await))
            })
            .buffer_unordered(concurrency);
        while let Some((id, result)) = results.next().await {
            match result {
                None => tally.cancelled = true,
                Some(r) => {
                    tally.processed += 1;
                    self.classify(id, r, &mut tally).await;
                }
            }
            each(&tally);
        }
        tally
    }

    async fn classify(
        &self,
        id: i64,
        result: Result<crate::metadata::RefreshOutcome>,
        t: &mut RefreshTally,
    ) {
        match result {
            Ok(o) => match o.rematch {
                None => {
                    t.updated += 1;
                    t.episodes_written += o.episodes_written;
                    if o.partial {
                        t.partial += 1;
                    }
                }
                Some(MatchOutcome::Matched { .. }) => t.updated += 1,
                Some(MatchOutcome::Ambiguous { .. } | MatchOutcome::NotFound) => {
                    t.needs_choice += 1;
                }
                Some(MatchOutcome::NeedsCredentials) => {
                    t.queued += 1;
                    t.credential_missing = true;
                }
                Some(MatchOutcome::Offline) => {
                    t.queued += 1;
                    t.offline = true;
                }
                Some(MatchOutcome::Retry { .. }) => t.queued += 1,
                Some(MatchOutcome::Failed { message }) => {
                    t.failed += 1;
                    let title = self.title_of(id).await;
                    t.error(format!("{title}: {message}"));
                }
                Some(MatchOutcome::Skipped) => {}
            },
            Err(e) if refresh_was_deferred(&e) => {
                t.queued += 1;
                match e {
                    NoirError::MissingCredentials { .. } | NoirError::InvalidCredentials { .. } => {
                        t.credential_missing = true;
                    }
                    NoirError::RateLimited { .. } => t.rate_limited = true,
                    _ => t.offline = true,
                }
            }
            Err(e) => {
                t.failed += 1;
                let title = self.title_of(id).await;
                t.error(format!("{title}: {e}"));
            }
        }
    }

    async fn title_of(&self, id: i64) -> String {
        match media::get(self.db.pool(), id).await {
            Ok(Some(m)) => m.title,
            _ => format!("Item {id}"),
        }
    }

    fn fail(&self, live: &Arc<Mutex<Live>>, kind: OperationKind, e: &NoirError) {
        let text = e.to_string();
        self.update(live, kind, true, |o| {
            o.state = OperationState::Failed;
            o.failed += 1;
            o.message = Some(text.clone());
            o.errors.push(text);
        });
    }

    /// Settles every operation, records the run and announces the summary.
    async fn finish(&self, job_id: i64, cancel: &AtomicBool, live: Arc<Mutex<Live>>) {
        let cancelled = cancel.load(Ordering::Relaxed);
        let finished = {
            let mut l = live.lock().unwrap();
            for op in &mut l.progress.operations {
                match op.state {
                    OperationState::Pending => {
                        op.state = if cancelled {
                            OperationState::Cancelled
                        } else {
                            OperationState::Skipped
                        };
                        op.message = Some(if cancelled {
                            "Stopped before it started.".into()
                        } else {
                            "Not run.".into()
                        });
                    }
                    OperationState::Running => {
                        // only reachable when the task ended abnormally
                        op.state = OperationState::Failed;
                        op.message
                            .get_or_insert_with(|| "Stopped unexpectedly.".into());
                    }
                    _ => {}
                }
            }
            let attempted: Vec<&OperationStatus> = l
                .progress
                .operations
                .iter()
                .filter(|o| o.state != OperationState::Skipped)
                .collect();
            let state = if cancelled {
                "cancelled"
            } else if !attempted.is_empty()
                && attempted.iter().all(|o| o.state == OperationState::Failed)
            {
                "failed"
            } else {
                "completed"
            };
            l.progress.state = state.into();
            l.progress.finished_at = Some(now_secs());
            l.progress.clone()
        };
        let error = finished
            .operations
            .iter()
            .find(|o| o.state == OperationState::Failed)
            .and_then(|o| o.message.clone())
            .filter(|_| finished.state == "failed");
        let summary = serde_json::to_string(&finished).unwrap_or_else(|_| "{}".into());
        if let Err(e) = sqlx::query(
            "UPDATE sync_jobs SET state = ?, finished_at = ?, summary = ?, error = ? WHERE id = ?",
        )
        .bind(&finished.state)
        .bind(finished.finished_at)
        .bind(summary)
        .bind(error)
        .bind(job_id)
        .execute(self.db.pool())
        .await
        {
            warn!(error = %e, "could not record the synchronisation");
        }
        info!(job_id, state = %finished.state, "synchronisation finished");
        {
            let mut st = self.state.lock().unwrap();
            st.running = None;
            st.last = Some(finished.clone());
        }
        self.events.emit(Event::SyncProgress(finished));
    }
}

struct Plan {
    operations: Vec<OperationStatus>,
    refresh: Option<RefreshRequest>,
}

#[derive(Debug, Default)]
struct RefreshTally {
    processed: u32,
    updated: u32,
    failed: u32,
    queued: u32,
    /// Matching ran instead of a refresh and found no confident answer.
    needs_choice: u32,
    partial: u32,
    episodes_written: u32,
    errors: Vec<String>,
    credential_missing: bool,
    offline: bool,
    rate_limited: bool,
    cancelled: bool,
}

impl RefreshTally {
    fn error(&mut self, e: String) {
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(e);
        }
    }
}

// --- wording ------------------------------------------------------------------------------------

fn n(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn why_queued(t: &RefreshTally) -> &'static str {
    if t.credential_missing {
        "add your TMDB access token in Settings → Metadata and they update by themselves"
    } else if t.rate_limited {
        "the provider asked to slow down; they update by themselves shortly"
    } else if t.offline {
        "the provider cannot be reached; they update by themselves once it can"
    } else {
        "they will be tried again automatically"
    }
}

fn new_episodes_message(total: &Tally, r: &RefreshTally, cancelled: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if total.episodes_added == 0 {
        parts.push("No new episodes found".into());
    } else {
        parts.push(format!(
            "Added {} to {}",
            n(total.episodes_added, "episode", "episodes"),
            n(total.grown_media.len() as u32, "show", "shows")
        ));
    }
    if r.updated > 0 {
        parts.push(format!(
            "episode details updated for {}",
            n(r.updated, "show", "shows")
        ));
    }
    if r.queued > 0 {
        parts.push(format!(
            "details for {} queued ({})",
            n(r.queued, "show", "shows"),
            why_queued(r)
        ));
    }
    if r.failed > 0 {
        parts.push(format!(
            "details failed for {}",
            n(r.failed, "show", "shows")
        ));
    }
    if total.deferred > 0 {
        parts.push(format!(
            "{} still being copied, picked up when done",
            n(total.deferred, "folder", "folders")
        ));
    }
    if total.failed > 0 {
        parts.push(format!(
            "{} could not be read",
            n(total.failed, "folder", "folders")
        ));
    }
    if cancelled {
        parts.push("stopped before finishing".into());
    }
    let mut text = parts.join(" · ");
    text.push('.');
    text
}

fn new_shows_message(total: &Tally, cancelled: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if total.items_created == 0 {
        parts.push("No new shows or movies found".into());
    } else {
        parts.push(format!(
            "Added {}; their details and artwork are fetched in the background",
            n(total.items_created, "title", "titles")
        ));
    }
    if total.deferred > 0 {
        parts.push(format!(
            "{} still being copied, picked up when done",
            n(total.deferred, "folder", "folders")
        ));
    }
    if total.failed > 0 {
        parts.push(format!(
            "{} could not be imported",
            n(total.failed, "folder", "folders")
        ));
    }
    if cancelled {
        parts.push("stopped before finishing".into());
    }
    let mut text = parts.join(" · ");
    text.push('.');
    text
}

fn refresh_message(t: &RefreshTally, total: u32, cancelled: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if t.updated > 0 {
        parts.push(format!(
            "Refreshed {} of {}",
            t.updated,
            n(total, "title", "titles")
        ));
    }
    if t.partial > 0 {
        parts.push(format!(
            "{} only partly (some seasons could not be loaded)",
            t.partial
        ));
    }
    if t.needs_choice > 0 {
        parts.push(format!(
            "{} could not be matched with confidence and need your choice",
            n(t.needs_choice, "title", "titles")
        ));
    }
    if t.queued > 0 {
        parts.push(format!(
            "{} queued ({})",
            n(t.queued, "title", "titles"),
            why_queued(t)
        ));
    }
    if t.failed > 0 {
        parts.push(format!("{} failed", n(t.failed, "title", "titles")));
    }
    if cancelled {
        parts.push("stopped before finishing".into());
    }
    if parts.is_empty() {
        parts.push("Nothing to refresh".into());
    }
    let mut text = parts.join(" · ");
    text.push('.');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::ProviderEndpoints;
    use crate::models::RefreshFields;
    use crate::services::importer::Stability;
    use crate::services::jobs::JobTuning;
    use crate::services::watch;
    use crate::testutil::Kit;
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    struct World {
        kit: Kit,
        jobs: Arc<Jobs>,
        sync: Arc<SyncService>,
        server: MockServer,
    }

    impl World {
        /// The providers answer from a local mock server.
        async fn new() -> Self {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/configuration"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"images": {
                    "base_url": "http://image.tmdb.org/t/p/", "secure_base_url": "https://img.example/t/p/",
                    "poster_sizes": ["w185", "w500", "original"], "backdrop_sizes": ["w780", "w1280", "original"],
                    "still_sizes": ["w185", "w300", "original"]
                }})))
                .mount(&server)
                .await;
            let kit = Kit::with_endpoints(ProviderEndpoints {
                tmdb_api: server.uri(),
                tmdb_image_base: Some(format!("{}/img", server.uri())),
                anilist_api: format!("{}/graphql", server.uri()),
            })
            .await;
            kit.secrets.set_tmdb_credential(Some(KEY.into())).unwrap();
            Self::wire(kit, server).await
        }

        /// Nothing answers: connections are refused.
        async fn offline() -> Self {
            let kit = Kit::new().await;
            kit.secrets.set_tmdb_credential(Some(KEY.into())).unwrap();
            Self::wire(kit, MockServer::start().await).await
        }

        async fn wire(kit: Kit, server: MockServer) -> Self {
            // all three operations are on, like a user who ticked them in Settings
            kit.patch(json!({"sync": {"refreshMetadata": true}})).await;
            let jobs = Jobs::new(
                kit.db.clone(),
                kit.settings.clone(),
                kit.events.clone(),
                kit.importer.clone(),
                kit.metadata.clone(),
                JobTuning::default(),
            );
            let sync = Self::service(&kit, &jobs);
            Self {
                kit,
                jobs,
                sync,
                server,
            }
        }

        fn service(kit: &Kit, jobs: &Arc<Jobs>) -> Arc<SyncService> {
            SyncService::new(
                kit.db.clone(),
                kit.settings.clone(),
                kit.events.clone(),
                jobs.clone(),
                kit.importer.clone(),
                kit.metadata.clone(),
            )
        }

        /// Puts files in the library and imports them (an explicit, complete import).
        async fn import(&self, files: &[&str]) {
            self.kit.add(files);
            self.kit
                .importer
                .scan_root(
                    &self.kit.root,
                    Policy::Everything,
                    &mut Stability::Settled,
                    &RootRun::default(),
                )
                .await
                .unwrap();
        }

        async fn id(&self, folder: &str) -> i64 {
            sqlx::query_scalar("SELECT id FROM media_items WHERE folder_name = ?")
                .bind(folder)
                .fetch_one(self.kit.db.pool())
                .await
                .unwrap()
        }

        async fn matched(&self, id: i64, external: &str) {
            sqlx::query(
                "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb', external_metadata_id = ? WHERE id = ?",
            )
            .bind(external)
            .bind(id)
            .execute(self.kit.db.pool())
            .await
            .unwrap();
        }

        /// `(local, watched, new)` episode counters of an item.
        async fn counters(&self, id: i64) -> (i64, i64, i64) {
            sqlx::query_as(
                "SELECT local_episode_count, watched_local_count, new_local_count FROM media_items WHERE id = ?",
            )
            .bind(id)
            .fetch_one(self.kit.db.pool())
            .await
            .unwrap()
        }

        async fn episode_ids(&self, id: i64) -> Vec<i64> {
            sqlx::query_scalar("SELECT id FROM episodes WHERE media_item_id = ? ORDER BY season_number, episode_number")
                .bind(id)
                .fetch_all(self.kit.db.pool())
                .await
                .unwrap()
        }

        async fn run(&self, req: SyncRequest) -> SyncProgress {
            let id = self.sync.start(req).await.unwrap();
            self.sync
                .wait(id, Duration::from_secs(30))
                .await
                .expect("the synchronisation finishes")
        }

        async fn get(&self, p: &str, status: u16, body: Value) {
            Mock::given(method("GET"))
                .and(path(p))
                .respond_with(ResponseTemplate::new(status).set_body_json(body))
                .mount(&self.server)
                .await;
        }
    }

    fn op(p: &SyncProgress, kind: OperationKind) -> &OperationStatus {
        p.operations
            .iter()
            .find(|o| o.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?} in {:?}", p.operations))
    }

    fn episodes_only() -> SyncRequest {
        SyncRequest {
            new_episodes: true,
            ..SyncRequest::default()
        }
    }

    fn refresh_of(ids: &[i64], fields: RefreshFields) -> SyncRequest {
        SyncRequest {
            refresh: Some(RefreshRequest {
                media_ids: ids.to_vec(),
                fields,
            }),
            ..SyncRequest::default()
        }
    }

    fn movie(id: i64, title: &str, rating: f64) -> Value {
        json!({"id": id, "title": title, "original_title": title, "overview": format!("The story of {title}."),
               "release_date": "1999-03-30", "runtime": 136, "genres": [{"id": 28, "name": "Action"}],
               "vote_average": rating, "vote_count": 25000, "popularity": 55.5,
               "poster_path": format!("/p{id}.jpg"), "backdrop_path": format!("/b{id}.jpg"),
               "external_ids": {"imdb_id": "tt0000001"}})
    }

    fn movie_hit(id: i64, title: &str, date: &str) -> Value {
        json!({"id": id, "title": title, "original_title": title, "overview": format!("About {title}."),
               "release_date": date, "poster_path": format!("/p{id}.jpg"), "vote_average": 8.0,
               "vote_count": 1000, "popularity": 50.0, "adult": false})
    }

    fn show(id: i64, name: &str, episodes: u32) -> Value {
        json!({"id": id, "name": name, "original_name": name, "overview": format!("The story of {name}."),
               "first_air_date": "2008-01-20", "status": "Ended", "number_of_seasons": 1, "number_of_episodes": episodes,
               "genres": [{"id": 18, "name": "Drama"}], "vote_average": 8.9, "vote_count": 10000, "popularity": 71.2,
               "poster_path": format!("/p{id}.jpg"), "backdrop_path": format!("/b{id}.jpg"),
               "seasons": [{"id": 1001, "season_number": 1, "name": "Season 1", "episode_count": episodes,
                            "air_date": "2008-01-20", "poster_path": format!("/s{id}-1.jpg")}],
               "external_ids": {"imdb_id": "tt0903747"}})
    }

    fn season(count: u32) -> Value {
        json!({"id": 5001, "season_number": 1, "name": "Season 1", "air_date": "2008-01-20",
               "episodes": (1..=count).map(|i| json!({
                   "episode_number": i, "season_number": 1, "name": format!("Provider title {i}"),
                   "overview": format!("About {i}"), "air_date": "2008-01-20", "runtime": 47,
                   "still_path": format!("/e1-{i}.jpg")})).collect::<Vec<_>>()})
    }

    const SHOW: &[&str] = &[
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E03.mkv",
        "Breaking Bad,series/Season 1/Breaking.Bad.S01E04.mkv",
    ];

    // ------------------------------------------------------------------------------------

    #[tokio::test]
    async fn new_episodes_join_the_known_show_and_the_counts_stay_apart() {
        let w = World::offline().await;
        w.import(SHOW).await;
        let id = w.id("Breaking Bad,series").await;
        let eps = w.episode_ids(id).await;
        watch::set_episode_watched(&w.kit.db, eps[0], true)
            .await
            .unwrap();
        watch::set_episode_watched(&w.kit.db, eps[1], true)
            .await
            .unwrap();
        // clear the "new" flags of the first import so only the next ones count as new
        sqlx::query("UPDATE episodes SET new_since = NULL")
            .execute(w.kit.db.pool())
            .await
            .unwrap();
        assert_eq!(w.counters(id).await.0, 4);

        // two episodes appear on disk
        w.kit.add(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E05.mkv",
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E06.mkv",
        ]);
        let done = w.run(episodes_only()).await;
        assert_eq!(done.state, "completed");
        let o = op(&done, OperationKind::NewEpisodes);
        assert_eq!(o.state, OperationState::Completed);
        assert_eq!((o.added, o.updated, o.failed), (2, 1, 0));
        assert_eq!(o.processed, o.total);

        // local 4/2 watched/2 unwatched  ->  6 / 2 / 4
        let (local, watched, new) = w.counters(id).await;
        assert_eq!((local, watched, local - watched, new), (6, 2, 4, 2));
        assert_eq!(
            w.kit.count("media_items").await,
            1,
            "no second copy of the show"
        );

        // the provider could not be reached for the details: the episodes are in
        // anyway, and the details are queued for later
        assert_eq!(o.queued, 1);
        assert!(o
            .message
            .as_deref()
            .unwrap()
            .contains("Added 2 episodes to 1 show"));
        assert!(o.message.as_deref().unwrap().contains("queued"));

        // doing it again finds nothing and duplicates nothing
        let again = w.run(episodes_only()).await;
        let o = op(&again, OperationKind::NewEpisodes);
        assert_eq!((o.added, o.updated, o.queued), (0, 0, 0));
        assert!(o.message.as_deref().unwrap().starts_with("No new episodes"));
        assert_eq!(w.counters(id).await, (6, 2, 2));
        assert_eq!(w.kit.count("episodes").await, 6);
    }

    #[tokio::test]
    async fn new_episodes_get_their_titles_from_the_provider_and_nothing_else_changes() {
        let w = World::new().await;
        w.get("/tv/1396", 200, show(1396, "Breaking Bad", 6)).await;
        w.get("/tv/1396/season/1", 200, season(6)).await;
        w.import(SHOW).await;
        let id = w.id("Breaking Bad,series").await;
        w.matched(id, "1396").await;
        let eps = w.episode_ids(id).await;
        watch::set_episode_watched(&w.kit.db, eps[0], true)
            .await
            .unwrap();
        watch::set_favorite(&w.kit.db, id, true).await.unwrap();

        w.kit.add(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E05.mkv",
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E06.mkv",
        ]);
        let done = w.run(episodes_only()).await;
        let o = op(&done, OperationKind::NewEpisodes);
        assert_eq!(
            (o.state, o.added, o.updated, o.queued, o.failed),
            (OperationState::Completed, 2, 1, 0, 0)
        );

        let titles: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT episode_number, title, metadata_source FROM episodes WHERE media_item_id = ? ORDER BY episode_number",
        )
        .bind(id)
        .fetch_all(w.kit.db.pool())
        .await
        .unwrap();
        assert_eq!(titles.len(), 6);
        assert_eq!(
            titles[4],
            (5, Some("Provider title 5".into()), Some("tmdb".into()))
        );
        assert_eq!(w.counters(id).await.0, 6);
        let row = media::get(w.kit.db.pool(), id).await.unwrap().unwrap();
        assert_eq!(
            row.metadata_episode_count,
            Some(6),
            "the provider's count is kept separately"
        );
        assert_eq!(row.watched_local_count, 1);
        assert_eq!(w.kit.count("favorites").await, 1, "favourites survive");
    }

    #[tokio::test]
    async fn new_shows_and_movies_are_imported_but_new_episodes_are_left_alone() {
        let w = World::offline().await;
        w.import(SHOW).await;
        w.kit.add(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E05.mkv",
            "Dune (2021),movie/Dune.2021.mkv",
            "Severance,series/Season 1/Severance.S01E01.mkv",
        ]);
        std::fs::create_dir_all(w.kit.path().join("Empty Show,anime")).unwrap();
        crate::testutil::age_files(&w.kit.path(), 3600);

        let done = w
            .run(SyncRequest {
                new_shows: true,
                ..SyncRequest::default()
            })
            .await;
        let o = op(&done, OperationKind::NewShows);
        assert_eq!(
            (o.state, o.added, o.failed),
            (OperationState::Completed, 3, 0)
        );
        assert_eq!(w.kit.count("media_items").await, 4);
        let bb = w.id("Breaking Bad,series").await;
        assert_eq!(
            w.counters(bb).await.0,
            4,
            "the new episode was not part of this operation"
        );
        // the show without episodes is in the library too
        assert_eq!(w.counters(w.id("Empty Show,anime").await).await.0, 0);
        // nothing else was announced or recorded as a decision
        assert_eq!(w.kit.count("discoveries").await, 0);
        assert_eq!(done.operations.len(), 1);
    }

    #[tokio::test]
    async fn only_the_operations_that_are_switched_on_run() {
        let w = World::offline().await;
        w.import(SHOW).await;
        let id = w.id("Breaking Bad,series").await;
        w.kit.add(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E05.mkv",
            "Severance,series/Season 1/Severance.S01E01.mkv",
        ]);
        w.kit
            .patch(json!({"sync": {"updateNewEpisodes": false, "updateNewShows": true, "refreshMetadata": false}}))
            .await;

        let done = w
            .run(SyncRequest {
                new_episodes: true,
                new_shows: true,
                refresh: Some(RefreshRequest {
                    media_ids: vec![id],
                    fields: RefreshFields::all(),
                }),
            })
            .await;
        assert_eq!(
            done.operations
                .iter()
                .map(|o| (o.kind, o.state))
                .collect::<Vec<_>>(),
            vec![
                (OperationKind::NewEpisodes, OperationState::Skipped),
                (OperationKind::NewShows, OperationState::Completed),
                (OperationKind::RefreshMetadata, OperationState::Skipped),
            ]
        );
        assert!(op(&done, OperationKind::NewEpisodes)
            .message
            .as_deref()
            .unwrap()
            .contains("Turned off in Settings"));
        assert_eq!(w.counters(id).await.0, 4, "new episodes were switched off");
        assert_eq!(
            w.kit.count("media_items").await,
            2,
            "new shows were switched on"
        );
        assert_eq!(w.kit.metadata.queued_refresh_count().await.unwrap(), 0);

        // and with everything off there is nothing to confirm
        w.kit
            .patch(json!({"sync": {"updateNewShows": false}}))
            .await;
        let err = w
            .sync
            .start(SyncRequest {
                new_episodes: true,
                new_shows: true,
                ..SyncRequest::default()
            })
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::InvalidInput(_)), "{err:?}");
        assert!(err.to_string().contains("turned off"));
        assert_eq!(
            w.kit.count("sync_jobs").await,
            1,
            "nothing was recorded for it"
        );
    }

    #[tokio::test]
    async fn a_title_that_fails_does_not_stop_the_others() {
        let w = World::new().await;
        w.get("/movie/603", 200, movie(603, "The Matrix", 8.7))
            .await;
        w.get("/movie/604", 503, json!({})).await;
        w.get("/movie/605", 200, movie(605, "The Matrix Revolutions", 6.7))
            .await;
        w.import(&[
            "The Matrix (1999),movie/The.Matrix.mkv",
            "Reloaded (2003),movie/Reloaded.mkv",
            "Revolutions (2003),movie/Revolutions.mkv",
        ])
        .await;
        let (a, b, c) = (
            w.id("The Matrix (1999),movie").await,
            w.id("Reloaded (2003),movie").await,
            w.id("Revolutions (2003),movie").await,
        );
        for (id, ext) in [(a, "603"), (b, "604"), (c, "605")] {
            w.matched(id, ext).await;
        }
        watch::set_favorite(&w.kit.db, a, true).await.unwrap();
        let file_before: i64 = w.kit.count("file_entries").await;

        let done = w
            .run(refresh_of(
                &[a, b, c],
                RefreshFields {
                    details: true,
                    ..RefreshFields::default()
                },
            ))
            .await;
        let o = op(&done, OperationKind::RefreshMetadata);
        assert_eq!(
            (o.state, o.total, o.processed, o.updated, o.failed, o.queued),
            (OperationState::Completed, 3, 3, 2, 1, 0),
            "{o:?}"
        );
        assert_eq!(o.errors.len(), 1);
        assert!(o.errors[0].starts_with("Reloaded: "), "{:?}", o.errors);
        let m = o.message.as_deref().unwrap();
        assert!(
            m.contains("Refreshed 2 of 3 titles") && m.contains("1 title failed"),
            "{m}"
        );
        assert_eq!(done.state, "completed", "partial success is still a result");

        let pool = w.kit.db.pool();
        let rating = |id: i64| async move { media::get(pool, id).await.unwrap().unwrap().rating };
        assert_eq!(rating(a).await, Some(8.7));
        assert_eq!(rating(c).await, Some(6.7));
        assert_eq!(rating(b).await, None, "what failed keeps what it had");
        // the user's own data and the local files are untouched
        assert_eq!(w.kit.count("favorites").await, 1);
        assert_eq!(w.kit.count("file_entries").await, file_before);
        assert_eq!(w.counters(a).await.0, 1);
    }

    #[tokio::test]
    async fn an_unreachable_provider_queues_the_refresh_instead_of_failing_it() {
        let w = World::offline().await;
        w.import(&["The Matrix (1999),movie/The.Matrix.mkv"]).await;
        let id = w.id("The Matrix (1999),movie").await;
        w.matched(id, "603").await;

        let done = w.run(refresh_of(&[id], RefreshFields::all())).await;
        let o = op(&done, OperationKind::RefreshMetadata);
        assert_eq!(
            (o.state, o.updated, o.failed, o.queued),
            (OperationState::Completed, 0, 0, 1),
            "{o:?}"
        );
        let m = o.message.as_deref().unwrap();
        assert!(
            m.contains("queued") && m.contains("cannot be reached"),
            "{m}"
        );
        assert_eq!(w.kit.metadata.queued_refresh_count().await.unwrap(), 1);
        assert!(o.errors.is_empty());
    }

    #[tokio::test]
    async fn a_missing_credential_is_explained_and_the_work_waits_for_it() {
        let w = World::new().await;
        w.kit.secrets.set_tmdb_credential(None).unwrap();
        w.import(&["The Matrix (1999),movie/The.Matrix.mkv"]).await;
        let id = w.id("The Matrix (1999),movie").await;
        w.matched(id, "603").await;

        let done = w.run(refresh_of(&[id], RefreshFields::all())).await;
        let o = op(&done, OperationKind::RefreshMetadata);
        assert_eq!((o.updated, o.failed, o.queued), (0, 0, 1), "{o:?}");
        assert!(
            o.message.as_deref().unwrap().contains("TMDB access token"),
            "{:?}",
            o.message
        );
        assert_eq!(w.kit.metadata.queued_refresh_count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn titles_without_a_settled_match_are_matched_and_unclear_ones_are_left_to_the_user() {
        let w = World::new().await;
        w.get(
            "/search/movie",
            200,
            json!({"results": [
                movie_hit(841, "Dune", "1984-12-14"),
                movie_hit(438631, "Dune", "2021-09-15"),
                movie_hit(603, "The Matrix", "1999-03-30")]}),
        )
        .await;
        w.get("/movie/603", 200, movie(603, "The Matrix", 8.7))
            .await;
        w.import(&[
            "Dune,movie/Dune.mkv",
            "The Matrix (1999),movie/The.Matrix.mkv",
        ])
        .await;
        let (dune, matrix) = (
            w.id("Dune,movie").await,
            w.id("The Matrix (1999),movie").await,
        );

        let done = w
            .run(refresh_of(&[dune, matrix], RefreshFields::all()))
            .await;
        let o = op(&done, OperationKind::RefreshMetadata);
        assert_eq!(
            (o.state, o.updated, o.failed, o.queued),
            (OperationState::Completed, 1, 0, 0),
            "{o:?}"
        );
        assert!(
            o.message.as_deref().unwrap().contains("need your choice"),
            "{:?}",
            o.message
        );
        let state: String =
            sqlx::query_scalar("SELECT metadata_state FROM media_items WHERE id = ?")
                .bind(dune)
                .fetch_one(w.kit.db.pool())
                .await
                .unwrap();
        assert_eq!(state, "ambiguous", "never guessed");
    }

    #[tokio::test]
    async fn stopping_a_run_keeps_what_was_done_and_marks_the_rest() {
        let w = World::offline().await;
        w.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);
        let hold = w.jobs.gate().lock().await; // the library is busy
        let id = w
            .sync
            .start(SyncRequest {
                new_episodes: true,
                new_shows: true,
                ..SyncRequest::default()
            })
            .await
            .unwrap();
        let waiting = loop {
            let s = w.sync.status().await.unwrap().unwrap();
            if op(&s, OperationKind::NewEpisodes).state == OperationState::Running {
                break s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert!(op(&waiting, OperationKind::NewEpisodes)
            .message
            .as_deref()
            .unwrap()
            .contains("Waiting"));
        assert!(w.sync.cancel());
        drop(hold);

        let done = w.sync.wait(id, Duration::from_secs(20)).await.unwrap();
        assert_eq!(done.state, "cancelled");
        assert_eq!(
            done.operations.iter().map(|o| o.state).collect::<Vec<_>>(),
            vec![OperationState::Cancelled, OperationState::Cancelled]
        );
        assert_eq!(
            w.kit.count("media_items").await,
            0,
            "stopped before importing"
        );
        assert!(!w.sync.is_running());
        assert!(!w.sync.cancel(), "nothing left to stop");
    }

    #[tokio::test]
    async fn only_one_synchronisation_runs_at_a_time() {
        let w = World::offline().await;
        w.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);
        let hold = w.jobs.gate().lock().await;
        let first = w
            .sync
            .start(SyncRequest {
                new_shows: true,
                ..SyncRequest::default()
            })
            .await
            .unwrap();
        let err = w
            .sync
            .start(SyncRequest {
                new_shows: true,
                ..SyncRequest::default()
            })
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::Conflict(_)), "{err:?}");
        drop(hold);
        let done = w.sync.wait(first, Duration::from_secs(20)).await.unwrap();
        assert_eq!(done.state, "completed");
        // free again
        w.run(SyncRequest {
            new_shows: true,
            ..SyncRequest::default()
        })
        .await;
    }

    #[tokio::test]
    async fn requests_that_cannot_run_are_refused_with_a_reason() {
        let w = World::offline().await;
        w.import(&["The Matrix (1999),movie/The.Matrix.mkv"]).await;
        let id = w.id("The Matrix (1999),movie").await;
        w.kit
            .patch(json!({"sync": {"refreshMetadata": true}}))
            .await;

        let refused = |req: SyncRequest| {
            let sync = w.sync.clone();
            async move { sync.start(req).await.unwrap_err() }
        };
        let e = refused(SyncRequest::default()).await;
        assert!(e.to_string().contains("Nothing is selected"), "{e}");
        let e = refused(refresh_of(&[], RefreshFields::all())).await;
        assert!(e.to_string().contains("at least one title"), "{e}");
        let e = refused(refresh_of(&[id], RefreshFields::default())).await;
        assert!(e.to_string().contains("what to refresh"), "{e}");
        let e = refused(refresh_of(&[999_999], RefreshFields::all())).await;
        assert!(matches!(e, NoirError::NotFound(_)), "{e:?}");

        // no library folder switched on: the library operations have nothing to look at
        let mut conn = w.kit.db.pool().acquire().await.unwrap();
        roots::set_enabled(&mut conn, w.kit.root.id, false)
            .await
            .unwrap();
        drop(conn);
        let e = refused(episodes_only()).await;
        assert!(e.to_string().contains("no library folder"), "{e}");
        assert_eq!(w.kit.count("sync_jobs").await, 0);
    }

    #[tokio::test]
    async fn every_operation_reports_its_progress_and_the_run_is_recorded() {
        let w = World::offline().await;
        w.import(SHOW).await;
        w.kit.add(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E05.mkv",
            "Severance,series/Season 1/Severance.S01E01.mkv",
        ]);
        let mut rx = w.kit.events.subscribe();
        let done = w
            .run(SyncRequest {
                new_episodes: true,
                new_shows: true,
                ..SyncRequest::default()
            })
            .await;

        let mut seen: Vec<SyncProgress> = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if let Event::SyncProgress(p) = &*e {
                seen.push(p.clone());
            }
        }
        let first = seen.first().unwrap();
        assert!(first
            .operations
            .iter()
            .all(|o| o.state == OperationState::Pending));
        assert!(first.finished_at.is_none());
        for kind in [OperationKind::NewEpisodes, OperationKind::NewShows] {
            assert!(
                seen.iter()
                    .any(|p| op(p, kind).state == OperationState::Running),
                "{kind:?} was announced as running"
            );
        }
        let last = seen.last().unwrap();
        assert_eq!(
            (last.state.as_str(), last.job_id),
            ("completed", done.job_id)
        );
        assert!(last.finished_at.is_some());
        assert_eq!(
            (
                op(last, OperationKind::NewEpisodes).added,
                op(last, OperationKind::NewShows).added
            ),
            (1, 1)
        );

        // recorded, and found again by a fresh service (a restart)
        let hist = w.sync.history(5).await.unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0], done);
        let restarted = World::service(&w.kit, &w.jobs);
        assert_eq!(restarted.status().await.unwrap(), Some(done));
        let (state,): (String,) = sqlx::query_as("SELECT state FROM sync_jobs")
            .fetch_one(w.kit.db.pool())
            .await
            .unwrap();
        assert_eq!(state, "completed");
    }

    #[tokio::test]
    async fn an_operation_that_fails_does_not_discard_the_others() {
        let w = World::offline().await;
        w.import(&["The Matrix (1999),movie/The.Matrix.mkv"]).await;
        let id = w.id("The Matrix (1999),movie").await;
        w.kit
            .patch(json!({"sync": {"refreshMetadata": true}}))
            .await;
        w.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);

        // the library folder disappears under the first operation's feet ...
        let gone = w.kit.path();
        let parked = tempfile::tempdir().unwrap();
        let moved = parked.path().join("lib");
        std::fs::rename(&gone, &moved).unwrap();
        let done = w
            .run(SyncRequest {
                new_shows: true,
                refresh: Some(RefreshRequest {
                    media_ids: vec![id],
                    fields: RefreshFields::all(),
                }),
                ..SyncRequest::default()
            })
            .await;
        // ... that operation fails and says why; the refresh still ran
        let shows = op(&done, OperationKind::NewShows);
        assert_eq!(shows.state, OperationState::Failed, "{shows:?}");
        assert!(shows.failed >= 1 && !shows.errors.is_empty());
        let refresh = op(&done, OperationKind::RefreshMetadata);
        assert_eq!(refresh.state, OperationState::Completed);
        assert_eq!(refresh.queued, 1);
        assert_eq!(done.state, "completed");
        // nothing was deleted: the item is merely marked missing
        assert_eq!(w.kit.count("media_items").await, 1);
        std::fs::rename(&moved, &gone).unwrap();
    }
}
