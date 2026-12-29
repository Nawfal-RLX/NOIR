//! Everything the engine does by itself while the application runs.
//!
//! * **metadata** - matches new titles with the providers, works through the
//!   queue of refreshes that had to wait (offline, no credential, rate limits),
//!   downloads artwork so the library looks complete offline, and - when the user
//!   switched *Refresh Metadata* on - slowly brings stale data up to date;
//! * **watch** - reacts to file system activity in the library folders;
//! * **schedule** - the scan at start-up, the periodic reconciliation and the
//!   housekeeping of the caches;
//! * **connectivity** - tells the UI whether the providers can be reached and
//!   notices when they can be reached again.
//!
//! None of them blocks anything: the library is usable the moment it is on disk,
//! and each worker simply catches up when it can.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::{Settings, SettingsStore};
use crate::database::repo::roots;
use crate::database::Db;
use crate::library::watcher::{
    LibraryWatcher, StabilityTracker, WatchBatch, WatchConfig, WatchedRoot, WatcherEvent,
};
use crate::metadata::{refresh_was_deferred, MatchOutcome, MetadataService};
use crate::models::RefreshFields;
use crate::services::events::{Event, EventBus, MetadataQueueStatus};
use crate::services::importer::{Importer, Policy};
use crate::services::jobs::{Jobs, RequeueFn};

/// The file watcher that is running right now (it is replaced when its settings
/// change); scans use it to ask for a second look at folders still being copied.
#[derive(Clone, Default)]
pub struct WatcherSlot(Arc<Mutex<Option<Arc<LibraryWatcher>>>>);

impl WatcherSlot {
    pub fn get(&self) -> Option<Arc<LibraryWatcher>> {
        self.0.lock().unwrap().clone()
    }

    fn set(&self, watcher: Option<Arc<LibraryWatcher>>) {
        *self.0.lock().unwrap() = watcher;
    }

    pub fn requeue_hook(&self) -> RequeueFn {
        let slot = self.clone();
        Arc::new(move |root, target, after| {
            if let Some(w) = slot.get() {
                w.requeue(root, target, after);
            }
        })
    }
}

/// What the workers need to do their job.
pub struct Context {
    pub db: Db,
    pub settings: Arc<SettingsStore>,
    pub events: EventBus,
    /// Wakes the metadata worker: there is probably something new for it.
    pub poke: Arc<Notify>,
    /// The set of library folders (or which of them are switched on) changed.
    pub roots_changed: Arc<Notify>,
    pub metadata: Arc<MetadataService>,
    pub importer: Importer,
    pub jobs: Arc<Jobs>,
    pub watcher: WatcherSlot,
}

#[derive(Debug, Clone, Copy)]
pub struct WorkerTuning {
    /// How often the metadata worker looks for work when nobody woke it.
    pub tick: Duration,
    /// Titles matched or refreshed per round.
    pub batch: u32,
    pub artwork_batch: u32,
    /// Stale titles refreshed per round (only while *Refresh Metadata* is on).
    pub stale_batch: u32,
    /// The window comes up first; the background scan follows.
    pub startup_delay: Duration,
    pub first_maintenance: Duration,
    pub maintenance_every: Duration,
    /// Replaces the setting for the periodic reconciliation (tests).
    pub reconcile_every: Option<Duration>,
    pub connectivity_poll: Duration,
    /// While offline, one small request this often finds out whether the network is back.
    pub offline_probe_every: Duration,
}

impl Default for WorkerTuning {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(20),
            batch: 25,
            artwork_batch: 60,
            stale_batch: 5,
            startup_delay: Duration::from_millis(1500),
            first_maintenance: Duration::from_secs(30),
            maintenance_every: Duration::from_secs(3600),
            reconcile_every: None,
            connectivity_poll: Duration::from_secs(2),
            offline_probe_every: Duration::from_secs(30),
        }
    }
}

pub struct Workers {
    stop: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
}

impl Workers {
    pub fn start(ctx: Arc<Context>, tuning: WorkerTuning) -> Self {
        let stop = CancellationToken::new();
        ctx.jobs.set_requeue(Some(ctx.watcher.requeue_hook()));
        let tasks = vec![
            tokio::spawn(metadata_loop(ctx.clone(), tuning, stop.clone())),
            tokio::spawn(watch_loop(ctx.clone(), stop.clone())),
            tokio::spawn(schedule_loop(ctx.clone(), tuning, stop.clone())),
            tokio::spawn(connectivity_loop(ctx, tuning, stop.clone())),
        ];
        Self { stop, tasks }
    }

    /// Stops every worker; whatever it was in the middle of is left consistent
    /// (every write is a transaction) and simply picked up next time.
    pub async fn shutdown(self) {
        self.stop.cancel();
        for task in self.tasks {
            let abort = task.abort_handle();
            if tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .is_err()
            {
                warn!("a background worker did not stop in time");
                abort.abort();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Step {
    /// Something was settled: look again straight away.
    more: bool,
    /// There was work to do in this round.
    worked: bool,
}

/// Publishes the state of the metadata queue when it changes.
struct QueueStatus {
    last: Option<MetadataQueueStatus>,
    at: Instant,
}

impl QueueStatus {
    fn new() -> Self {
        Self {
            last: None,
            at: Instant::now() - Duration::from_secs(60),
        }
    }

    async fn publish(&mut self, ctx: &Context, working: bool, force: bool) {
        if !force && self.at.elapsed() < Duration::from_millis(250) {
            return;
        }
        let status = MetadataQueueStatus {
            pending: ctx.metadata.pending_count().await.unwrap_or(0),
            queued_refreshes: ctx.metadata.queued_refresh_count().await.unwrap_or(0),
            working,
        };
        if self.last.as_ref() != Some(&status) {
            self.last = Some(status.clone());
            self.at = Instant::now();
            ctx.events.emit(Event::MetadataQueue(status));
        }
    }
}

fn offline(ctx: &Context) -> bool {
    ctx.metadata.connectivity().online == Some(false)
}

async fn metadata_loop(ctx: Arc<Context>, tuning: WorkerTuning, stop: CancellationToken) {
    let mut status = QueueStatus::new();
    loop {
        // work first - whatever was left from last time resumes at once - then rest
        loop {
            if stop.is_cancelled() {
                return;
            }
            let step = metadata_step(&ctx, &tuning, &stop, &mut status).await;
            status.publish(&ctx, false, true).await;
            if !step.more {
                break;
            }
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = ctx.poke.notified() => {}
            _ = tokio::time::sleep(tuning.tick) => {}
        }
    }
}

async fn metadata_step(
    ctx: &Context,
    tuning: &WorkerTuning,
    stop: &CancellationToken,
    status: &mut QueueStatus,
) -> Step {
    let mut step = Step::default();

    // 1. new titles are matched
    match ctx.metadata.due_for_matching(tuning.batch).await {
        Ok(ids) if !ids.is_empty() => {
            step.worked = true;
            status.publish(ctx, true, true).await;
            let r = match_batch(ctx, ids, stop, status).await;
            if !r.changed.is_empty() {
                ctx.events.library_changed(r.changed, "metadata");
            }
            step.more |= r.settled > 0 && !r.stalled;
        }
        Ok(_) => {}
        Err(e) => warn!(error = %e, "could not look for titles to match"),
    }
    if stop.is_cancelled() {
        return step;
    }

    // 2. work that had to wait for the provider
    match ctx.metadata.queued_refreshes(tuning.batch).await {
        Ok(queued) if !queued.is_empty() && !offline(ctx) => {
            step.worked = true;
            status.publish(ctx, true, true).await;
            let (changed, stalled) = run_queued(ctx, queued, stop).await;
            if !changed.is_empty() {
                ctx.events.library_changed(changed, "metadata");
            }
            step.more |= !stalled;
        }
        Ok(_) => {}
        Err(e) => warn!(error = %e, "could not read the refresh queue"),
    }
    if stop.is_cancelled() {
        return step;
    }

    // 3. artwork is downloaded so the library looks right offline as well
    if !offline(ctx) {
        match ctx
            .metadata
            .prefetch_artwork(tuning.artwork_batch, stop)
            .await
        {
            Ok(rep) => {
                if rep.downloaded + rep.failed > 0 {
                    step.worked = true;
                    debug!(
                        downloaded = rep.downloaded,
                        failed = rep.failed,
                        "artwork prefetched"
                    );
                }
                // more is waiting, and nothing held this round back
                step.more |= rep.downloaded >= tuning.artwork_batch.min(8)
                    && rep.skipped == 0
                    && !rep.offline;
            }
            Err(e) => debug!(error = %e, "artwork prefetch stopped"),
        }
    }
    if stop.is_cancelled() {
        return step;
    }

    // 4. the user switched "Refresh Metadata" on: stale data is renewed, slowly,
    //    and never while a scan or a synchronisation is busy
    if ctx.settings.get().sync.refresh_metadata && !ctx.jobs.is_running() && !offline(ctx) {
        if let Ok(ids) = ctx.metadata.stale_for_refresh(tuning.stale_batch).await {
            let mut changed = Vec::new();
            for id in ids {
                if stop.is_cancelled() {
                    break;
                }
                step.worked = true;
                match ctx.metadata.refresh(id, RefreshFields::all(), false).await {
                    Ok(_) => changed.push(id),
                    Err(e) if refresh_was_deferred(&e) => break,
                    Err(e) => debug!(media = id, error = %e, "background refresh failed"),
                }
            }
            if !changed.is_empty() {
                ctx.events.library_changed(changed, "metadata");
            }
        }
    }

    // 5. files whose episodes the provider has not described yet (a show that airs weekly, a
    //    list that names five episodes of twelve) are looked at again, once a day at most; this
    //    does not depend on the periodic refresh being on, and never runs beside a scan
    if !ctx.jobs.is_running() && !offline(ctx) {
        if let Ok(ids) = ctx.metadata.with_episode_gaps(tuning.stale_batch).await {
            let mut changed = Vec::new();
            for id in ids {
                if stop.is_cancelled() {
                    break;
                }
                step.worked = true;
                // only the episodes the library has, and straight from the provider (not from the
                // answer it gave a few hours ago, which is exactly what is stale)
                match ctx.metadata.refresh_known_episodes(id).await {
                    Ok(r) if r.updated => changed.push(id),
                    Ok(_) => {}
                    Err(e) if refresh_was_deferred(&e) => break,
                    Err(e) => {
                        debug!(media = id, error = %e, "looking again for episode details failed")
                    }
                }
            }
            if !changed.is_empty() {
                ctx.events.library_changed(changed, "metadata");
            }
        }
    }
    step
}

#[derive(Default)]
struct BatchResult {
    /// Titles that reached a verdict (matched, ambiguous, unknown, failed).
    settled: u32,
    changed: Vec<i64>,
    /// The provider is not answering: stop for now.
    stalled: bool,
}

async fn match_batch(
    ctx: &Context,
    ids: Vec<i64>,
    stop: &CancellationToken,
    status: &mut QueueStatus,
) -> BatchResult {
    let concurrency = usize::from(ctx.settings.get().performance.metadata_concurrency).max(1);
    let mut results = futures::stream::iter(ids)
        .map(|id| async move { (id, ctx.metadata.auto_match(id, false).await) })
        .buffer_unordered(concurrency);
    let mut out = BatchResult::default();
    while let Some((id, outcome)) = results.next().await {
        match outcome {
            Ok(
                MatchOutcome::Matched { .. }
                | MatchOutcome::Ambiguous { .. }
                | MatchOutcome::NotFound
                | MatchOutcome::Failed { .. }
                | MatchOutcome::Skipped,
            ) => {
                out.settled += 1;
                out.changed.push(id);
            }
            // the provider cannot be asked right now; each of these leaves the title
            // to be tried again later, so asking about the next ones is pointless
            Ok(
                MatchOutcome::Offline | MatchOutcome::NeedsCredentials | MatchOutcome::Retry { .. },
            ) => out.stalled = true,
            Err(e) => {
                warn!(media = id, error = %e, "matching failed");
                out.stalled = true;
            }
        }
        status.publish(ctx, true, false).await;
        if out.stalled || stop.is_cancelled() {
            break;
        }
    }
    out
}

/// Runs refreshes that were waiting. Returns the titles that changed and whether
/// the provider stopped answering part-way.
async fn run_queued(
    ctx: &Context,
    queued: Vec<(i64, RefreshFields)>,
    stop: &CancellationToken,
) -> (Vec<i64>, bool) {
    let mut changed = Vec::new();
    for (id, fields) in queued {
        if stop.is_cancelled() {
            break;
        }
        match ctx.metadata.refresh(id, fields, true).await {
            Ok(outcome) => {
                let waiting = matches!(
                    outcome.rematch,
                    Some(
                        MatchOutcome::Offline
                            | MatchOutcome::Retry { .. }
                            | MatchOutcome::NeedsCredentials
                    )
                );
                if waiting {
                    return (changed, true);
                }
                // a refresh that ran clears its own entry; a title that needed
                // matching first has been dealt with, so the entry has served its purpose
                let _ = ctx.metadata.forget_queued_refresh(id).await;
                changed.push(id);
            }
            // still cannot be done: the entry stays and the next round tries again
            Err(e) if refresh_was_deferred(&e) => return (changed, true),
            // a failure another attempt would not fix: the title shows the error
            Err(e) => {
                warn!(media = id, error = %e, "queued refresh failed");
                let _ = ctx.metadata.forget_queued_refresh(id).await;
            }
        }
    }
    (changed, false)
}

// ---------------------------------------------------------------------------
// File system monitoring
// ---------------------------------------------------------------------------

fn watch_config(st: &Settings) -> WatchConfig {
    WatchConfig {
        debounce: Duration::from_millis(u64::from(st.performance.watcher_debounce_ms)),
        max_depth: st.performance.max_scan_depth,
    }
}

/// Points the watcher at the folders that should be watched: the enabled ones,
/// and none at all while monitoring is switched off. (Detecting changes and
/// acting on them are separate: the importer decides what to do with what the
/// watcher reports.)
async fn sync_roots(ctx: &Context, watcher: &LibraryWatcher) {
    let monitoring = ctx.settings.get().library.monitor_filesystem;
    let list = if monitoring {
        match roots::list(ctx.db.pool()).await {
            Ok(rows) => rows
                .into_iter()
                .filter(|r| r.enabled)
                .map(|r| WatchedRoot {
                    id: r.id,
                    path: r.path.into(),
                })
                .collect(),
            Err(e) => {
                warn!(error = %e, "could not read the library folders");
                return;
            }
        }
    } else {
        Vec::new()
    };
    watcher.set_roots(list);
}

async fn watch_loop(ctx: Arc<Context>, stop: CancellationToken) {
    let (tx, mut rx) = mpsc::unbounded_channel::<WatcherEvent>();
    let mut settings_rx = ctx.settings.subscribe();
    let mut config = watch_config(&ctx.settings.get());
    let mut watcher = Arc::new(LibraryWatcher::start(config.clone(), tx.clone()));
    ctx.watcher.set(Some(watcher.clone()));
    sync_roots(&ctx, &watcher).await;
    let mut trackers: HashMap<i64, StabilityTracker> = HashMap::new();
    let mut prune = tokio::time::interval(Duration::from_secs(600));
    prune.tick().await;

    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            event = rx.recv() => match event {
                Some(WatcherEvent::Batch(batch)) => {
                    handle_batch(&ctx, &watcher, &mut trackers, batch).await;
                }
                Some(WatcherEvent::Degraded { root_id, reason }) => degraded(&ctx, root_id, &reason).await,
                None => break,
            },
            changed = settings_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let st = settings_rx.borrow_and_update().clone();
                let next = watch_config(&st);
                if (next.debounce, next.max_depth) != (config.debounce, config.max_depth) {
                    // the quiet period or the depth changed: start a watcher with the new values
                    config = next;
                    ctx.watcher.set(None);
                    if let Ok(old) = Arc::try_unwrap(watcher) {
                        old.shutdown().await;
                    }
                    watcher = Arc::new(LibraryWatcher::start(config.clone(), tx.clone()));
                    ctx.watcher.set(Some(watcher.clone()));
                }
                sync_roots(&ctx, &watcher).await;
            }
            _ = ctx.roots_changed.notified() => sync_roots(&ctx, &watcher).await,
            _ = prune.tick() => {
                let now = Instant::now();
                for t in trackers.values_mut() {
                    t.prune(now, Duration::from_secs(3600));
                }
            }
        }
    }
    ctx.watcher.set(None);
    if let Ok(w) = Arc::try_unwrap(watcher) {
        w.shutdown().await;
    }
}

async fn handle_batch(
    ctx: &Context,
    watcher: &LibraryWatcher,
    trackers: &mut HashMap<i64, StabilityTracker>,
    batch: WatchBatch,
) {
    let root = match roots::get(ctx.db.pool(), batch.root_id).await {
        Ok(Some(r)) => r,
        _ => return,
    };
    let tracker = trackers.entry(root.id).or_default();
    match ctx
        .importer
        .handle_batch(&root, &batch.targets, tracker)
        .await
    {
        Ok(out) => {
            let after =
                Duration::from_millis(u64::from(ctx.settings.get().performance.file_stable_ms));
            for target in out.requeue {
                watcher.requeue(root.id, target, after);
            }
            // asked for before the announcement, which is what wakes the metadata worker
            if !out.tally.grown_media.is_empty() {
                if let Err(e) = ctx
                    .metadata
                    .queue_episode_details(out.tally.grown_media.iter().copied())
                    .await
                {
                    warn!(error = %e, "could not queue the details of the new episodes");
                }
            }
            ctx.importer.announce(&out.tally, "watch").await;
        }
        Err(e) => warn!(root = %root.path, error = %e, "could not process file system changes"),
    }
}

async fn degraded(ctx: &Context, root_id: i64, reason: &str) {
    let name = match roots::get(ctx.db.pool(), root_id).await {
        Ok(Some(r)) => r.label.unwrap_or(r.path),
        _ => "a library folder".to_string(),
    };
    warn!(root = root_id, reason, "live monitoring is limited");
    ctx.events.notice(
        "warning",
        format!(
            "NOIR cannot watch {name} live ({reason}). It checks the folder regularly instead, so new files may show up a little later."
        ),
    );
}

// ---------------------------------------------------------------------------
// Scheduling
// ---------------------------------------------------------------------------

fn reconcile_period(tuning: &WorkerTuning, st: &Settings) -> Option<Duration> {
    tuning.reconcile_every.or_else(|| {
        let minutes = st.library.periodic_reconcile_minutes;
        (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60))
    })
}

async fn schedule_loop(ctx: Arc<Context>, tuning: WorkerTuning, stop: CancellationToken) {
    tokio::select! {
        _ = stop.cancelled() => return,
        _ = tokio::time::sleep(tuning.startup_delay) => {}
    }
    if ctx.settings.get().library.startup_scan {
        scan(&ctx, "startup").await;
    }

    let mut period = reconcile_period(&tuning, &ctx.settings.get());
    let mut next_reconcile = period.map(|p| Instant::now() + p);
    let mut next_maintenance = Instant::now() + tuning.first_maintenance;
    loop {
        // wake at least every few seconds so that changed settings apply promptly
        let due = [next_reconcile, Some(next_maintenance)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(30));
        let wait = due
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(5));
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        let now = Instant::now();

        let wanted = reconcile_period(&tuning, &ctx.settings.get());
        if wanted != period {
            period = wanted;
            next_reconcile = period.map(|p| now + p);
        }
        if next_reconcile.is_some_and(|t| now >= t) {
            scan(&ctx, "reconcile").await;
            next_reconcile = period.map(|p| Instant::now() + p);
        }
        if now >= next_maintenance {
            match ctx.metadata.maintenance().await {
                Ok(r) => debug!(?r, "cache maintenance done"),
                Err(e) => warn!(error = %e, "cache maintenance failed"),
            }
            next_maintenance = Instant::now() + tuning.maintenance_every;
        }
    }
}

/// A background scan: what it imports follows the switches in Settings.
async fn scan(ctx: &Context, kind: &str) {
    match ctx.jobs.start_scan(None, Policy::Automatic, kind).await {
        Ok(id) => info!(job = id, kind, "background scan started"),
        // no library folder yet is the normal state of a fresh installation
        Err(e) => debug!(kind, error = %e, "no background scan"),
    }
}

// ---------------------------------------------------------------------------
// Connectivity
// ---------------------------------------------------------------------------

async fn connectivity_loop(ctx: Arc<Context>, tuning: WorkerTuning, stop: CancellationToken) {
    let mut last_key = String::new();
    let mut last_online: Option<bool> = None;
    let mut last_probe = Instant::now();
    let mut probed_at_start = false;
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(tuning.connectivity_poll) => {}
        }
        let mut c = ctx.metadata.connectivity();
        // Right after the start nothing has asked a provider yet, so nobody knows whether the
        // network is there. One small request settles it: the interface can then offer trending
        // titles when it is, and say so quietly when it is not.
        let unknown_at_start = c.online.is_none() && !probed_at_start;
        // While offline nothing else may ever ask: one small request every so often
        // is what lets the indicator recover when the network returns.
        let offline_probe_due =
            c.online == Some(false) && last_probe.elapsed() >= tuning.offline_probe_every;
        if unknown_at_start || offline_probe_due {
            probed_at_start = true;
            last_probe = Instant::now();
            if offline_probe_due {
                ctx.metadata.reset_connectivity();
            }
            let _ = ctx.metadata.test_anilist().await;
            c = ctx.metadata.connectivity();
        }
        let key = format!(
            "{:?}|{}",
            c.online,
            c.providers
                .iter()
                .map(|p| format!("{:?}:{}:{}", p.provider, p.reachability, p.configured))
                .collect::<Vec<_>>()
                .join(",")
        );
        if key != last_key {
            last_key = key;
            let came_online = c.online == Some(true) && last_online != Some(true);
            last_online = c.online;
            ctx.events.emit(Event::Connectivity(c));
            if came_online {
                // work that was waiting for the network resumes at once
                ctx.poke.notify_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::HttpTuning;
    use crate::metadata::ProviderEndpoints;
    use crate::models::DiscoveryKind;
    use crate::services::importer::{RootRun, Stability};
    use crate::services::jobs::JobTuning;
    use crate::testutil::{fast_http, Kit};
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const PNG: &[u8] =
        b"\x89PNG\r\n\x1a\n................................................................";

    fn fast() -> WorkerTuning {
        WorkerTuning {
            tick: Duration::from_millis(100),
            batch: 25,
            artwork_batch: 60,
            stale_batch: 5,
            startup_delay: Duration::from_millis(50),
            first_maintenance: Duration::from_millis(100),
            maintenance_every: Duration::from_secs(1),
            reconcile_every: None,
            connectivity_poll: Duration::from_millis(40),
            offline_probe_every: Duration::from_millis(150),
        }
    }

    fn movie_hit(id: i64, title: &str, date: &str) -> Value {
        json!({"id": id, "title": title, "original_title": title, "overview": format!("About {title}."),
               "release_date": date, "poster_path": format!("/p{id}.jpg"), "vote_average": 8.0,
               "vote_count": 1000, "popularity": 50.0, "adult": false})
    }

    fn movie(id: i64, title: &str) -> Value {
        json!({"id": id, "title": title, "original_title": title, "overview": format!("The story of {title}."),
               "release_date": "1999-03-30", "runtime": 136, "genres": [{"id": 28, "name": "Action"}],
               "vote_average": 8.7, "vote_count": 25000, "popularity": 55.5,
               "poster_path": format!("/p{id}.jpg"), "backdrop_path": format!("/b{id}.jpg"),
               "external_ids": {"imdb_id": "tt0000001"}})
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

    /// What the providers answer for the tests below.
    async fn mount_providers(server: &MockServer) {
        let get = |p: &str, body: Value| {
            Mock::given(method("GET"))
                .and(path(p.to_string()))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
        };
        get(
            "/configuration",
            json!({"images": {"base_url": "http://i/", "secure_base_url": "https://i/",
                "poster_sizes": ["w185", "w500", "original"], "backdrop_sizes": ["w780", "original"],
                "still_sizes": ["w185", "original"]}}),
        )
        .mount(server)
        .await;
        get(
            "/search/movie",
            json!({"results": [movie_hit(603, "The Matrix", "1999-03-30")]}),
        )
        .mount(server)
        .await;
        get("/movie/603", movie(603, "The Matrix"))
            .mount(server)
            .await;
        get("/tv/1396", show(1396, "Breaking Bad", 6))
            .mount(server)
            .await;
        get("/tv/1396/season/1", season(6)).mount(server).await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/img/.*"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(PNG)
                    .insert_header("content-type", "image/png"),
            )
            .mount(server)
            .await;
        // AniList's reachability probe
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": {"id": 1}}})),
            )
            .mount(server)
            .await;
    }

    fn endpoints(port: u16) -> ProviderEndpoints {
        ProviderEndpoints {
            tmdb_api: format!("http://127.0.0.1:{port}"),
            tmdb_image_base: Some(format!("http://127.0.0.1:{port}/img")),
            anilist_api: format!("http://127.0.0.1:{port}/graphql"),
        }
    }

    struct Rig {
        kit: Kit,
        ctx: Arc<Context>,
        workers: Option<Workers>,
    }

    impl Rig {
        async fn new(port: u16) -> Self {
            Self::with_http(port, fast_http()).await
        }

        async fn with_http(port: u16, http: HttpTuning) -> Self {
            let kit = Kit::with_endpoints_and_http(endpoints(port), http).await;
            kit.secrets.set_tmdb_credential(Some(KEY.into())).unwrap();
            let jobs = Jobs::new(
                kit.db.clone(),
                kit.settings.clone(),
                kit.events.clone(),
                kit.importer.clone(),
                kit.metadata.clone(),
                JobTuning::default(),
            );
            let ctx = Arc::new(Context {
                db: kit.db.clone(),
                settings: kit.settings.clone(),
                events: kit.events.clone(),
                poke: kit.poke.clone(),
                roots_changed: Arc::new(Notify::new()),
                metadata: kit.metadata.clone(),
                importer: kit.importer.clone(),
                jobs,
                watcher: WatcherSlot::default(),
            });
            Self {
                kit,
                ctx,
                workers: None,
            }
        }

        /// The providers are a mock server.
        async fn online() -> (Self, MockServer) {
            let server = MockServer::start().await;
            mount_providers(&server).await;
            let port = server.address().port();
            (Self::new(port).await, server)
        }

        fn start(&mut self, tuning: WorkerTuning) {
            self.workers = Some(Workers::start(self.ctx.clone(), tuning));
        }

        /// An explicit, complete import of what is on disk.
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

        async fn state(&self, id: i64) -> String {
            sqlx::query_scalar("SELECT metadata_state FROM media_items WHERE id = ?")
                .bind(id)
                .fetch_one(self.kit.db.pool())
                .await
                .unwrap()
        }

        async fn stop(mut self) {
            if let Some(w) = self.workers.take() {
                w.shutdown().await;
            }
        }
    }

    async fn until<F, Fut>(what: &str, mut check: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            if check().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out waiting for: {what}");
    }

    fn drain(rx: &mut tokio::sync::broadcast::Receiver<Arc<Event>>) -> Vec<Arc<Event>> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(e);
        }
        out
    }

    /// What the events say once they have all arrived. A row is written a moment before the event that tells of it
    /// goes out, so a test that has seen the row waits for the event as well (at most five seconds) instead of
    /// reading the channel once, which on a busy machine found it empty.
    async fn drain_until(
        rx: &mut tokio::sync::broadcast::Receiver<Arc<Event>>,
        enough: impl Fn(&[Arc<Event>]) -> bool,
    ) -> Vec<Arc<Event>> {
        let mut out = drain(rx);
        let started = Instant::now();
        while !enough(&out) && started.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(25)).await;
            out.extend(drain(rx));
        }
        out
    }

    // ------------------------------------------------------------------------------------

    #[tokio::test]
    async fn new_titles_are_matched_in_the_background_and_their_artwork_is_kept() {
        let (mut rig, _server) = Rig::online().await;
        rig.import(&["The Matrix (1999),movie/The.Matrix.mkv"])
            .await;
        let id = rig.id("The Matrix (1999),movie").await;
        assert_eq!(rig.state(id).await, "pending");
        let mut rx = rig.kit.events.subscribe();

        rig.start(fast());
        until("the title is matched", || async {
            rig.state(id).await == "matched"
        })
        .await;
        until("its artwork is on disk", || async {
            let (poster, ready): (Option<String>, i64) = sqlx::query_as(
                "SELECT poster_cache_key,
                        (SELECT COUNT(*) FROM artwork_cache WHERE status = 'ready') FROM media_items WHERE id = ?",
            )
            .bind(id)
            .fetch_one(rig.kit.db.pool())
            .await
            .unwrap();
            poster.is_some() && ready >= 1
        })
        .await;

        let events = drain_until(&mut rx, |events| {
            events.iter().any(|e| {
                matches!(
                    &**e,
                    Event::LibraryChanged(c) if c.reason == "metadata" && c.media_ids.contains(&id)
                )
            })
        })
        .await;
        assert!(
            events.iter().any(|e| matches!(
                &**e,
                Event::LibraryChanged(c) if c.reason == "metadata" && c.media_ids.contains(&id)
            )),
            "the screens are told what changed"
        );
        let queue: Vec<_> = events
            .iter()
            .filter_map(|e| match &**e {
                Event::MetadataQueue(q) => Some(q.clone()),
                _ => None,
            })
            .collect();
        assert!(
            queue.iter().any(|q| q.working && q.pending == 1),
            "{queue:?}"
        );
        until("the queue reports idle", || async {
            matches!(rig.ctx.metadata.pending_count().await, Ok(0))
        })
        .await;
        rig.stop().await;
    }

    #[tokio::test]
    async fn asks_once_at_the_start_whether_the_network_is_there() {
        // an empty library: nothing would ever ask a provider, so nobody would know
        let (mut rig, _server) = Rig::online().await;
        assert_eq!(rig.ctx.metadata.connectivity().online, None);
        let mut rx = rig.kit.events.subscribe();
        rig.start(fast());
        until("the app knows it is online", || async {
            rig.ctx.metadata.connectivity().online == Some(true)
        })
        .await;
        let mut told = false;
        let started = Instant::now();
        while !told && started.elapsed() < Duration::from_secs(20) {
            told = drain(&mut rx)
                .iter()
                .any(|e| matches!(&**e, Event::Connectivity(c) if c.online == Some(true)));
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(told, "the interface was told that the network is there");
        rig.stop().await;
    }

    #[tokio::test]
    async fn says_it_is_offline_at_the_start_when_nothing_answers() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut rig = Rig::new(port).await;
        assert_eq!(rig.ctx.metadata.connectivity().online, None);
        rig.start(fast());
        until("the app knows it is offline", || async {
            rig.ctx.metadata.connectivity().online == Some(false)
        })
        .await;
        rig.stop().await;
    }

    /// The proportions of a real installation: the periodic re-check (30 s) comes later than
    /// the provider's cool-down (15 s). The indicator must not lapse in between, and the
    /// re-check must still find the way back.
    #[tokio::test]
    async fn stays_offline_past_the_cool_down_and_recovers_at_the_next_re_check() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut http = fast_http();
        for cfg in [&mut http.tmdb, &mut http.anilist, &mut http.images] {
            cfg.offline_cooldown = Duration::from_millis(100);
            cfg.max_offline_cooldown = Duration::from_millis(200);
        }
        let mut rig = Rig::with_http(port, http).await;
        let mut tuning = fast();
        tuning.offline_probe_every = Duration::from_millis(1500);
        rig.start(tuning);

        until("the app notices it is offline", || async {
            rig.ctx.metadata.connectivity().online == Some(false)
        })
        .await;
        // well past the cool-down, before the first re-check is due
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(
            rig.ctx.metadata.connectivity().online,
            Some(false),
            "the indicator does not lapse while the network is still down"
        );

        // the network returns; the next re-check finds it
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let server = MockServer::builder().listener(listener).start().await;
        mount_providers(&server).await;
        until("the app notices the network is back", || async {
            rig.ctx.metadata.connectivity().online == Some(true)
        })
        .await;
        rig.stop().await;
    }

    #[tokio::test]
    async fn waiting_titles_are_picked_up_when_the_provider_comes_back() {
        // nothing listens on the port yet: the providers are unreachable
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut rig = Rig::new(port).await;
        rig.import(&["The Matrix (1999),movie/The.Matrix.mkv"])
            .await;
        let id = rig.id("The Matrix (1999),movie").await;
        let mut rx = rig.kit.events.subscribe();
        rig.start(fast());

        until("the app notices it is offline", || async {
            rig.ctx.metadata.connectivity().online == Some(false)
        })
        .await;
        assert_eq!(rig.state(id).await, "pending", "offline changes nothing");

        // the network returns
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let server = MockServer::builder().listener(listener).start().await;
        mount_providers(&server).await;

        until("the title is matched", || async {
            rig.state(id).await == "matched"
        })
        .await;
        let flags_of = |events: &[Arc<Event>]| -> Vec<Option<bool>> {
            events
                .iter()
                .filter_map(|e| match &**e {
                    Event::Connectivity(c) => Some(c.online),
                    _ => None,
                })
                .collect()
        };
        let flags = flags_of(
            &drain_until(&mut rx, |events| {
                let flags = flags_of(events);
                flags.contains(&Some(false)) && flags.contains(&Some(true))
            })
            .await,
        );
        assert!(
            flags.contains(&Some(false)) && flags.contains(&Some(true)),
            "the indicator went offline and came back: {flags:?}"
        );
        rig.stop().await;
    }

    #[tokio::test]
    async fn refreshes_that_had_to_wait_run_and_leave_the_queue() {
        let (mut rig, _server) = Rig::online().await;
        rig.import(&["The Matrix (1999),movie/The.Matrix.mkv"])
            .await;
        let id = rig.id("The Matrix (1999),movie").await;
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb', external_metadata_id = '603' WHERE id = ?",
        )
        .bind(id)
        .execute(rig.kit.db.pool())
        .await
        .unwrap();
        rig.ctx
            .metadata
            .queue_refresh(id, RefreshFields::all())
            .await
            .unwrap();
        assert_eq!(rig.ctx.metadata.queued_refresh_count().await.unwrap(), 1);

        rig.start(fast());
        until("the queue is worked off", || async {
            rig.ctx.metadata.queued_refresh_count().await.unwrap() == 0
        })
        .await;
        let rating: Option<f64> = sqlx::query_scalar("SELECT rating FROM media_items WHERE id = ?")
            .bind(id)
            .fetch_one(rig.kit.db.pool())
            .await
            .unwrap();
        assert_eq!(rating, Some(8.7));
        rig.stop().await;
    }

    #[tokio::test]
    async fn stale_titles_are_only_renewed_when_refresh_metadata_is_on() {
        let (mut rig, server) = Rig::online().await;
        rig.import(&["The Matrix (1999),movie/The.Matrix.mkv"])
            .await;
        let id = rig.id("The Matrix (1999),movie").await;
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb',
                    external_metadata_id = '603', last_metadata_refresh = 1 WHERE id = ?",
        )
        .bind(id)
        .execute(rig.kit.db.pool())
        .await
        .unwrap();
        async fn movie_requests(server: &MockServer) -> usize {
            server
                .received_requests()
                .await
                .unwrap_or_default()
                .iter()
                .filter(|r| r.url.path() == "/movie/603")
                .count()
        }

        // switched off (the default): the worker leaves it alone
        rig.start(fast());
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(movie_requests(&server).await, 0);

        // switched on: it is renewed without anyone asking
        rig.kit
            .patch(json!({"sync": {"refreshMetadata": true}}))
            .await;
        until("the title is refreshed", || async {
            let at: Option<i64> =
                sqlx::query_scalar("SELECT last_metadata_refresh FROM media_items WHERE id = ?")
                    .bind(id)
                    .fetch_one(rig.kit.db.pool())
                    .await
                    .unwrap();
            at.is_some_and(|t| t > 1)
        })
        .await;
        assert!(movie_requests(&server).await >= 1);
        rig.stop().await;
    }

    #[tokio::test]
    async fn the_watcher_announces_new_content_and_never_duplicates_it() {
        let (mut rig, _server) = Rig::online().await;
        rig.kit
            .patch(json!({"performance": {"watcherDebounceMs": 200, "fileStableMs": 500}}))
            .await;
        rig.import(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv"])
            .await;
        let id = rig.id("Breaking Bad,series").await;
        let mut rx = rig.kit.events.subscribe();
        rig.start(fast());
        until("the library folder is watched", || async {
            rig.ctx
                .watcher
                .get()
                .is_some_and(|w| w.status().watching.contains(&rig.kit.root.id))
        })
        .await;

        // a new episode of the known show, and a brand-new show
        crate::testutil::tree(
            &rig.kit.path(),
            &[
                "Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv",
                "Severance,series/Season 1/Severance.S01E01.mkv",
            ],
        );
        until("both are announced", || async {
            rig.kit.count("discoveries").await == 2
        })
        .await;
        let toasts: Vec<_> = drain_until(&mut rx, |events| {
            events
                .iter()
                .filter(|e| matches!(&***e, Event::Discovery(_)))
                .count()
                >= 2
        })
        .await
        .into_iter()
        .filter_map(|e| match &*e {
            Event::Discovery(d) => Some(d.clone()),
            _ => None,
        })
        .collect();
        let kinds: Vec<_> = toasts.iter().map(|d| d.discovery.kind).collect();
        assert_eq!(toasts.len(), 2, "one toast each: {kinds:?}");
        assert!(
            kinds.contains(&DiscoveryKind::NewEpisodes) && kinds.contains(&DiscoveryKind::NewMedia)
        );
        assert!(toasts.iter().all(|d| d.notify && !d.auto_imported));
        assert_eq!(
            rig.kit.count("media_items").await,
            1,
            "nothing imported without a decision"
        );

        // the user imports the episode: it joins the show that is already there
        let episode = toasts
            .iter()
            .find(|d| d.discovery.kind == DiscoveryKind::NewEpisodes)
            .unwrap();
        rig.ctx
            .importer
            .import_discovery(episode.discovery.id)
            .await
            .unwrap();
        let local: i64 =
            sqlx::query_scalar("SELECT local_episode_count FROM media_items WHERE id = ?")
                .bind(id)
                .fetch_one(rig.kit.db.pool())
                .await
                .unwrap();
        assert_eq!(local, 2);
        assert_eq!(rig.kit.count("media_items").await, 1);
        rig.stop().await;
    }

    /// The provider listed a show late: files are on disk whose episodes had no title and no
    /// picture when the title was matched, and nobody pressed Refresh (the periodic refresh is off
    /// by default). The background worker looks again by itself.
    #[tokio::test]
    async fn episodes_the_provider_described_late_are_found_without_anyone_asking() {
        let (mut rig, _server) = Rig::online().await;
        rig.import(&[
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv",
            "Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv",
        ])
        .await;
        let id = rig.id("Breaking Bad,series").await;
        // matched a while ago, when the provider had nothing on these episodes
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb',
                    external_metadata_id = '1396', last_metadata_refresh = 1 WHERE id = ?",
        )
        .bind(id)
        .execute(rig.kit.db.pool())
        .await
        .unwrap();
        assert!(!rig.ctx.settings.get().sync.refresh_metadata);
        let mut rx = rig.kit.events.subscribe();
        rig.start(fast());
        until("both episodes have their provider titles", || async {
            let titles: Vec<Option<String>> = sqlx::query_scalar(
                "SELECT title FROM episodes WHERE media_item_id = ? ORDER BY episode_number",
            )
            .bind(id)
            .fetch_all(rig.kit.db.pool())
            .await
            .unwrap();
            titles.len() >= 2
                && titles[0].as_deref() == Some("Provider title 1")
                && titles[1].as_deref() == Some("Provider title 2")
        })
        .await;
        let mut told = false;
        for _ in 0..50 {
            told = drain(&mut rx).iter().any(|e| {
                matches!(&**e, Event::LibraryChanged(c)
                    if c.reason == "metadata" && c.media_ids.contains(&id))
            });
            if told {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(told, "the interface is told that the titles changed");
        rig.stop().await;
    }

    /// A show the provider has nothing on - a season without a title or a picture for any of its
    /// episodes - is asked about once, and then left alone for a day, not asked about again on
    /// every pass of the worker.
    #[tokio::test]
    async fn a_show_the_provider_cannot_describe_is_not_asked_about_again_and_again() {
        let (mut rig, server) = Rig::online().await;
        Mock::given(method("GET"))
            .and(path("/tv/1396/season/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 5001, "season_number": 1, "name": "Season 1", "air_date": "2008-01-20",
                "episodes": [{"episode_number": 1, "season_number": 1}]
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        rig.import(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv"])
            .await;
        let id = rig.id("Breaking Bad,series").await;
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb',
                    external_metadata_id = '1396', last_metadata_refresh = 1 WHERE id = ?",
        )
        .bind(id)
        .execute(rig.kit.db.pool())
        .await
        .unwrap();
        async fn show_requests(server: &MockServer) -> usize {
            server
                .received_requests()
                .await
                .unwrap_or_default()
                .iter()
                .filter(|r| r.url.path() == "/tv/1396")
                .count()
        }

        rig.start(fast());
        until("the show is looked at", || async {
            show_requests(&server).await >= 1
        })
        .await;
        // some twenty more passes of the worker (a pass every 100 ms in these tests)
        tokio::time::sleep(Duration::from_millis(2000)).await;
        assert_eq!(
            show_requests(&server).await,
            1,
            "the provider has nothing more to say about it today"
        );
        let (title, picture): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT title, still_cache_key FROM episodes WHERE media_item_id = ? AND episode_number = 1",
        )
        .bind(id)
        .fetch_one(rig.kit.db.pool())
        .await
        .unwrap();
        assert_eq!((title, picture), (None, None), "nothing is made up");
        rig.stop().await;
    }

    #[tokio::test]
    async fn with_automatic_import_new_episodes_are_added_and_their_details_follow() {
        let (mut rig, _server) = Rig::online().await;
        rig.kit
            .patch(json!({
                "performance": {"watcherDebounceMs": 200, "fileStableMs": 500},
                "library": {"autoImport": true}
            }))
            .await;
        rig.import(&["Breaking Bad,series/Season 1/Breaking.Bad.S01E01.mkv"])
            .await;
        let id = rig.id("Breaking Bad,series").await;
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'matched', metadata_provider = 'tmdb', external_metadata_id = '1396' WHERE id = ?",
        )
        .bind(id)
        .execute(rig.kit.db.pool())
        .await
        .unwrap();
        let mut rx = rig.kit.events.subscribe();
        rig.start(fast());
        until("watching", || async {
            rig.ctx
                .watcher
                .get()
                .is_some_and(|w| !w.status().watching.is_empty())
        })
        .await;

        crate::testutil::tree(
            &rig.kit.path(),
            &["Breaking Bad,series/Season 1/Breaking.Bad.S01E02.mkv"],
        );
        until("the episode is in the library with its title", || async {
            let title: Option<String> = sqlx::query_scalar(
                "SELECT title FROM episodes WHERE media_item_id = ? AND episode_number = 2",
            )
            .bind(id)
            .fetch_optional(rig.kit.db.pool())
            .await
            .unwrap()
            .flatten();
            title.as_deref() == Some("Provider title 2")
        })
        .await;
        let (local, new): (i64, i64) = sqlx::query_as(
            "SELECT local_episode_count, new_local_count FROM media_items WHERE id = ?",
        )
        .bind(id)
        .fetch_one(rig.kit.db.pool())
        .await
        .unwrap();
        assert_eq!((local, new), (2, 1));
        assert_eq!(rig.kit.count("media_items").await, 1);
        let told = |events: &[Arc<Event>]| {
            events.iter().any(|e| {
                matches!(
                    &**e,
                    Event::Discovery(d)
                        if d.auto_imported && d.discovery.kind == DiscoveryKind::NewEpisodes
                )
            })
        };
        assert!(told(&drain_until(&mut rx, told).await));
        rig.stop().await;
    }

    #[tokio::test]
    async fn switching_monitoring_off_stops_the_watching_but_not_the_app() {
        let (mut rig, _server) = Rig::online().await;
        rig.start(fast());
        until("watching", || async {
            rig.ctx
                .watcher
                .get()
                .is_some_and(|w| w.status().watching.contains(&rig.kit.root.id))
        })
        .await;
        rig.kit
            .patch(json!({"library": {"monitorFilesystem": false}}))
            .await;
        until("not watching", || async {
            rig.ctx
                .watcher
                .get()
                .is_some_and(|w| w.status().watching.is_empty())
        })
        .await;
        rig.kit
            .patch(json!({"library": {"monitorFilesystem": true}}))
            .await;
        until("watching again", || async {
            rig.ctx
                .watcher
                .get()
                .is_some_and(|w| w.status().watching.contains(&rig.kit.root.id))
        })
        .await;
        rig.stop().await;
    }

    #[tokio::test]
    async fn the_startup_scan_and_the_periodic_reconciliation_follow_the_settings() {
        let (mut rig, _server) = Rig::online().await;
        rig.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);
        // switched off: nothing is looked at
        rig.kit
            .patch(json!({"library": {"startupScan": false, "periodicReconcileMinutes": 0}}))
            .await;
        rig.start(fast());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(rig.kit.count("scan_jobs").await, 0);
        rig.stop().await;

        // startup scan on: what is new is announced, not imported behind the user's back
        let (mut rig, _server) = Rig::online().await;
        rig.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);
        rig.start(fast());
        until("the startup scan found the show", || async {
            rig.kit.count("discoveries").await == 1
        })
        .await;
        assert_eq!(rig.kit.count("media_items").await, 0);
        let kind: String = sqlx::query_scalar("SELECT kind FROM scan_jobs ORDER BY id LIMIT 1")
            .fetch_one(rig.kit.db.pool())
            .await
            .unwrap();
        assert_eq!(kind, "startup");
        rig.stop().await;

        // periodic reconciliation picks up what the watcher could not have seen
        let (mut rig, _server) = Rig::online().await;
        rig.kit
            .patch(json!({"library": {"startupScan": false, "monitorFilesystem": false}}))
            .await;
        let mut tuning = fast();
        tuning.reconcile_every = Some(Duration::from_millis(250));
        rig.start(tuning);
        rig.kit
            .add(&["Severance,series/Season 1/Severance.S01E01.mkv"]);
        until("the reconciliation found it", || async {
            rig.kit.count("discoveries").await == 1
        })
        .await;
        let kinds: Vec<String> = sqlx::query_scalar("SELECT DISTINCT kind FROM scan_jobs")
            .fetch_all(rig.kit.db.pool())
            .await
            .unwrap();
        assert_eq!(kinds, vec!["reconcile".to_string()]);
        rig.stop().await;
    }

    #[tokio::test]
    async fn every_worker_stops_promptly_on_shutdown() {
        let (mut rig, _server) = Rig::online().await;
        rig.start(WorkerTuning::default());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let started = Instant::now();
        rig.stop().await;
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }
}
