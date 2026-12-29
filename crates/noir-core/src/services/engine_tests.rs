//! Tests of the engine facade. Everything goes through [`Engine::dispatch`] - the
//! one entry point the desktop shell and the dev server share - so what passes here
//! is what the user interface really gets. Providers are either unreachable (the
//! offline journey) or played by a local mock server.

use std::time::Duration;

use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::errors::IpcError;
use crate::services::jobs::JobTuning;
use crate::testutil::{age_files, dead_endpoints, fast_http, tree};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n................................................................";
const WAIT: Duration = Duration::from_secs(30);

/// With the background workers off nothing matches titles, so a scan must not wait
/// for them for long.
fn job_tuning() -> JobTuning {
    JobTuning {
        match_wait_max: Duration::from_secs(2),
        match_stall: Duration::from_millis(100),
        artwork_wait_max: Duration::from_secs(2),
        artwork_stall: Duration::from_millis(100),
        poll: Duration::from_millis(20),
    }
}

fn worker_tuning() -> WorkerTuning {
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

fn config(base: &Path, endpoints: ProviderEndpoints) -> EngineConfig {
    let mut c = EngineConfig::new(AppPaths::under(base), "9.9.9-test");
    c.endpoints = Some(endpoints);
    c.http = Some(fast_http());
    c.jobs = job_tuning();
    c.workers = worker_tuning();
    c.start_workers = false;
    c.load_dotenv = false;
    c.use_environment = false;
    c
}

struct Rig {
    engine: Arc<Engine>,
    _data: TempDir,
    lib: TempDir,
}

impl Rig {
    async fn new() -> Self {
        Self::with(dead_endpoints()).await
    }

    async fn with(endpoints: ProviderEndpoints) -> Self {
        Self::build(endpoints, false).await
    }

    /// The background workers run too, like in the application.
    async fn running(endpoints: ProviderEndpoints) -> Self {
        Self::build(endpoints, true).await
    }

    async fn build(endpoints: ProviderEndpoints, workers: bool) -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut config = config(data.path(), endpoints);
        config.start_workers = workers;
        config.paths.ensure_dirs().unwrap();
        let engine = Engine::start_with_db(config, Db::open_in_memory().await.unwrap())
            .await
            .unwrap();
        Self {
            engine,
            _data: data,
            lib: tempfile::tempdir().unwrap(),
        }
    }

    fn lib_path(&self) -> String {
        crate::library::scanner::normalize_root(self.lib.path())
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// Creates files below the library folder and makes them look complete
    /// (not "still being copied").
    fn add(&self, files: &[&str]) {
        tree(self.lib.path(), files);
        age_files(self.lib.path(), 3600);
    }

    async fn call(&self, command: &str, args: Value) -> Value {
        match self.engine.dispatch(command, args).await {
            Ok(v) => v,
            Err(e) => panic!("{command} failed: {e}"),
        }
    }

    async fn typed<T: serde::de::DeserializeOwned>(&self, command: &str, args: Value) -> T {
        let v = self.call(command, args).await;
        serde_json::from_value(v.clone())
            .unwrap_or_else(|e| panic!("{command} answered something unexpected ({e}): {v}"))
    }

    async fn refused(&self, command: &str, args: Value) -> IpcError {
        match self.engine.dispatch(command, args).await {
            Ok(v) => panic!("{command} should have been refused, it answered {v}"),
            Err(e) => e.to_ipc(),
        }
    }

    /// "Choose Your Media Folder" -> the first import, waited for.
    async fn add_library(&self) -> ScanProgress {
        let added = self
            .call("root_add", json!({"path": self.lib_path()}))
            .await;
        self.scan_finished(added["jobId"].as_i64().unwrap()).await
    }

    async fn scan_finished(&self, job_id: i64) -> ScanProgress {
        let done = self
            .engine
            .ctx
            .jobs
            .wait(job_id, WAIT)
            .await
            .expect("the scan finishes");
        assert_eq!(done.state, "completed", "scan failed: {:?}", done.error);
        done
    }

    async fn sync_finished(&self, job_id: i64) -> SyncProgress {
        self.engine
            .sync
            .wait(job_id, WAIT)
            .await
            .expect("the synchronisation finishes")
    }

    async fn run_sync(&self, request: Value) -> SyncProgress {
        let started = self.call("sync_start", json!({ "request": request })).await;
        self.sync_finished(started["jobId"].as_i64().unwrap()).await
    }

    async fn library(&self, query: Value) -> MediaPage {
        self.typed("library_list", json!({ "query": query })).await
    }

    async fn counts(&self) -> LibraryCounts {
        self.typed("library_counts", Value::Null).await
    }

    async fn id_of(&self, title: &str) -> i64 {
        self.library(json!({}))
            .await
            .items
            .iter()
            .find(|m| m.title == title)
            .unwrap_or_else(|| panic!("{title} is not in the library"))
            .id
    }

    async fn details(&self, id: i64) -> MediaDetails {
        self.typed("media_details", json!({ "id": id })).await
    }

    /// `(local, watched, unwatched)` of one title as the details page shows them.
    async fn stats(&self, id: i64) -> (u32, u32, u32) {
        let s = self.details(id).await.stats;
        (s.local, s.watched, s.unwatched)
    }

    async fn settle_jobs(&self) {
        let started = std::time::Instant::now();
        while self.engine.ctx.jobs.is_running() && started.elapsed() < WAIT {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!self.engine.ctx.jobs.is_running());
    }
}

fn op(progress: &SyncProgress, kind: OperationKind) -> &OperationStatus {
    progress
        .operations
        .iter()
        .find(|o| o.kind == kind)
        .unwrap_or_else(|| panic!("no {kind:?} operation in {progress:?}"))
}

const SHOWS: &[&str] = &[
    "Dune (2021),movie/Dune.2021.1080p.mkv",
    "Breaking Bad,series/Season 01/Breaking.Bad.S01E01.mkv",
    "Breaking Bad,series/Season 01/Breaking.Bad.S01E02.mkv",
    "Naruto,anime/[Group] Naruto - 001.mkv",
    "Naruto,anime/[Group] Naruto - 002.mkv",
    "Naruto,anime/[Group] Naruto - 003.mkv",
    "Your Name,anime-movie/Your.Name.2016.1080p.mkv",
    // not a media folder: no category in its name
    "Holiday photos/readme.txt",
];

// ---------------------------------------------------------------------------
// The registry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_registered_command_is_dispatched() {
    let rig = Rig::new().await;
    let mut seen = std::collections::HashSet::new();
    for name in COMMANDS {
        assert!(seen.insert(*name), "{name} is registered twice");
        // empty arguments: most commands answer, some refuse - none is unknown
        if let Err(e) = rig.engine.dispatch(name, json!({})).await {
            assert_ne!(
                e.code(),
                "unknown_command",
                "{name} is listed but not wired"
            );
        }
        // `null` is how the UI calls commands that take nothing
        if let Err(e) = rig.engine.dispatch(name, Value::Null).await {
            assert_ne!(e.code(), "unknown_command");
        }
    }
    assert!(
        COMMANDS.len() >= 50,
        "the registry shrank to {}",
        COMMANDS.len()
    );
    for essential in [
        "app_info",
        "root_add",
        "scan_start",
        "sync_start",
        "settings_update",
        "library_list",
        "media_details",
        "episode_watched",
        "media_favorite",
        "match_set",
        "season_refresh",
        "season_match_candidates",
        "season_match_set",
        "season_match_clear",
        "discovery_import",
        "credential_set",
    ] {
        assert!(COMMANDS.contains(&essential), "{essential} is missing");
    }
}

#[tokio::test]
async fn the_artwork_commands_report_and_retry_without_any_failure_to_report() {
    let rig = Rig::new().await;
    let retried: CacheStats = rig.typed("artwork_retry", Value::Null).await;
    assert_eq!(
        (retried.artwork_failed, retried.artwork_failures.len()),
        (0, 0)
    );
    let report: ArtworkReport = rig
        .typed("artwork_report", json!({"key": "not-an-image-key"}))
        .await;
    assert_eq!(report.verdict, "unknown");
    let report: ArtworkReport = rig
        .typed(
            "artwork_report",
            json!({"key": "0123456789abcdef0123456789abcdef"}),
        )
        .await;
    assert_eq!(report.verdict, "unknown", "{report:?}");
}

#[tokio::test]
async fn unknown_commands_are_refused_with_a_stable_code() {
    let rig = Rig::new().await;
    let e = rig.refused("format_my_disk", json!({})).await;
    assert_eq!(e.code, "unknown_command");
    assert!(e.message.contains("format_my_disk"));
    assert!(!e.retryable);
}

#[tokio::test]
async fn bad_arguments_are_refused_politely_and_do_not_change_anything() {
    let rig = Rig::new().await;
    // wrong shapes
    for (cmd, args) in [
        ("media_details", json!({})),
        ("media_details", json!({"id": "seven"})),
        ("artwork_report", json!({})),
        ("artwork_report", json!({"key": 7})),
        ("library_list", json!({"query": {"sort": "sideways"}})),
        ("settings_update", json!({})),
        (
            "cache_clear",
            json!({"kind": "everything-and-the-kitchen-sink"}),
        ),
        (
            "match_set",
            json!({"mediaId": 1, "provider": "imdb", "externalId": "1"}),
        ),
        ("root_add", json!({"path": "/this/folder/does/not/exist"})),
        ("credential_set", json!({"value": "short"})),
        (
            "credential_set",
            json!({"value": "has spaces in it, so it cannot be a token"}),
        ),
    ] {
        let e = rig.refused(cmd, args.clone()).await;
        assert_eq!(e.code, "invalid_input", "{cmd} {args}: {}", e.message);
        assert!(!e.message.is_empty());
    }
    // things that do not exist
    for (cmd, args) in [
        ("media_details", json!({"id": 4242})),
        ("episode_watched", json!({"id": 4242, "watched": true})),
        ("root_remove", json!({"id": 4242})),
        (
            "fs_list_dir",
            json!({"path": "/this/folder/does/not/exist"}),
        ),
        (
            "file_assign",
            json!({"fileId": 4242, "season": 1, "episode": 1}),
        ),
    ] {
        let e = rig.refused(cmd, args.clone()).await;
        assert_eq!(e.code, "not_found", "{cmd} {args}: {}", e.message);
    }
    // a rejected credential is not stored
    assert!(!rig.engine.credential_status().configured);
    assert!(rig
        .call("roots_list", Value::Null)
        .await
        .as_array()
        .unwrap()
        .is_empty());
}

// ---------------------------------------------------------------------------
// First run, offline: the whole journey
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_first_run_journey_works_without_any_provider() {
    let rig = Rig::new().await;
    rig.add(SHOWS);
    // a freshly announced show that has no episodes yet must still be importable
    std::fs::create_dir_all(rig.lib.path().join("Planet Earth,series")).unwrap();
    age_files(rig.lib.path(), 3600);
    let mut events = rig.engine.subscribe();

    // --- before anything is set up
    let info: AppInfo = rig.typed("app_info", Value::Null).await;
    assert_eq!(info.version, "9.9.9-test");
    assert!(!info.onboarded, "nothing chosen yet");
    assert_eq!(info.root_count, 0);
    assert!(!info.tmdb_credentials.configured);
    assert_eq!(info.external_requests.len(), 3);
    assert!(info
        .external_requests
        .iter()
        .all(|r| !r.host.is_empty() && !r.purpose.is_empty() && !r.data_sent.is_empty()));
    let empty: HomeData = rig.typed("home", Value::Null).await;
    assert!(empty.recently_added.is_empty() && empty.heroes.is_empty());

    // --- "Choose Your Media Folder": browse, then preview before committing
    let listing: DirListing = rig
        .typed("fs_list_dir", json!({"path": rig.lib_path()}))
        .await;
    let folders: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert!(folders.contains(&"Breaking Bad,series") && folders.contains(&"Holiday photos"));
    assert!(listing.parent.is_some() && !listing.shortcuts.is_empty());

    let preview: FolderPreview = rig
        .typed("folder_inspect", json!({"path": rig.lib_path()}))
        .await;
    assert!(preview.exists && preview.readable && preview.problem.is_none());
    assert_eq!(
        (
            preview.media_folders,
            preview.movies,
            preview.series,
            preview.anime,
            preview.anime_movies
        ),
        (5, 1, 2, 1, 1),
        "{preview:?}"
    );
    assert_eq!(preview.videos, 7);
    assert_eq!(preview.empty_folders, 1);
    assert!(preview.hint.is_none());
    assert!(preview
        .sample
        .iter()
        .any(|s| s.title == "Naruto" && s.files == 3));
    let nothing: FolderPreview = rig
        .typed(
            "folder_inspect",
            json!({"path": "/this/folder/does/not/exist"}),
        )
        .await;
    assert!(!nothing.exists && nothing.problem.is_some());
    let photos: FolderPreview = rig
        .typed(
            "folder_inspect",
            json!({"path": format!("{}/Holiday photos", rig.lib_path())}),
        )
        .await;
    assert!(photos.readable && photos.media_folders == 0 && photos.hint.is_some());

    // --- import it
    let scan = rig.add_library().await;
    assert_eq!(scan.items_identified, 5);
    let roots: Vec<RootDto> = rig.typed("roots_list", Value::Null).await;
    assert_eq!(roots.len(), 1);
    assert!(roots[0].available && roots[0].enabled);
    assert_eq!(roots[0].item_count, 5);
    assert_eq!(roots[0].path, rig.lib_path());
    assert!(roots[0].last_successful_scan_at.is_some());
    let info: AppInfo = rig.typed("app_info", Value::Null).await;
    assert!(info.onboarded && info.root_count == 1);

    // overlapping folders are refused whichever way round they overlap
    for path in [
        format!("{}/Breaking Bad,series", rig.lib_path()),
        rig.lib_path(),
        std::path::Path::new(&rig.lib_path())
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ] {
        let e = rig.refused("root_add", json!({ "path": path })).await;
        assert_eq!(e.code, "conflict", "{path}: {}", e.message);
    }
    assert_eq!(
        rig.call("roots_list", Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // --- the library
    let counts = rig.counts().await;
    assert_eq!(
        (
            counts.all,
            counts.movies,
            counts.series,
            counts.anime,
            counts.anime_movies,
            counts.favorites
        ),
        (5, 1, 2, 1, 1, 0)
    );
    let series = rig.library(json!({"categories": ["series"]})).await;
    assert_eq!(
        series
            .items
            .iter()
            .map(|m| m.title.as_str())
            .collect::<Vec<_>>(),
        ["Breaking Bad", "Planet Earth"]
    );
    assert_eq!(series.total, 2);
    let found = rig.library(json!({"search": "naru"})).await;
    assert_eq!(found.items.len(), 1);
    let hits: Vec<SearchHit> = rig.typed("search", json!({"text": "breaking"})).await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].media.title, "Breaking Bad");
    let none: Vec<SearchHit> = rig.typed("search", json!({"text": "zzzzqqq"})).await;
    assert!(none.is_empty());
    let page = rig.library(json!({"limit": 2, "offset": 2})).await;
    assert_eq!((page.items.len(), page.total), (2, 5));

    let planet = rig.id_of("Planet Earth").await;
    assert_eq!(
        rig.stats(planet).await,
        (0, 0, 0),
        "a show without episodes is in the library, with nothing to watch yet"
    );

    // --- a title, its episodes, and what has been watched
    let bb = rig.id_of("Breaking Bad").await;
    let details = rig.details(bb).await;
    assert_eq!(details.card.category, Category::Series);
    assert_eq!(details.stats.metadata, None, "nothing is invented offline");
    assert_eq!(
        (
            details.stats.local,
            details.stats.watched,
            details.stats.unwatched
        ),
        (2, 0, 2)
    );
    assert_eq!(details.seasons.len(), 1);
    assert!(details.description.is_none() && details.card.poster.is_none());
    let episodes: Vec<EpisodeDto> = rig.typed("media_episodes", json!({"id": bb})).await;
    assert_eq!(
        episodes
            .iter()
            .map(|e| (e.season, e.number))
            .collect::<Vec<_>>(),
        [(1, 1), (1, 2)]
    );
    assert!(episodes.iter().all(|e| e.available && e.title.is_none()));

    rig.call(
        "episode_watched",
        json!({"id": episodes[0].id, "watched": true}),
    )
    .await;
    assert_eq!(rig.stats(bb).await, (2, 1, 1));
    rig.call("media_favorite", json!({"id": bb, "favorite": true}))
        .await;
    let favorites = rig.library(json!({"favoritesOnly": true})).await;
    assert_eq!(favorites.items.len(), 1);
    assert!(favorites.items[0].favorite);
    let home: HomeData = rig.typed("home", Value::Null).await;
    assert!(home.favorites.iter().any(|m| m.id == bb));
    assert_eq!(
        home.recently_added.len(),
        4,
        "Home shelves show what can be played: the show without episodes waits in the library"
    );
    assert_eq!(home.counts.favorites, 1);
    // flipping it back
    rig.call("media_watched", json!({"id": bb, "watched": true}))
        .await;
    assert_eq!(rig.stats(bb).await, (2, 2, 0));
    rig.call("media_watched", json!({"id": bb, "watched": false}))
        .await;
    assert_eq!(rig.stats(bb).await, (2, 0, 2));
    rig.call(
        "episode_watched",
        json!({"id": episodes[0].id, "watched": true}),
    )
    .await;

    // --- a rescan finds nothing new and creates no duplicates
    let again = rig.call("scan_start", json!({})).await;
    rig.scan_finished(again["jobId"].as_i64().unwrap()).await;
    assert_eq!(rig.counts().await.all, 5);
    assert_eq!(rig.stats(bb).await, (2, 1, 1));

    // --- the whole "Continue watching" list, and forgetting a half-watched episode
    let up_next: Vec<ContinueItem> = rig.typed("continue_watching", Value::Null).await;
    assert_eq!(up_next.len(), 1, "one episode is watched, the next waits");
    assert_eq!(up_next[0].media.id, bb);
    assert_eq!(up_next[0].target.kind, ResumeKind::Next);
    assert_eq!(up_next[0].target.episode.episode_id, episodes[1].id);
    watch::report_progress(
        &rig.engine.ctx.db,
        episodes[1].id,
        120.0,
        Some(1500.0),
        90,
        false,
    )
    .await
    .unwrap();
    let partway: Vec<ContinueItem> = rig.typed("continue_watching", json!({"limit": 5})).await;
    assert_eq!(partway.len(), 1);
    assert_eq!(partway[0].target.kind, ResumeKind::Resume);
    assert_eq!(partway[0].target.position_seconds, 120.0);
    rig.call(
        "episode_watched",
        json!({"id": episodes[1].id, "watched": false}),
    )
    .await;
    let cleared: Vec<ContinueItem> = rig.typed("continue_watching", Value::Null).await;
    assert_eq!(cleared[0].target.kind, ResumeKind::Next);
    assert_eq!(
        cleared[0].target.position_seconds, 0.0,
        "the position was forgotten"
    );

    // --- Settings: the three switches are separate and persistent
    let before: Settings = rig.typed("settings_get", Value::Null).await;
    assert!(before.sync.update_new_episodes && before.sync.update_new_shows);
    assert!(!before.sync.refresh_metadata);
    let after: Settings = rig
        .typed(
            "settings_update",
            json!({"patch": {"sync": {"updateNewEpisodes": false}}}),
        )
        .await;
    assert!(!after.sync.update_new_episodes);
    assert!(
        after.sync.update_new_shows,
        "the other switches stay as they were"
    );
    assert!(!after.sync.refresh_metadata);
    let announced = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(e) = events.recv().await {
                if let Event::SettingsChanged(s) = &*e {
                    break s.sync.update_new_episodes;
                }
            }
        }
    })
    .await
    .expect("the settings change is announced to every window");
    assert!(!announced);

    // --- "Confirm": a new episode and a new show appear on disk
    rig.add(&[
        "Breaking Bad,series/Season 01/Breaking.Bad.S01E03.mkv",
        "Severance,series/Season 01/Severance.S01E01.mkv",
    ]);
    let run = rig
        .run_sync(json!({"newEpisodes": true, "newShows": true}))
        .await;
    assert_eq!(run.state, "completed");
    let episodes_op = op(&run, OperationKind::NewEpisodes);
    assert_eq!(
        episodes_op.state,
        OperationState::Skipped,
        "switched off in Settings: not performed"
    );
    let shows_op = op(&run, OperationKind::NewShows);
    assert_eq!(
        (shows_op.state, shows_op.added),
        (OperationState::Completed, 1)
    );
    assert_eq!(
        rig.stats(bb).await,
        (2, 1, 1),
        "the disabled operation did nothing"
    );
    let severance = rig.id_of("Severance").await;
    assert_eq!(rig.stats(severance).await, (1, 0, 1));

    // switch it on: now the episode arrives; watched progress stays
    rig.call(
        "settings_update",
        json!({"patch": {"sync": {"updateNewEpisodes": true}}}),
    )
    .await;
    let run = rig.run_sync(json!({"newEpisodes": true})).await;
    let episodes_op = op(&run, OperationKind::NewEpisodes);
    assert_eq!(
        (episodes_op.state, episodes_op.added, episodes_op.failed),
        (OperationState::Completed, 1, 0),
        "{episodes_op:?}"
    );
    assert_eq!(
        rig.stats(bb).await,
        (3, 1, 2),
        "local grows, the watched count stays"
    );
    assert_eq!(rig.details(bb).await.stats.metadata, None);
    let latest: SyncProgress = rig.typed("sync_status", Value::Null).await;
    assert_eq!(latest.job_id, run.job_id);
    let history: Vec<SyncProgress> = rig.typed("sync_history", json!({"limit": 5})).await;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].job_id, run.job_id, "newest first");

    // everything off: the request is refused, nothing runs
    rig.call(
        "settings_update",
        json!({"patch": {"sync": {"updateNewEpisodes": false, "updateNewShows": false}}}),
    )
    .await;
    let e = rig
        .refused(
            "sync_start",
            json!({"request": {"newEpisodes": true, "newShows": true}}),
        )
        .await;
    assert_eq!(e.code, "invalid_input");
    assert!(e.message.contains("turned off"), "{}", e.message);
    let e = rig.refused("sync_start", json!({"request": {}})).await;
    assert_eq!(e.code, "invalid_input");

    // --- credentials: saved, masked, never echoed
    let saved: Value = rig.call("credential_set", json!({"value": KEY})).await;
    assert_eq!(saved["configured"], true);
    assert_eq!(saved["source"], "stored");
    assert_eq!(saved["hint"], "••••cdef");
    let everything = [
        saved.to_string(),
        rig.call("app_info", Value::Null).await.to_string(),
        rig.call("settings_get", Value::Null).await.to_string(),
        rig.call("credential_status", Value::Null).await.to_string(),
        rig.call("logs_tail", json!({"lines": 500}))
            .await
            .to_string(),
        rig.call("scan_history", Value::Null).await.to_string(),
    ]
    .join("\n");
    assert!(!everything.contains(KEY), "the credential leaked to the UI");
    let removed: Value = rig.call("credential_set", json!({"value": null})).await;
    assert_eq!(removed["configured"], false);

    // --- diagnostics and caches work offline too
    let stats: CacheStats = rig.typed("cache_stats", Value::Null).await;
    assert_eq!((stats.artwork_files, stats.metadata_entries), (0, 0));
    let _: CacheStats = rig.typed("cache_clear", json!({"kind": "all"})).await;
    let status: MetadataStatus = rig.typed("metadata_status", Value::Null).await;
    assert_ne!(status.online, Some(true));
    let probe: ProbeResult = rig.typed("anilist_test", Value::Null).await;
    assert!(!probe.ok && !probe.message.is_empty());
    let discover: DiscoverData = rig.typed("discover", json!({})).await;
    assert!(
        discover.items.is_empty(),
        "trending is only shown while online"
    );

    // --- removing a folder removes the titles from NOIR and never touches the files
    rig.settle_jobs().await;
    rig.call("root_remove", json!({"id": roots[0].id})).await;
    assert_eq!(rig.counts().await.all, 0);
    assert!(rig
        .call("roots_list", Value::Null)
        .await
        .as_array()
        .unwrap()
        .is_empty());
    assert!(
        rig.lib
            .path()
            .join("Breaking Bad,series/Season 01/Breaking.Bad.S01E01.mkv")
            .exists(),
        "the user's files are never touched"
    );
    rig.engine.shutdown().await;
}

// ---------------------------------------------------------------------------
// Discoveries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn discoveries_are_imported_ignored_and_restored_through_commands() {
    let rig = Rig::new().await;
    rig.add(&["Breaking Bad,series/Season 01/Breaking.Bad.S01E01.mkv"]);
    rig.add_library().await;
    let bb = rig.id_of("Breaking Bad").await;

    // the user is not watching; two things appear in the library folder
    rig.add(&[
        "Breaking Bad,series/Season 01/Breaking.Bad.S01E02.mkv",
        "Dune (2021),movie/Dune.2021.mkv",
    ]);
    let reconcile = || async {
        let id = rig
            .engine
            .ctx
            .jobs
            .start_scan(None, Policy::Automatic, "reconcile")
            .await
            .unwrap();
        rig.scan_finished(id).await;
    };
    reconcile().await;

    let pending: Vec<DiscoveryDto> = rig.typed("discoveries_list", Value::Null).await;
    assert_eq!(pending.len(), 2, "{pending:?}");
    let movie = pending
        .iter()
        .find(|d| d.kind == DiscoveryKind::NewMedia)
        .expect("the new movie");
    let episode = pending
        .iter()
        .find(|d| d.kind == DiscoveryKind::NewEpisodes)
        .expect("the new episode");
    assert_eq!((movie.title.as_str(), movie.file_count), ("Dune", 1));
    assert_eq!(
        (episode.media_id, episode.file_count, episode.episode_count),
        (Some(bb), 1, 1),
        "new episodes of a known show are never a second show"
    );
    assert_eq!(rig.counts().await.pending_discoveries, 2);
    assert_eq!(
        rig.counts().await.all,
        1,
        "nothing is imported behind the user's back"
    );
    assert_eq!(rig.stats(bb).await.0, 1);

    // looking again does not announce the same things twice
    reconcile().await;
    let again: Vec<DiscoveryDto> = rig.typed("discoveries_list", Value::Null).await;
    assert_eq!(again.len(), 2);

    // Ignore the movie
    rig.call("discovery_ignore", json!({"id": movie.id})).await;
    let pending: Vec<DiscoveryDto> = rig.typed("discoveries_list", Value::Null).await;
    assert_eq!(pending.len(), 1);
    let ignored: Vec<IgnoredDiscoveryDto> = rig.typed("ignored_list", Value::Null).await;
    assert_eq!(ignored.len(), 1);
    assert_eq!(ignored[0].title.as_deref(), Some("Dune"));
    reconcile().await;
    assert_eq!(
        rig.typed::<Vec<DiscoveryDto>>("discoveries_list", Value::Null)
            .await
            .len(),
        1,
        "an ignored folder stays quiet"
    );

    // Import the episode: the show gets a second episode, not a duplicate
    let imported = rig
        .call("discovery_import", json!({"id": episode.id}))
        .await;
    assert_eq!(imported["created"], false);
    assert_eq!(imported["mediaId"], bb);
    assert_eq!(imported["episodesAdded"], 1);
    assert_eq!(rig.stats(bb).await, (2, 0, 2));
    assert_eq!(rig.counts().await.all, 1);
    assert!(rig
        .typed::<Vec<DiscoveryDto>>("discoveries_list", Value::Null)
        .await
        .is_empty());

    // Changed their mind about the movie
    rig.call("ignored_restore", json!({"id": ignored[0].id}))
        .await;
    rig.settle_jobs().await;
    let pending: Vec<DiscoveryDto> = rig.typed("discoveries_list", Value::Null).await;
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].title, "Dune");
    assert!(rig
        .typed::<Vec<IgnoredDiscoveryDto>>("ignored_list", Value::Null)
        .await
        .is_empty());

    // Import everything that is left
    let all: BulkImportResult = rig.typed("discovery_import_all", Value::Null).await;
    assert_eq!((all.imported, all.failed), (1, 0));
    assert_eq!(rig.counts().await.all, 2);
    assert_eq!(rig.counts().await.pending_discoveries, 0);

    // ... and a rescan still creates no duplicates
    let again = rig.call("scan_start", json!({})).await;
    rig.scan_finished(again["jobId"].as_i64().unwrap()).await;
    assert_eq!(rig.counts().await.all, 2);
    assert_eq!(rig.stats(bb).await.0, 2);
}

#[tokio::test]
async fn auto_import_brings_new_items_in_without_asking() {
    let rig = Rig::new().await;
    rig.add(&["Breaking Bad,series/Season 01/Breaking.Bad.S01E01.mkv"]);
    rig.add_library().await;
    let bb = rig.id_of("Breaking Bad").await;
    rig.call(
        "settings_update",
        json!({"patch": {"library": {"autoImport": true}}}),
    )
    .await;
    rig.add(&[
        "Breaking Bad,series/Season 01/Breaking.Bad.S01E02.mkv",
        "Dune (2021),movie/Dune.2021.mkv",
    ]);
    let id = rig
        .engine
        .ctx
        .jobs
        .start_scan(None, Policy::Automatic, "reconcile")
        .await
        .unwrap();
    rig.scan_finished(id).await;
    assert_eq!(rig.counts().await.all, 2);
    assert_eq!(rig.stats(bb).await.0, 2);
    assert!(rig
        .typed::<Vec<DiscoveryDto>>("discoveries_list", Value::Null)
        .await
        .is_empty());
}

// ---------------------------------------------------------------------------
// Providers (a local mock server plays TMDB)
// ---------------------------------------------------------------------------

async fn tmdb_with_two_dunes() -> MockServer {
    let server = MockServer::start().await;
    let get = |p: &'static str, body: Value| {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
    };
    get(
        "/configuration",
        json!({"images": {
            "base_url": "http://image.tmdb.org/t/p/", "secure_base_url": "https://img.example/t/p/",
            "poster_sizes": ["w185", "w500", "original"], "backdrop_sizes": ["w780", "w1280", "original"],
            "still_sizes": ["w185", "w300", "original"]}}),
    )
    .mount(&server)
    .await;
    let movie = |id: i64, year: &str| {
        json!({"id": id, "title": "Dune", "original_title": "Dune", "overview": format!("Dune ({year})."),
               "release_date": format!("{year}-01-01"), "poster_path": format!("/p{id}.jpg"),
               "vote_average": 7.9, "vote_count": 5000, "popularity": 60.0, "adult": false})
    };
    get(
        "/search/movie",
        json!({"results": [movie(841, "1984"), movie(438631, "2021")]}),
    )
    .mount(&server)
    .await;
    get(
        "/movie/438631",
        json!({"id": 438631, "title": "Dune", "original_title": "Dune",
               "overview": "Paul Atreides travels to the most dangerous planet.", "tagline": "Beyond fear, destiny awaits.",
               "status": "Released", "release_date": "2021-09-15", "runtime": 155,
               "genres": [{"id": 878, "name": "Science Fiction"}], "vote_average": 7.8, "vote_count": 11000,
               "popularity": 90.0, "poster_path": "/p438631.jpg", "backdrop_path": "/b438631.jpg",
               "production_companies": [{"id": 1, "name": "Legendary"}], "external_ids": {"imdb_id": "tt1160419"}}),
    )
    .mount(&server)
    .await;
    get("/authentication", json!({"success": true}))
        .mount(&server)
        .await;
    for p in ["/img/w500/p438631.jpg", "/img/w1280/b438631.jpg"] {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(PNG)
                    .insert_header("content-type", "image/png"),
            )
            .mount(&server)
            .await;
    }
    server
}

#[tokio::test]
async fn an_ambiguous_title_waits_for_the_user_and_the_choice_sticks() {
    let server = tmdb_with_two_dunes().await;
    let rig = Rig::running(ProviderEndpoints {
        tmdb_api: server.uri(),
        tmdb_image_base: Some(format!("{}/img", server.uri())),
        anilist_api: format!("{}/graphql", server.uri()),
    })
    .await;
    rig.call("credential_set", json!({"value": KEY})).await;
    let test = rig.call("credential_test", json!({})).await;
    assert_eq!(test["ok"], true, "{test}");

    rig.add(&["Dune,movie/Dune.mkv"]);
    rig.add_library().await;
    let dune = rig.id_of("Dune").await;

    // two films are called Dune: NOIR does not pick one
    let card = &rig.library(json!({})).await.items[0];
    assert_eq!(card.metadata_state, MetadataState::Ambiguous);
    assert_eq!(rig.counts().await.needs_review, 1);
    let before = rig.details(dune).await;
    assert!(before.description.is_none() && before.external_id.is_none());
    assert!(before.candidates_available);

    // the picker offers both, with year and description
    let found: CandidatesResponse = rig
        .typed("match_candidates", json!({"mediaId": dune}))
        .await;
    assert_eq!(found.provider, Provider::Tmdb);
    assert!(!found.offline && !found.needs_credentials);
    assert_eq!(found.candidates.len(), 2);
    assert!(found
        .candidates
        .iter()
        .all(|c| c.year.is_some() && c.overview.is_some() && c.poster.is_some()));
    let chosen = found
        .candidates
        .iter()
        .find(|c| c.year == Some(2021))
        .expect("the 2021 film");

    // the user's choice is applied, kept, and survives a refresh
    rig.call(
        "match_set",
        json!({"mediaId": dune, "provider": "tmdb", "externalId": chosen.external_id}),
    )
    .await;
    let after = rig.details(dune).await;
    assert_eq!(after.card.metadata_state, MetadataState::Manual);
    assert_eq!(after.external_id.as_deref(), Some("438631"));
    assert_eq!(after.provider, Some(Provider::Tmdb));
    assert_eq!(after.card.year, Some(2021));
    assert_eq!(
        after.description.as_deref(),
        Some("Paul Atreides travels to the most dangerous planet.")
    );
    assert_eq!(after.genres, ["Science Fiction"]);
    assert_eq!(rig.counts().await.needs_review, 0);
    rig.call("media_refresh", json!({"mediaId": dune})).await;
    let refreshed = rig.details(dune).await;
    assert_eq!(refreshed.external_id.as_deref(), Some("438631"));
    assert_eq!(refreshed.card.metadata_state, MetadataState::Manual);

    // the artwork behind the protocol: downloaded once, then served from disk
    let poster = refreshed.card.poster.clone().expect("a poster key");
    let art = rig.engine.artwork(&poster).await.unwrap();
    assert_eq!(art.bytes, PNG.len() as u64);
    assert_eq!(art.content_type, "image/png");
    assert_eq!(std::fs::read(&art.path).unwrap(), PNG);
    let stats: CacheStats = rig.typed("cache_stats", Value::Null).await;
    assert!(stats.artwork_files >= 1 && stats.metadata_entries >= 1);
    assert!(rig.engine.artwork("../../etc/passwd").await.is_err());
    assert!(rig
        .engine
        .artwork("0123456789abcdef0123456789abcdef")
        .await
        .is_err());

    // starting over is possible
    rig.call("match_reset", json!({"mediaId": dune})).await;
    let reset = rig.details(dune).await;
    assert!(reset.external_id.is_none());
    assert_ne!(reset.card.metadata_state, MetadataState::Manual);
}

/// A TMDB that knows one series, "Night Ferry", with a poster, text, date and score for each season.
async fn tmdb_with_a_two_season_show() -> MockServer {
    let server = MockServer::start().await;
    let get = |p: &'static str, body: Value| {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
    };
    get(
        "/configuration",
        json!({"images": {
            "base_url": "http://image.tmdb.org/t/p/", "secure_base_url": "https://img.example/t/p/",
            "poster_sizes": ["w185", "w500", "original"], "backdrop_sizes": ["w780", "w1280", "original"],
            "still_sizes": ["w185", "w300", "original"]}}),
    )
    .mount(&server)
    .await;
    get("/authentication", json!({"success": true}))
        .mount(&server)
        .await;
    get(
        "/search/tv",
        json!({"results": [{"id": 7001, "name": "Night Ferry", "original_name": "Night Ferry",
               "overview": "About Night Ferry.", "first_air_date": "2017-01-05", "poster_path": "/p7001.jpg",
               "vote_average": 8.0, "vote_count": 1000, "popularity": 50.0, "adult": false}]}),
    )
    .mount(&server)
    .await;
    get(
        "/tv/7001",
        json!({"id": 7001, "name": "Night Ferry", "original_name": "Night Ferry",
               "overview": "The story of Night Ferry.", "first_air_date": "2017-01-05", "status": "Ended",
               "number_of_seasons": 2, "number_of_episodes": 3, "genres": [{"id": 18, "name": "Drama"}],
               "vote_average": 8.3, "vote_count": 10000, "popularity": 71.2,
               "poster_path": "/p7001.jpg", "backdrop_path": "/b7001.jpg",
               "seasons": [
                   {"id": 1, "season_number": 1, "name": "Season 1", "episode_count": 2, "air_date": "2017-01-05", "poster_path": "/ferry-s1.jpg"},
                   {"id": 2, "season_number": 2, "name": "Season 2", "episode_count": 1, "air_date": "2018-06-01", "poster_path": "/ferry-s2.jpg"}],
               "external_ids": {"imdb_id": "tt0000007"}}),
    )
    .mount(&server)
    .await;
    let season = |n: i64,
                  name: &str,
                  overview: &str,
                  air: &str,
                  vote: f64,
                  poster: &str,
                  count: i64| {
        json!({"id": n, "season_number": n, "name": name, "overview": overview, "air_date": air,
               "vote_average": vote, "poster_path": poster,
               "episodes": (1..=count).map(|e| json!({
                   "episode_number": e, "season_number": n, "name": format!("{name} / {e}"),
                   "overview": "An episode.", "air_date": air, "runtime": 45, "vote_average": 7.5, "vote_count": 12})).collect::<Vec<_>>()})
    };
    get(
        "/tv/7001/season/1",
        season(
            1,
            "Season 1",
            "Where the ferry line begins.",
            "2017-01-05",
            8.4,
            "/ferry-s1.jpg",
            2,
        ),
    )
    .mount(&server)
    .await;
    get(
        "/tv/7001/season/2",
        season(
            2,
            "The Long Winter",
            "The ice comes early.",
            "2018-06-01",
            7.1,
            "/ferry-s2.jpg",
            1,
        ),
    )
    .mount(&server)
    .await;
    server
}

#[tokio::test]
async fn the_season_commands_work_through_the_command_table_and_leave_the_series_alone() {
    let server = tmdb_with_a_two_season_show().await;
    let rig = Rig::running(ProviderEndpoints {
        tmdb_api: server.uri(),
        tmdb_image_base: Some(format!("{}/img", server.uri())),
        anilist_api: format!("{}/graphql", server.uri()),
    })
    .await;
    rig.call("credential_set", json!({"value": KEY})).await;
    rig.add(&[
        "Night Ferry,series/Season 1/Night.Ferry.S01E01.mkv",
        "Night Ferry,series/Season 1/Night.Ferry.S01E02.mkv",
        "Night Ferry,series/Season 2/Night.Ferry.S02E01.mkv",
    ]);
    rig.add_library().await;
    let id = rig.id_of("Night Ferry").await;

    // what the details page reads: every season with its own text, date, score and counters
    let details = rig.details(id).await;
    assert_eq!(details.provider, Some(Provider::Tmdb));
    assert_eq!(
        details.description.as_deref(),
        Some("The story of Night Ferry.")
    );
    assert_eq!(details.seasons.len(), 2);
    let (one, two) = (&details.seasons[0], &details.seasons[1]);
    assert_eq!(
        one.overview.as_deref(),
        Some("Where the ferry line begins.")
    );
    assert_eq!(two.overview.as_deref(), Some("The ice comes early."));
    assert_eq!(two.title.as_deref(), Some("The Long Winter"));
    assert_eq!((one.rating, two.rating), (Some(8.4), Some(7.1)));
    assert_eq!(
        (one.release_year, two.release_year),
        (Some(2017), Some(2018))
    );
    assert_eq!((one.stats.local, two.stats.local), (2, 1));
    assert_eq!((one.stats.metadata, two.stats.metadata), (Some(2), Some(1)));
    // and, in the JSON the interface receives, under the names it expects
    let wire: Value = rig.call("media_details", json!({"id": id})).await;
    let season = &wire["seasons"][1];
    assert_eq!(season["overview"], "The ice comes early.");
    assert_eq!(season["releaseYear"], 2018);
    assert_eq!(season["sourceType"], "provider");
    assert_eq!(season["provider"], "tmdb");
    assert_eq!(season["stats"]["local"], 1);
    assert!(season["extra"]["genres"].is_array());
    let episodes: Value = rig.call("media_episodes", json!({"id": id})).await;
    assert_eq!(episodes[2]["season"], 2);
    assert_eq!(
        episodes[2]["rating"], 7.5,
        "an episode carries its own score"
    );
    assert_eq!(episodes[2]["voteCount"], 12);

    // refresh one season: the series' own record is as it was
    let before = rig.details(id).await;
    let out: SeasonRefreshOutcome = rig
        .typed("season_refresh", json!({"mediaId": id, "season": 2}))
        .await;
    assert_eq!((out.season, out.updated), (2, true));
    let after = rig.details(id).await;
    assert_eq!(after.description, before.description);
    assert_eq!(after.card.poster, before.card.poster);
    assert_eq!(after.seasons[0], before.seasons[0]);
    assert_eq!(after.seasons[1].overview, before.seasons[1].overview);
    assert_eq!(
        (after.stats.local, after.stats.watched),
        (before.stats.local, before.stats.watched)
    );

    // refused politely, whatever the interface sends
    for (command, args) in [
        ("season_refresh", json!({"mediaId": id})),
        ("season_refresh", json!({"season": 2})),
        ("season_match_set", json!({"mediaId": id, "season": 2})),
        ("season_match_clear", json!({"season": 2})),
        (
            "season_match_candidates",
            json!({"mediaId": id, "season": "two"}),
        ),
        // season entries are an anime thing: a TMDB series lists its seasons itself
        (
            "season_match_set",
            json!({"mediaId": id, "season": 2, "externalId": "1"}),
        ),
        (
            "season_match_candidates",
            json!({"mediaId": id, "season": 2}),
        ),
    ] {
        let e = rig.refused(command, args.clone()).await;
        assert_eq!(e.code, "invalid_input", "{command} {args}: {}", e.message);
    }
    let e = rig
        .refused("season_refresh", json!({"mediaId": 4242, "season": 1}))
        .await;
    assert_eq!(e.code, "not_found", "{}", e.message);
    // taking back a choice that was never made is a harmless no-op
    assert_eq!(
        rig.call("season_match_clear", json!({"mediaId": id, "season": 2}))
            .await,
        Value::Null
    );
    // none of that changed anything
    assert_eq!(rig.details(id).await.seasons, after.seasons);
}

// ---------------------------------------------------------------------------
// Persistence across restarts (a real database file)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn settings_folders_and_the_onboarding_flag_survive_a_restart() {
    let data = tempfile::tempdir().unwrap();
    let lib = tempfile::tempdir().unwrap();
    tree(
        lib.path(),
        &["Breaking Bad,series/Season 01/Breaking.Bad.S01E01.mkv"],
    );
    age_files(lib.path(), 3600);
    let start = || async {
        Engine::start(config(data.path(), dead_endpoints()))
            .await
            .unwrap()
    };

    let first = start().await;
    let info: AppInfo =
        serde_json::from_value(first.dispatch("app_info", Value::Null).await.unwrap()).unwrap();
    assert!(!info.onboarded);
    assert!(info.db_path.ends_with("noir.db") || info.db_path.ends_with(".db"));
    first
        .dispatch(
            "settings_update",
            json!({"patch": {
                "sync": {"updateNewEpisodes": false, "refreshMetadata": true},
                "player": {"watchedThresholdPercent": 80},
                "appearance": {"theme": "amoled", "accent": "rose"}}}),
        )
        .await
        .unwrap();
    first
        .dispatch("onboarding_complete", Value::Null)
        .await
        .unwrap();
    let added = first
        .dispatch("root_add", json!({"path": lib.path()}))
        .await
        .unwrap();
    first
        .ctx
        .jobs
        .wait(added["jobId"].as_i64().unwrap(), WAIT)
        .await
        .unwrap();
    first
        .dispatch("credential_set", json!({"value": KEY}))
        .await
        .unwrap();
    first.shutdown().await;
    drop(first);

    // a new process: everything is where it was left
    let second = start().await;
    let settings = second.settings();
    assert!(!settings.sync.update_new_episodes);
    assert!(settings.sync.update_new_shows);
    assert!(settings.sync.refresh_metadata);
    assert_eq!(settings.player.watched_threshold_percent, 80);
    assert_eq!(
        (
            settings.appearance.theme.as_str(),
            settings.appearance.accent.as_str()
        ),
        ("amoled", "rose")
    );
    let info: AppInfo =
        serde_json::from_value(second.dispatch("app_info", Value::Null).await.unwrap()).unwrap();
    assert!(info.onboarded);
    assert_eq!(info.root_count, 1);
    assert!(info.tmdb_credentials.configured);
    let counts: LibraryCounts = serde_json::from_value(
        second
            .dispatch("library_counts", Value::Null)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(counts.all, 1);
    // the credential lives in its own file, not in the database or the settings
    let db_bytes = std::fs::read(second.paths().db_path()).unwrap();
    assert!(!db_bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes()));
    second.shutdown().await;
}

#[tokio::test]
async fn the_onboarding_flag_is_remembered_without_a_folder() {
    let data = tempfile::tempdir().unwrap();
    let first = Engine::start(config(data.path(), dead_endpoints()))
        .await
        .unwrap();
    first
        .dispatch("onboarding_complete", Value::Null)
        .await
        .unwrap();
    first.shutdown().await;
    let second = Engine::start(config(data.path(), dead_endpoints()))
        .await
        .unwrap();
    let info: AppInfo =
        serde_json::from_value(second.dispatch("app_info", Value::Null).await.unwrap()).unwrap();
    assert!(
        info.onboarded && info.root_count == 0,
        "the user chose to continue without a folder"
    );
    second.shutdown().await;
}

#[tokio::test]
async fn the_folder_chooser_lists_what_a_user_can_pick() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.lib.path().join("Movies/.hidden")).unwrap();
    std::fs::create_dir_all(rig.lib.path().join("Series")).unwrap();
    std::fs::write(rig.lib.path().join("loose-file.txt"), b"x").unwrap();
    let plain: DirListing = rig
        .typed("fs_list_dir", json!({"path": rig.lib_path()}))
        .await;
    assert_eq!(
        plain
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["Movies", "Series"],
        "files are not offered and hidden folders stay hidden"
    );
    let inner: DirListing = rig
        .typed(
            "fs_list_dir",
            json!({"path": format!("{}/Movies", rig.lib_path()), "showHidden": true}),
        )
        .await;
    assert_eq!(inner.entries.len(), 1);
    assert_eq!(inner.entries[0].name, ".hidden");
    assert_eq!(inner.parent.as_deref(), Some(rig.lib_path().as_str()));
    // no path = a sensible starting point
    let start: DirListing = rig.typed("fs_list_dir", json!({})).await;
    assert!(!start.path.is_empty() && !start.shortcuts.is_empty());
}

// ---------------------------------------------------------------------------
// Missing Media Manager
// ---------------------------------------------------------------------------

/// Every file below `dir` with its bytes, sorted: what "the disk did not change" is compared with.
fn disk_listing(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    fn walk(dir: &Path, all: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(&p, all);
            } else {
                all.push((p.clone(), std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut all = Vec::new();
    walk(dir, &mut all);
    all.sort();
    all
}

#[tokio::test]
async fn the_missing_media_manager_lists_removes_for_good_and_never_touches_the_disk() {
    let rig = Rig::new().await;
    rig.add(SHOWS);
    rig.add_library().await;
    let naruto = rig.id_of("Naruto").await;
    let your_name = rig.id_of("Your Name").await;
    let bb = rig.id_of("Breaking Bad").await;
    let dune = rig.id_of("Dune").await;

    // Naruto has history to lose (a watched episode, a favourite mark); Breaking Bad has its own, and stays
    let naruto_eps: Vec<EpisodeDto> = rig.typed("media_episodes", json!({"id": naruto})).await;
    rig.call(
        "episode_watched",
        json!({"id": naruto_eps[0].id, "watched": true}),
    )
    .await;
    rig.call("media_favorite", json!({"id": naruto, "favorite": true}))
        .await;
    let bb_eps: Vec<EpisodeDto> = rig.typed("media_episodes", json!({"id": bb})).await;
    rig.call(
        "episode_watched",
        json!({"id": bb_eps[0].id, "watched": true}),
    )
    .await;
    rig.call("media_favorite", json!({"id": bb, "favorite": true}))
        .await;
    let none: Vec<MissingMediaItem> = rig.typed("missing_media_list", Value::Null).await;
    assert!(none.is_empty(), "nothing is missing yet");
    assert_eq!(rig.counts().await.all, 4);

    // two folders are deleted from the disk; everything else stays
    std::fs::remove_dir_all(rig.lib.path().join("Naruto,anime")).unwrap();
    std::fs::remove_dir_all(rig.lib.path().join("Your Name,anime-movie")).unwrap();
    let rescan = rig.call("scan_start", json!({})).await;
    rig.scan_finished(rescan["jobId"].as_i64().unwrap()).await;

    // they stay in the library, marked, until somebody decides
    assert_eq!(rig.counts().await.all, 4);
    let listed: Vec<MissingMediaItem> = rig.typed("missing_media_list", Value::Null).await;
    assert_eq!(
        listed
            .iter()
            .map(|m| (m.id, m.category))
            .collect::<Vec<_>>(),
        vec![(naruto, Category::Anime), (your_name, Category::AnimeMovie)]
    );
    assert_eq!(listed[0].title, "Naruto");
    assert_eq!(
        (listed[0].files_on_record, listed[0].watched_episodes),
        (3, 1)
    );
    assert!(listed[0].favorite && !listed[1].favorite);
    assert!(
        listed.iter().all(|m| m.library_folder_available),
        "the library folder is fine: the titles were deleted"
    );
    let badge = rig.library(json!({"categories": ["anime"]})).await;
    assert!(badge.items[0].missing_on_disk);

    // a request that names nothing is refused; a title that is not missing is not removed
    let refused = rig.refused("missing_media_purge", json!({"ids": []})).await;
    assert!(
        refused.message.contains("Nothing is selected"),
        "{refused:?}"
    );
    let before_disk = disk_listing(rig.lib.path());
    let stats_before = (rig.stats(dune).await, rig.stats(bb).await);
    let skipped: PurgeReport = rig
        .typed("missing_media_purge", json!({"ids": [dune]}))
        .await;
    assert_eq!(skipped.removed, 0);
    assert_eq!(skipped.skipped.len(), 1);
    assert_eq!(skipped.skipped[0].reason, PurgeSkipReason::NotMissing);
    assert_eq!(rig.counts().await.all, 4);

    // "Delete Selected"
    let mut events = rig.engine.subscribe();
    let report: PurgeReport = rig
        .typed("missing_media_purge", json!({"ids": [naruto, your_name]}))
        .await;
    assert_eq!(report.removed, 2);
    assert_eq!(report.removed_ids, vec![naruto, your_name]);
    assert!(report.skipped.is_empty());
    assert_eq!(report.episodes_removed, 4, "three of Naruto and the film");
    assert_eq!(report.files_forgotten, 4);
    assert_eq!(report.watch_records_removed, 1);

    // the screens are told, and the titles are gone from every list
    let announced = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(e) = events.recv().await {
                if let Event::LibraryChanged(c) = &*e {
                    if c.reason == "remove" {
                        break c.media_ids.clone();
                    }
                }
            }
        }
    })
    .await
    .expect("the removal is announced");
    assert_eq!(announced, vec![naruto, your_name]);
    let counts = rig.counts().await;
    assert_eq!(
        (
            counts.all,
            counts.anime,
            counts.anime_movies,
            counts.favorites
        ),
        (2, 0, 0, 1)
    );
    let all = rig.library(json!({})).await;
    assert_eq!(all.items.iter().map(|m| m.id).collect::<Vec<_>>().len(), 2);
    assert!(all
        .items
        .iter()
        .all(|m| m.id != naruto && m.id != your_name));
    assert!(rig
        .library(json!({"favoritesOnly": true}))
        .await
        .items
        .iter()
        .all(|m| m.id == bb));
    let hits: Vec<SearchHit> = rig.typed("search", json!({"text": "naruto"})).await;
    assert!(hits.is_empty());
    let gone = rig
        .engine
        .dispatch("media_details", json!({"id": naruto}))
        .await;
    assert!(gone.is_err(), "its details page no longer exists");
    let left: Vec<MissingMediaItem> = rig.typed("missing_media_list", Value::Null).await;
    assert!(left.is_empty());

    // what stays is exactly what it was, and so is the disk
    assert_eq!((rig.stats(dune).await, rig.stats(bb).await), stats_before);
    assert_eq!(
        disk_listing(rig.lib.path()),
        before_disk,
        "not one file on the disk changed"
    );

    // a rescan does not bring them back ...
    let rescan = rig.call("scan_start", json!({})).await;
    rig.scan_finished(rescan["jobId"].as_i64().unwrap()).await;
    assert_eq!(rig.counts().await.all, 2);

    // ... and a folder that returns later is a NEW title with none of the old history
    rig.add(&["Naruto,anime/[Group] Naruto - 001.mkv"]);
    let rescan = rig.call("scan_start", json!({})).await;
    rig.scan_finished(rescan["jobId"].as_i64().unwrap()).await;
    let back = rig.id_of("Naruto").await;
    assert_ne!(back, naruto, "a new item, not the old one revived");
    assert_eq!(
        rig.stats(back).await,
        (1, 0, 1),
        "no watched mark came back"
    );
    assert!(
        !rig.details(back).await.card.favorite,
        "the favourite mark did not come back"
    );
}
