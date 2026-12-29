//! The engine: one object that owns every service and answers every command.
//!
//! The desktop shell and the headless dev server are thin adapters over it. They
//! hand a command name and a JSON object to [`Engine::dispatch`], send the answer
//! back, and forward [`Engine::subscribe`]d events to the UI. Because both go
//! through the same registry ([`COMMANDS`]), the browser-based UI tests exercise
//! exactly what the desktop application runs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, Notify};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::config::{AppPaths, CredentialStatus, SecretsStore, Settings, SettingsStore};
use crate::database::repo::{files, roots};
use crate::database::Db;
use crate::discord::{DiscordOptions, DiscordService, DiscordStatus};
use crate::errors::{NoirError, Result};
use crate::library::{discovery, organizer, purge, scanner};
use crate::logging;
use crate::metadata::artwork::ArtFile;
use crate::metadata::{
    Connectivity, CredentialTest, HttpTuning, MatchSummary, MetadataDeps, MetadataService,
    ProviderEndpoints, RefreshOutcome, SeasonRefreshOutcome,
};
use crate::models::*;
use crate::playback::{PlayerConfig, PlayerDiagnostics, PlayerService};
use crate::services::events::{Event, EventBus};
use crate::services::importer::{ImportResult, Importer, Policy, RootRun};
use crate::services::jobs::{JobTuning, Jobs};
use crate::services::sync::SyncService;
use crate::services::workers::{Context, WatcherSlot, WorkerTuning, Workers};
use crate::services::{diagnostics, query, watch};
use crate::util::now_secs;

const ONBOARDED_FLAG: &str = "onboarded";

pub struct EngineConfig {
    pub paths: AppPaths,
    /// Shown in "About" and in diagnostics.
    pub version: String,
    /// `None` = the public endpoints, unless the `NOIR_*_BASE` environment
    /// variables redirect them (see `metadata::endpoints`).
    pub endpoints: Option<ProviderEndpoints>,
    /// `None` = the production limits (tests substitute fast ones).
    pub http: Option<HttpTuning>,
    /// `false` leaves the background workers off (tests drive things by hand).
    pub start_workers: bool,
    pub workers: WorkerTuning,
    pub jobs: JobTuning,
    /// Read `<config dir>/.env` and `./.env` for `TMDB_ACCESS_TOKEN` and friends.
    pub load_dotenv: bool,
    /// `false` pretends the credential environment variables are unset (tests).
    pub use_environment: bool,
    /// Whether a video surface is attached (the desktop shell) or playback runs headless.
    pub player: PlayerConfig,
    /// Where Discord is looked for, if the person turns Rich Presence on. `None` (tests, headless runs)
    /// leaves the feature out altogether; the desktop shell passes `Some(DiscordOptions::system())`.
    /// Either way nothing is connected to until the settings say so (see `crate::discord`).
    pub discord: Option<DiscordOptions>,
}

impl EngineConfig {
    pub fn new(paths: AppPaths, version: impl Into<String>) -> Self {
        Self {
            paths,
            version: version.into(),
            endpoints: None,
            http: None,
            start_workers: true,
            workers: WorkerTuning::default(),
            jobs: JobTuning::default(),
            load_dotenv: true,
            use_environment: true,
            player: PlayerConfig::default(),
            discord: None,
        }
    }
}

pub struct Engine {
    ctx: Arc<Context>,
    paths: AppPaths,
    version: String,
    secrets: Arc<SecretsStore>,
    sync: Arc<SyncService>,
    player: Arc<PlayerService>,
    discord: Option<Arc<DiscordService>>,
    workers: Mutex<Option<Workers>>,
    stop: CancellationToken,
}

impl Engine {
    /// Opens (creating when needed) the database below `config.paths` and starts.
    pub async fn start(config: EngineConfig) -> Result<Arc<Self>> {
        config.paths.ensure_dirs()?;
        let db = Db::open(&config.paths.db_path()).await?;
        Self::start_with_db(config, db).await
    }

    /// Starts over an existing database (tests use an in-memory one).
    pub async fn start_with_db(config: EngineConfig, db: Db) -> Result<Arc<Self>> {
        if config.load_dotenv {
            load_dotenv(&config.paths);
        }
        let settings = Arc::new(SettingsStore::load(&db).await?);
        let secrets = Arc::new(SecretsStore::load(config.paths.secrets_path()));
        if !config.use_environment {
            secrets.set_env_override(Some(None));
        }
        let events = EventBus::new();
        let poke = Arc::new(Notify::new());
        let st = settings.get();
        let http = config.http.unwrap_or_else(|| {
            HttpTuning::production(usize::from(st.performance.image_concurrency))
        });
        let metadata = Arc::new(MetadataService::new(MetadataDeps {
            db: db.clone(),
            settings: settings.clone(),
            secrets: secrets.clone(),
            artwork_dir: config.paths.artwork_dir(),
            endpoints: config.endpoints.unwrap_or_else(ProviderEndpoints::from_env),
            http,
        })?);
        let importer = Importer::new(db.clone(), settings.clone(), events.clone(), poke.clone());
        let jobs = Jobs::new(
            db.clone(),
            settings.clone(),
            events.clone(),
            importer.clone(),
            metadata.clone(),
            config.jobs,
        );
        let sync = SyncService::new(
            db.clone(),
            settings.clone(),
            events.clone(),
            jobs.clone(),
            importer.clone(),
            metadata.clone(),
        );
        let mut player_config = config.player;
        if player_config.capture_dir.is_none() {
            player_config.capture_dir = Some(config.paths.captures_dir());
        }
        let player =
            PlayerService::new(db.clone(), settings.clone(), events.clone(), player_config);
        // whatever was running when the application last stopped did not finish
        jobs.recover().await?;
        logging::set_level(&st.logging.level);

        let ctx = Arc::new(Context {
            db,
            settings,
            events,
            poke,
            roots_changed: Arc::new(Notify::new()),
            metadata,
            importer,
            jobs,
            watcher: WatcherSlot::default(),
        });
        let stop = CancellationToken::new();
        // looks at nothing until the settings say yes (and the person has consented)
        let discord = config.discord.map(|options| {
            DiscordService::start(options, ctx.settings.subscribe(), ctx.events.clone(), &stop)
        });
        let engine = Arc::new(Self {
            ctx: ctx.clone(),
            paths: config.paths,
            version: config.version,
            secrets,
            sync,
            player,
            discord,
            workers: Mutex::new(None),
            stop,
        });
        engine.forward_settings();
        if config.start_workers {
            *engine.workers.lock().unwrap() = Some(Workers::start(ctx, config.workers));
        }
        info!(version = %engine.version, "NOIR engine started");
        Ok(engine)
    }

    /// Settings changes reach every window as an event, and the log level follows.
    fn forward_settings(&self) {
        let mut rx = self.ctx.settings.subscribe();
        let events = self.ctx.events.clone();
        let stop = self.stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let s = rx.borrow_and_update().clone();
                        logging::set_level(&s.logging.level);
                        events.emit(Event::SettingsChanged(Box::new(s)));
                    }
                }
            }
        });
    }

    /// Stops the workers, lets running jobs wind down and closes the database.
    pub async fn shutdown(&self) {
        info!("NOIR engine stopping");
        // first, so that the profile is cleared even if something below is slow
        if let Some(discord) = &self.discord {
            discord.shutdown().await;
        }
        // the last position is saved while the database is still open
        self.player.shutdown().await;
        self.stop.cancel();
        self.ctx.jobs.cancel_all();
        self.sync.cancel();
        let workers = self.workers.lock().unwrap().take();
        if let Some(w) = workers {
            w.shutdown().await;
        }
        let started = std::time::Instant::now();
        while (self.ctx.jobs.is_running() || self.sync.is_running())
            && started.elapsed() < Duration::from_secs(5)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.ctx.db.close().await;
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Event>> {
        self.ctx.events.subscribe()
    }

    pub fn events(&self) -> &EventBus {
        &self.ctx.events
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn db(&self) -> &Db {
        &self.ctx.db
    }

    /// The player, for the desktop shell's video surface.
    pub fn player(&self) -> &Arc<PlayerService> {
        &self.player
    }

    pub fn settings(&self) -> Settings {
        self.ctx.settings.get()
    }

    /// The file behind an artwork cache key, downloading it first when it is not
    /// on disk yet and the provider can be reached.
    pub async fn artwork(&self, key: &str) -> Result<ArtFile> {
        self.ctx.metadata.artwork().ensure(key).await
    }

    // ===================================================================================
    // App
    // ===================================================================================

    pub async fn app_info(&self) -> Result<AppInfo> {
        let roots = roots::list(self.ctx.db.pool()).await?;
        let flag = SettingsStore::get_flag(&self.ctx.db, ONBOARDED_FLAG).await?;
        Ok(AppInfo {
            version: self.version.clone(),
            platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            data_dir: self.paths.data_dir.to_string_lossy().into_owned(),
            cache_dir: self.paths.cache_dir.to_string_lossy().into_owned(),
            config_dir: self.paths.config_dir.to_string_lossy().into_owned(),
            logs_dir: self.paths.logs_dir.to_string_lossy().into_owned(),
            db_path: self.paths.db_path().to_string_lossy().into_owned(),
            artwork_dir: self.paths.artwork_dir().to_string_lossy().into_owned(),
            onboarded: flag.as_deref() == Some("1") || !roots.is_empty(),
            root_count: roots.len() as u32,
            online: self.ctx.metadata.connectivity().online,
            pending_metadata: self.ctx.metadata.pending_count().await?,
            tmdb_credentials: self.secrets.status(),
            external_requests: external_requests(),
        })
    }

    pub async fn onboarding_complete(&self) -> Result<()> {
        SettingsStore::set_flag(&self.ctx.db, ONBOARDED_FLAG, "1").await
    }

    pub async fn logs_tail(&self, lines: Option<u32>) -> Result<Vec<String>> {
        let secret = self.secrets.tmdb_credential().map(|c| c.value);
        let dir = self.paths.logs_dir.clone();
        let n = lines.unwrap_or(200) as usize;
        tokio::task::spawn_blocking(move || logging::tail(&dir, n, secret.as_deref()))
            .await
            .map_err(|e| NoirError::other(e.to_string()))?
    }

    /// One level of the in-app folder chooser.
    pub async fn fs_list_dir(&self, path: Option<String>, show_hidden: bool) -> Result<DirListing> {
        tokio::task::spawn_blocking(move || list_dir(path, show_hidden))
            .await
            .map_err(|e| NoirError::other(e.to_string()))?
    }

    // ===================================================================================
    // Settings, credentials and connectivity
    // ===================================================================================

    pub fn settings_get(&self) -> Settings {
        self.ctx.settings.get()
    }

    pub async fn settings_update(&self, patch: Value) -> Result<Settings> {
        self.ctx.settings.update(patch).await
    }

    pub async fn settings_reset(&self) -> Result<Settings> {
        self.ctx.settings.reset().await
    }

    /// What the Discord connection is doing, for the Settings screen. (Changes arrive as `discord-status`.)
    pub fn discord_status(&self) -> DiscordStatus {
        self.discord
            .as_ref()
            .map(|d| d.status())
            .unwrap_or_default()
    }

    pub fn credential_status(&self) -> CredentialStatus {
        self.secrets.status()
    }

    /// Saves (or, with `None`, removes) the TMDB credential. The value goes to the
    /// credential file only - never to the database, the logs or the UI.
    pub async fn credential_set(&self, value: Option<String>) -> Result<CredentialStatus> {
        let value = value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        self.secrets.set_tmdb_credential(value.clone())?;
        if value.is_some() {
            // titles that were waiting for a credential get their turn now
            self.ctx.metadata.requeue_needs_credentials().await?;
            self.ctx.metadata.reset_connectivity();
            self.ctx.poke.notify_one();
        }
        Ok(self.secrets.status())
    }

    pub async fn credential_test(&self, value: Option<String>) -> Result<CredentialTest> {
        self.ctx.metadata.test_tmdb_credential(value).await
    }

    pub async fn anilist_test(&self) -> Result<ProbeResult> {
        Ok(match self.ctx.metadata.test_anilist().await {
            Ok(()) => ProbeResult {
                ok: true,
                message: "AniList answered.".into(),
            },
            Err(e) => ProbeResult {
                ok: false,
                message: e.to_string(),
            },
        })
    }

    pub fn connectivity_get(&self) -> Connectivity {
        self.ctx.metadata.connectivity()
    }

    /// "Retry connection": forgets that the providers were unreachable and looks again.
    pub async fn connectivity_retry(&self) -> Result<Connectivity> {
        self.ctx.metadata.reset_connectivity();
        let _ = self.ctx.metadata.test_anilist().await;
        self.ctx.poke.notify_one();
        Ok(self.ctx.metadata.connectivity())
    }

    // ===================================================================================
    // Library folders
    // ===================================================================================

    async fn root_dto(&self, row: roots::RootRow) -> Result<RootDto> {
        let available = dir_available(&row.path).await;
        Ok(RootDto {
            id: row.id,
            item_count: roots::item_count(self.ctx.db.pool(), row.id).await? as u32,
            path: row.path,
            label: row.label,
            enabled: row.enabled,
            available,
            last_scan_at: row.last_scan_finished_at,
            last_successful_scan_at: row.last_successful_scan_at,
        })
    }

    pub async fn roots_list(&self) -> Result<Vec<RootDto>> {
        let mut out = Vec::new();
        for row in roots::list(self.ctx.db.pool()).await? {
            out.push(self.root_dto(row).await?);
        }
        Ok(out)
    }

    /// Why `path` cannot become a library folder next to the existing ones.
    async fn overlap_problem(&self, path: &Path) -> Result<Option<String>> {
        for r in roots::list(self.ctx.db.pool()).await? {
            let existing = Path::new(&r.path);
            if existing == path {
                return Ok(Some("This folder is already in your library.".into()));
            }
            if path.starts_with(existing) {
                return Ok(Some(format!(
                    "This folder is inside {}, which is already in your library.",
                    r.path
                )));
            }
            if existing.starts_with(path) {
                return Ok(Some(format!(
                    "This folder contains {}, which is already in your library. Remove that one first.",
                    r.path
                )));
            }
        }
        Ok(None)
    }

    /// What a folder holds, so "Choose Your Media Folder" can say what NOIR will find.
    pub async fn folder_inspect(&self, path: String) -> Result<FolderPreview> {
        let mut out = FolderPreview {
            path: path.clone(),
            ..FolderPreview::default()
        };
        let canon = match scanner::normalize_root(Path::new(path.trim())) {
            Ok(c) if c.is_dir() => c,
            Ok(_) => {
                out.problem = Some("That is not a folder.".into());
                return Ok(out);
            }
            Err(_) => {
                out.problem = Some("That folder does not exist.".into());
                return Ok(out);
            }
        };
        out.path = canon.to_string_lossy().into_owned();
        out.exists = true;
        out.problem = self.overlap_problem(&canon).await?;
        let Some(scan) = self.ctx.importer.walk(&canon, &RootRun::default()).await? else {
            out.problem.get_or_insert_with(|| {
                "NOIR cannot read this folder. Check its permissions.".into()
            });
            return Ok(out);
        };
        out.readable = true;
        out.media_folders = scan.folders.len() as u32;
        for f in &scan.folders {
            out.videos += f.files.len() as u32;
            if f.files.is_empty() {
                out.empty_folders += 1;
            }
            match f.category() {
                Category::Anime => out.anime += 1,
                Category::AnimeMovie => out.anime_movies += 1,
                Category::Series => out.series += 1,
                Category::Movie => out.movies += 1,
            }
        }
        out.sample = scan
            .folders
            .iter()
            .take(12)
            .map(|f| PreviewItem {
                title: f.parsed.title.clone(),
                year: f.parsed.year,
                category: f.category(),
                files: f.files.len() as u32,
            })
            .collect();
        out.warnings = scan.warnings.into_iter().take(8).collect();
        if out.media_folders == 0 {
            out.hint = Some(
                "No folders named like \"Title,category\" were found. NOIR expects folders such as \
                 \"Dune (2021),movie\", \"Breaking Bad,series\", \"Naruto,anime\" or \"Your Name,anime-movie\"."
                    .into(),
            );
        }
        Ok(out)
    }

    /// Adds a library folder and starts importing it.
    pub async fn root_add(&self, path: String, label: Option<String>) -> Result<AddRootResult> {
        let canon = scanner::normalize_root(Path::new(path.trim()))
            .map_err(|_| NoirError::invalid("That folder does not exist."))?;
        if !canon.is_dir() {
            return Err(NoirError::invalid("That is not a folder."));
        }
        if std::fs::read_dir(&canon).is_err() {
            return Err(NoirError::invalid(
                "NOIR cannot read that folder. Check its permissions.",
            ));
        }
        if let Some(problem) = self.overlap_problem(&canon).await? {
            return Err(NoirError::Conflict(problem));
        }
        let label = label
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty());
        let id = {
            let mut conn = self.ctx.db.pool().acquire().await?;
            roots::insert(
                &mut conn,
                &canon.to_string_lossy(),
                label.as_deref(),
                now_secs(),
            )
            .await?
        };
        self.ctx.roots_changed.notify_one();
        // the first import brings in everything that is there
        let job_id = self
            .ctx
            .jobs
            .start_scan(Some(id), Policy::Everything, "initial")
            .await?;
        let row = roots::get(self.ctx.db.pool(), id)
            .await?
            .ok_or_else(|| NoirError::not_found("library folder"))?;
        Ok(AddRootResult {
            root: self.root_dto(row).await?,
            job_id,
        })
    }

    pub async fn root_update(
        &self,
        id: i64,
        enabled: Option<bool>,
        label: Option<String>,
    ) -> Result<RootDto> {
        let current = roots::get(self.ctx.db.pool(), id)
            .await?
            .ok_or_else(|| NoirError::not_found("library folder"))?;
        {
            let mut conn = self.ctx.db.pool().acquire().await?;
            if let Some(label) = label {
                let label = label.trim();
                roots::set_label(&mut conn, id, (!label.is_empty()).then_some(label)).await?;
            }
            if let Some(enabled) = enabled {
                roots::set_enabled(&mut conn, id, enabled).await?;
            }
        }
        if let Some(enabled) = enabled {
            self.ctx.roots_changed.notify_one();
            if enabled && !current.enabled {
                // back on: see what changed while it was off
                let _ = self
                    .ctx
                    .jobs
                    .start_scan(Some(id), Policy::Automatic, "reconcile")
                    .await;
            }
        }
        let row = roots::get(self.ctx.db.pool(), id)
            .await?
            .ok_or_else(|| NoirError::not_found("library folder"))?;
        self.root_dto(row).await
    }

    /// Takes a folder out of NOIR. Files on disk are never touched; the titles of
    /// the folder (and their watch history) leave NOIR's library.
    pub async fn root_remove(&self, id: i64) -> Result<()> {
        if self.ctx.jobs.is_running() || self.sync.is_running() {
            return Err(NoirError::Conflict(
                "A scan is in progress. Let it finish or cancel it first.".into(),
            ));
        }
        if roots::get(self.ctx.db.pool(), id).await?.is_none() {
            return Err(NoirError::not_found("library folder"));
        }
        {
            let mut tx = self.ctx.db.begin().await?;
            roots::delete(&mut tx, id).await?;
            tx.commit().await?;
        }
        self.ctx.roots_changed.notify_one();
        self.ctx.events.library_changed(Vec::new(), "remove");
        self.ctx.importer.announce_pending().await;
        Ok(())
    }

    // ===================================================================================
    // Scans and synchronisation
    // ===================================================================================

    /// An explicit rescan: everything new on disk is imported.
    pub async fn scan_start(&self, root_id: Option<i64>) -> Result<JobStarted> {
        let job_id = self
            .ctx
            .jobs
            .start_scan(root_id, Policy::Everything, "rescan")
            .await?;
        Ok(JobStarted { job_id })
    }

    pub fn scan_cancel(&self, job_id: Option<i64>) -> bool {
        match job_id {
            Some(id) => self.ctx.jobs.cancel(id),
            None => {
                self.ctx.jobs.cancel_all();
                true
            }
        }
    }

    pub fn scan_status(&self) -> Vec<ScanProgress> {
        self.ctx.jobs.status()
    }

    pub async fn scan_history(&self, limit: Option<u32>) -> Result<Vec<Value>> {
        self.ctx.jobs.history(limit.unwrap_or(10)).await
    }

    pub async fn sync_start(&self, request: SyncRequest) -> Result<JobStarted> {
        let job_id = self.sync.start(request).await?;
        Ok(JobStarted { job_id })
    }

    pub async fn sync_status(&self) -> Result<Option<SyncProgress>> {
        self.sync.status().await
    }

    pub fn sync_cancel(&self) -> bool {
        self.sync.cancel()
    }

    pub async fn sync_history(&self, limit: Option<u32>) -> Result<Vec<SyncProgress>> {
        self.sync.history(limit.unwrap_or(10)).await
    }

    // ===================================================================================
    // Browsing the library
    // ===================================================================================

    pub async fn home(&self) -> Result<HomeData> {
        query::home(&self.ctx.db).await
    }

    /// Everything the person started and has not finished, most recent first: the whole list behind
    /// the "Continue watching" shelf of the home page.
    pub async fn continue_watching(&self, limit: Option<u32>) -> Result<Vec<ContinueItem>> {
        watch::continue_watching(&self.ctx.db, limit.unwrap_or(200).clamp(1, 500)).await
    }

    pub async fn discover(&self, force: bool) -> Result<DiscoverData> {
        self.ctx.metadata.discover(force).await
    }

    pub async fn library_list(&self, q: MediaQuery) -> Result<MediaPage> {
        query::list_media(&self.ctx.db, &q).await
    }

    pub async fn library_counts(&self) -> Result<LibraryCounts> {
        query::counts(&self.ctx.db).await
    }

    // ===================================================================================
    // Missing Media Manager
    // ===================================================================================

    /// The items marked "Files missing", with what removing them would take away.
    pub async fn missing_media_list(&self) -> Result<Vec<MissingMediaItem>> {
        purge::list_missing(&self.ctx.db).await
    }

    /// "Delete Selected": removes the chosen items that are still missing, completely and for good (see
    /// [`purge`]). Video files on the disk are never touched.
    pub async fn missing_media_purge(&self, ids: Vec<i64>) -> Result<PurgeReport> {
        // a scan or a synchronisation is writing the very rows that are about to go
        if self.ctx.jobs.is_running() || self.sync.is_running() {
            return Err(NoirError::Conflict(
                "A scan is in progress. Let it finish or cancel it first.".into(),
            ));
        }
        // the title that is playing is not removed from under the player
        let busy: std::collections::HashSet<i64> =
            self.player.snapshot().media_id.into_iter().collect();
        let report =
            purge::purge_missing(&self.ctx.db, &self.paths.artwork_dir(), &ids, &busy).await?;
        if !report.removed_ids.is_empty() {
            self.ctx
                .events
                .library_changed(report.removed_ids.clone(), "remove");
            self.ctx.importer.announce_pending().await;
        }
        Ok(report)
    }

    pub async fn search(&self, text: String, limit: Option<u32>) -> Result<Vec<SearchHit>> {
        query::search(&self.ctx.db, &text, limit.unwrap_or(24)).await
    }

    pub async fn media_details(&self, id: i64) -> Result<MediaDetails> {
        query::details(&self.ctx.db, id).await
    }

    pub async fn media_episodes(&self, id: i64) -> Result<Vec<EpisodeDto>> {
        query::episodes(&self.ctx.db, id).await
    }

    pub async fn media_unassigned(&self, id: i64) -> Result<Vec<UnassignedFile>> {
        query::unassigned_files(&self.ctx.db, id).await
    }

    // ===================================================================================
    // Watch state and manual corrections
    // ===================================================================================

    pub async fn media_favorite(&self, id: i64, favorite: bool) -> Result<()> {
        watch::set_favorite(&self.ctx.db, id, favorite).await?;
        self.ctx.events.library_changed(vec![id], "favorite");
        Ok(())
    }

    pub async fn media_watched(&self, id: i64, season: Option<i32>, watched: bool) -> Result<()> {
        watch::set_media_watched(&self.ctx.db, id, season, watched).await?;
        self.ctx.events.library_changed(vec![id], "watch");
        Ok(())
    }

    /// Development builds only (a release build compiles the body away): writes what is known about the
    /// title or season on screen to the log. See [`diagnostics`].
    pub async fn diagnostics_view(&self, id: i64, season: Option<i32>) -> Result<()> {
        diagnostics::log_view(&self.ctx.db, id, season).await
    }

    pub async fn episode_watched(&self, id: i64, watched: bool) -> Result<()> {
        let media_id = watch::set_episode_watched(&self.ctx.db, id, watched).await?;
        self.ctx.events.library_changed(vec![media_id], "watch");
        Ok(())
    }

    async fn media_of_file(&self, file_id: i64) -> Result<i64> {
        Ok(files::get(self.ctx.db.pool(), file_id)
            .await?
            .ok_or_else(|| NoirError::not_found("file"))?
            .media_item_id)
    }

    pub async fn file_assign(&self, file_id: i64, season: i64, episode: i64) -> Result<()> {
        let media_id = self.media_of_file(file_id).await?;
        organizer::assign_file(&self.ctx.db, file_id, season, episode).await?;
        self.ctx.events.library_changed(vec![media_id], "files");
        Ok(())
    }

    pub async fn file_extra(&self, file_id: i64, extra: bool) -> Result<()> {
        let media_id = self.media_of_file(file_id).await?;
        organizer::set_file_extra(&self.ctx.db, file_id, extra).await?;
        self.ctx.events.library_changed(vec![media_id], "files");
        Ok(())
    }

    pub async fn media_repair(&self, id: i64) -> Result<CountResult> {
        let count = organizer::repair_media(&self.ctx.db, id).await?;
        self.ctx.events.library_changed(vec![id], "files");
        Ok(CountResult { count })
    }

    // ===================================================================================
    // Metadata
    // ===================================================================================

    pub async fn match_candidates(
        &self,
        media_id: i64,
        query: Option<String>,
        provider: Option<Provider>,
    ) -> Result<CandidatesResponse> {
        self.ctx
            .metadata
            .candidates(media_id, query, provider)
            .await
    }

    pub async fn match_set(
        &self,
        media_id: i64,
        provider: Provider,
        external_id: String,
    ) -> Result<MatchSummary> {
        let summary = self
            .ctx
            .metadata
            .set_match(media_id, provider, &external_id)
            .await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        // the new artwork is fetched in the background
        self.ctx.poke.notify_one();
        Ok(summary)
    }

    pub async fn match_reset(&self, media_id: i64) -> Result<()> {
        self.ctx.metadata.reset_match(media_id).await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        self.ctx.poke.notify_one();
        Ok(())
    }

    /// An explicit refresh of one title. A provider that cannot be reached right
    /// now is reported as an error and the refresh is kept for later.
    pub async fn media_refresh(
        &self,
        media_id: i64,
        fields: Option<RefreshFields>,
    ) -> Result<RefreshOutcome> {
        let out = self
            .ctx
            .metadata
            .refresh(media_id, fields.unwrap_or_else(RefreshFields::all), true)
            .await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        self.ctx.poke.notify_one();
        Ok(out)
    }

    /// Asks the provider again about one season only: that season's record, its pictures and (TMDB)
    /// its episodes. The title, the other seasons, files and watch history are not touched.
    pub async fn season_refresh(&self, media_id: i64, season: i32) -> Result<SeasonRefreshOutcome> {
        let out = self.ctx.metadata.season_refresh(media_id, season).await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        // the season's new pictures are fetched in the background
        self.ctx.poke.notify_one();
        Ok(out)
    }

    /// A search for the AniList entry that is one season of an anime.
    pub async fn season_match_candidates(
        &self,
        media_id: i64,
        season: i32,
        query: Option<String>,
    ) -> Result<CandidatesResponse> {
        self.ctx
            .metadata
            .season_candidates(media_id, season, query)
            .await
    }

    /// The person's choice of the entry that is one season of an anime; kept until they take it back.
    pub async fn season_match_set(
        &self,
        media_id: i64,
        season: i32,
        external_id: String,
    ) -> Result<SeasonRefreshOutcome> {
        let out = self
            .ctx
            .metadata
            .season_match_set(media_id, season, &external_id)
            .await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        self.ctx.poke.notify_one();
        Ok(out)
    }

    /// Takes a hand-made season association back; the season is then looked up automatically.
    pub async fn season_match_clear(&self, media_id: i64, season: i32) -> Result<()> {
        self.ctx
            .metadata
            .season_match_clear(media_id, season)
            .await?;
        self.ctx.events.library_changed(vec![media_id], "metadata");
        self.ctx.poke.notify_one();
        Ok(())
    }

    pub async fn metadata_status(&self) -> Result<MetadataStatus> {
        let (needs_review,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM media_items
              WHERE missing_on_disk = 0
                AND metadata_state IN ('ambiguous', 'not_found', 'error', 'needs_credentials')",
        )
        .fetch_one(self.ctx.db.pool())
        .await?;
        Ok(MetadataStatus {
            pending: self.ctx.metadata.pending_count().await?,
            queued_refreshes: self.ctx.metadata.queued_refresh_count().await?,
            needs_review: needs_review as u32,
            online: self.ctx.metadata.connectivity().online,
        })
    }

    pub async fn cache_stats(&self) -> Result<CacheStats> {
        self.ctx.metadata.cache_stats().await
    }

    /// `artwork` | `metadata` | `all`. Cleared artwork comes back the next time it
    /// is looked at; cleared provider responses are simply fetched again when needed.
    pub async fn cache_clear(&self, kind: &str) -> Result<CacheStats> {
        match kind {
            "artwork" => {
                self.ctx.metadata.clear_artwork_cache().await?;
            }
            "metadata" => {
                self.ctx.metadata.clear_metadata_cache().await?;
            }
            "all" => {
                self.ctx.metadata.clear_artwork_cache().await?;
                self.ctx.metadata.clear_metadata_cache().await?;
            }
            other => {
                return Err(NoirError::invalid(format!(
                    "unknown cache \"{other}\" (use artwork, metadata or all)"
                )))
            }
        }
        self.ctx.metadata.cache_stats().await
    }

    /// "Retry failed pictures": the pictures that could not be fetched are fetched again in the
    /// next background round, however their own back-off stood.
    pub async fn artwork_retry(&self) -> Result<CacheStats> {
        self.ctx.metadata.retry_failed_artwork().await?;
        self.ctx.poke.notify_one();
        self.ctx.metadata.cache_stats().await
    }

    /// The interface could not draw a picture: asks the cache what it knows (and repairs a
    /// damaged file), so that the log can say why the picture is missing.
    pub async fn artwork_report(&self, key: &str) -> Result<ArtworkReport> {
        let report = self.ctx.metadata.artwork_report(key).await?;
        if report.verdict == "repaired" {
            self.ctx.poke.notify_one();
        }
        Ok(report)
    }

    // ===================================================================================
    // Playback
    // ===================================================================================

    pub async fn player_status(&self) -> Result<PlayerStatus> {
        Ok(self.player.status().await)
    }

    pub async fn player_open(
        &self,
        episode_id: i64,
        start_at: Option<f64>,
    ) -> Result<PlayerSnapshot> {
        self.player.open(episode_id, start_at).await
    }

    pub async fn player_command(&self, command: PlayerCommand) -> Result<PlayerSnapshot> {
        self.player.command(command).await
    }

    pub fn player_snapshot(&self) -> PlayerSnapshot {
        self.player.snapshot()
    }

    /// How well the picture is being drawn (see [`crate::playback::diagnostics`]).
    pub async fn player_diagnostics(
        &self,
        sample: Option<bool>,
        reset: bool,
    ) -> Result<PlayerDiagnostics> {
        Ok(self.player.diagnostics(sample, reset).await)
    }

    pub async fn player_stop(&self) -> Result<PlayerSnapshot> {
        self.player.stop().await
    }

    /// Pauses on the frame being shown and keeps a picture of it until `player_capture_finish`.
    pub async fn player_capture_frame(&self) -> Result<FrameCapture> {
        self.player.capture_frame().await
    }

    /// Saves the captured picture to `destination` (`None`: the person cancelled) and resumes the film.
    pub async fn player_capture_finish(
        &self,
        token: &str,
        destination: Option<&str>,
    ) -> Result<CaptureOutcome> {
        self.player.finish_capture(token, destination).await
    }

    /// The player page says how its picture is arriving (or why it is not): into the log, with the
    /// engine's own numbers beside it, so that "audio but no picture" can be traced from the log alone.
    pub async fn player_picture_report(&self, report: PictureReport) -> Result<()> {
        // the page is trusted with its own words, not with their length or what they contain
        let clean = |s: &str| -> String {
            s.chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect::<String>()
        };
        let phase = clean(&report.phase);
        let error = report.error.as_deref().map(clean);
        let engine = self.player.diagnostics(None, false).await.stream;
        match phase.as_str() {
            "failed" => warn!(
                phase = %phase,
                error = error.as_deref().unwrap_or(""),
                page_pictures = report.pictures,
                renderer = report.renderer.as_deref().map(clean).as_deref().unwrap_or(""),
                no_picture_seconds = report.no_picture_seconds,
                engine = ?engine,
                "the player page cannot get the picture"
            ),
            _ if report.no_picture_seconds > 0.0 && phase != "live" => warn!(
                phase = %phase,
                error = error.as_deref().unwrap_or(""),
                page_pictures = report.pictures,
                no_picture_seconds = report.no_picture_seconds,
                engine = ?engine,
                "the film is playing but the player page has no picture"
            ),
            // pictures arrive, but the page had to change how it paints them (or something else went wrong on the way)
            _ if error.is_some() => warn!(
                phase = %phase,
                error = error.as_deref().unwrap_or(""),
                width = report.width,
                height = report.height,
                renderer = report.renderer.as_deref().map(clean).as_deref().unwrap_or(""),
                page_pictures = report.pictures,
                "the player page's picture had a problem"
            ),
            _ => info!(
                phase = %phase,
                width = report.width,
                height = report.height,
                renderer = report.renderer.as_deref().map(clean).as_deref().unwrap_or(""),
                page_pictures = report.pictures,
                scale = report.scale,
                skipped = report.skipped,
                "the player page's picture"
            ),
        }
        Ok(())
    }

    // ===================================================================================
    // Discoveries
    // ===================================================================================

    pub async fn discoveries_list(&self, state: Option<String>) -> Result<Vec<DiscoveryDto>> {
        discovery::list(&self.ctx.db, Some(state.as_deref().unwrap_or("pending"))).await
    }

    /// The *Import* button. New episodes of a show get their details in the background.
    pub async fn discovery_import(&self, id: i64) -> Result<ImportResult> {
        let result = self.ctx.importer.import_discovery(id).await?;
        if let (false, true, Some(media_id)) =
            (result.created, result.episodes_added > 0, result.media_id)
        {
            if let Err(e) = self.ctx.metadata.queue_episode_details([media_id]).await {
                warn!(error = %e, "could not queue the details of the new episodes");
            }
            self.ctx.poke.notify_one();
        }
        Ok(result)
    }

    pub async fn discovery_ignore(&self, id: i64) -> Result<()> {
        discovery::ignore(&self.ctx.db, id).await?;
        self.ctx.importer.announce_pending().await;
        Ok(())
    }

    pub async fn discovery_import_all(&self) -> Result<BulkImportResult> {
        let mut out = BulkImportResult {
            imported: 0,
            failed: 0,
        };
        for d in discovery::list(&self.ctx.db, Some("pending")).await? {
            match self.discovery_import(d.id).await {
                Ok(_) => out.imported += 1,
                Err(e) => {
                    warn!(discovery = d.id, error = %e, "could not import");
                    out.failed += 1;
                }
            }
        }
        Ok(out)
    }

    pub async fn ignored_list(&self) -> Result<Vec<IgnoredDiscoveryDto>> {
        discovery::list_ignored(&self.ctx.db).await
    }

    /// Un-ignores one decision; the next look at the folders announces it again.
    pub async fn ignored_restore(&self, id: i64) -> Result<()> {
        discovery::unignore(&self.ctx.db, id).await?;
        let _ = self
            .ctx
            .jobs
            .start_scan(None, Policy::Automatic, "reconcile")
            .await;
        Ok(())
    }

    pub async fn ignored_reset(&self) -> Result<CountResult> {
        let count = discovery::reset_ignored(&self.ctx.db).await?;
        if count > 0 {
            let _ = self
                .ctx
                .jobs
                .start_scan(None, Policy::Automatic, "reconcile")
                .await;
        }
        Ok(CountResult { count })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `.env` files are a convenience for developers and power users: they may hold
/// `TMDB_ACCESS_TOKEN`. Their contents are never logged.
fn load_dotenv(paths: &AppPaths) {
    let _ = dotenvy::from_path(paths.config_dir.join(".env"));
    let _ = dotenvy::dotenv();
}

/// Whether a folder can be read right now. A drive that is not there (or a network
/// share that does not answer) must not make the UI wait.
async fn dir_available(path: &str) -> bool {
    let p = PathBuf::from(path);
    let probe = tokio::task::spawn_blocking(move || std::fs::read_dir(p).is_ok());
    matches!(
        tokio::time::timeout(Duration::from_secs(2), probe).await,
        Ok(Ok(true))
    )
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
}

fn shortcuts() -> Vec<Shortcut> {
    let mut out = vec![Shortcut {
        label: "Home".into(),
        path: home_dir().to_string_lossy().into_owned(),
    }];
    let mut add = |label: String, p: PathBuf| {
        if p.is_dir() {
            out.push(Shortcut {
                label,
                path: p.to_string_lossy().into_owned(),
            });
        }
    };
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        add(format!("{}:", letter as char), PathBuf::from(root));
    }
    #[cfg(not(windows))]
    {
        let user = std::env::var("USER").unwrap_or_default();
        add("Volumes".into(), PathBuf::from("/Volumes"));
        if !user.is_empty() {
            add(
                "External drives".into(),
                PathBuf::from(format!("/run/media/{user}")),
            );
            add(
                "External drives".into(),
                PathBuf::from(format!("/media/{user}")),
            );
        }
        add("Mounts".into(), PathBuf::from("/mnt"));
        add("Computer".into(), PathBuf::from("/"));
    }
    out
}

fn list_dir(path: Option<String>, show_hidden: bool) -> Result<DirListing> {
    let start = match path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => home_dir(),
    };
    let dir = scanner::normalize_root(&start).map_err(|_| NoirError::not_found("That folder"))?;
    if !dir.is_dir() {
        return Err(NoirError::invalid("That is not a folder."));
    }
    let read = std::fs::read_dir(&dir)
        .map_err(|e| NoirError::invalid(format!("That folder cannot be opened: {e}")))?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in read.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
            || (entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) && path.is_dir());
        if !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if entries.len() >= 2000 {
            truncated = true;
            break;
        }
        entries.push(DirEntryDto {
            readable: std::fs::read_dir(&path).is_ok(),
            path: path.to_string_lossy().into_owned(),
            name,
        });
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    Ok(DirListing {
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        path: dir.to_string_lossy().into_owned(),
        entries,
        shortcuts: shortcuts(),
        truncated,
    })
}

/// A plain-language list of everything NOIR ever sends to the outside.
fn external_requests() -> Vec<ExternalRequestInfo> {
    let defaults = ProviderEndpoints::default();
    let host = |url: &str| {
        url.split("://")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .unwrap_or(url)
            .to_string()
    };
    vec![
        ExternalRequestInfo {
            provider: "TMDB".into(),
            host: host(&defaults.tmdb_api),
            purpose: "Finds the right movie or series for a folder and fetches its description, rating, genres and episode titles.".into(),
            data_sent: "The title and year from the folder name. Your TMDB credential goes with each request: a v4 token in an Authorization header, a v3 key in the request address, as TMDB requires. Never file paths, file names or what you watch.".into(),
        },
        ExternalRequestInfo {
            provider: "AniList".into(),
            host: host(&defaults.anilist_api),
            purpose: "Finds the right anime for a folder and fetches its description, rating, genres and artwork.".into(),
            data_sent: "The anime title from the folder name. Never file paths, file names or what you watch.".into(),
        },
        ExternalRequestInfo {
            provider: "Artwork".into(),
            host: "image.tmdb.org, s4.anilist.co".into(),
            purpose: "Downloads posters, backdrops and episode stills once and keeps them on this computer.".into(),
            data_sent: "Only the address of the image.".into(),
        },
    ]
}

// ---------------------------------------------------------------------------
// The command registry
// ---------------------------------------------------------------------------

fn ok<T: Serialize>(result: Result<T>) -> Result<Value> {
    result.and_then(|v| Ok(serde_json::to_value(v)?))
}

fn done<T: Serialize>(value: T) -> Result<Value> {
    Ok(serde_json::to_value(value)?)
}

fn arg<T: DeserializeOwned>(args: Value) -> Result<T> {
    let args = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    serde_json::from_value(args).map_err(|e| NoirError::invalid(format!("invalid arguments: {e}")))
}

#[derive(Deserialize)]
struct IdArg {
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaIdArg {
    media_id: i64,
}

#[derive(Deserialize)]
struct PathArg {
    path: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LimitArg {
    limit: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LinesArg {
    lines: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ListDirArg {
    path: Option<String>,
    show_hidden: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ForceArg {
    force: bool,
}

#[derive(Deserialize)]
struct PatchArg {
    patch: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ValueArg {
    value: Option<String>,
}

#[derive(Deserialize)]
struct AddRootArg {
    path: String,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize)]
struct RootUpdateArg {
    id: i64,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RootIdArg {
    root_id: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct JobIdArg {
    job_id: Option<i64>,
}

#[derive(Deserialize)]
struct SyncArg {
    request: SyncRequest,
}

#[derive(Deserialize)]
struct QueryArg {
    query: MediaQuery,
}

#[derive(Deserialize)]
struct SearchArg {
    text: String,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct FavoriteArg {
    id: i64,
    favorite: bool,
}

#[derive(Deserialize)]
struct ViewArg {
    id: i64,
    #[serde(default)]
    season: Option<i32>,
}

#[derive(Deserialize)]
struct WatchedArg {
    id: i64,
    #[serde(default)]
    season: Option<i32>,
    watched: bool,
}

#[derive(Deserialize)]
struct EpisodeWatchedArg {
    id: i64,
    watched: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignArg {
    file_id: i64,
    season: i64,
    episode: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtraArg {
    file_id: i64,
    extra: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CandidatesArg {
    media_id: i64,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    provider: Option<Provider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MatchArg {
    media_id: i64,
    provider: Provider,
    external_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshArg {
    media_id: i64,
    #[serde(default)]
    fields: Option<RefreshFields>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeasonArg {
    media_id: i64,
    season: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeasonCandidatesArg {
    media_id: i64,
    season: i32,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeasonMatchArg {
    media_id: i64,
    season: i32,
    external_id: String,
}

#[derive(Deserialize)]
struct KindArg {
    kind: String,
}

#[derive(Deserialize)]
struct KeyArg {
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayerOpenArg {
    episode_id: i64,
    #[serde(default)]
    start_at: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DiagnosticsArg {
    sample: Option<bool>,
    reset: bool,
}

#[derive(Deserialize)]
struct PlayerCommandArg {
    command: PlayerCommand,
}

#[derive(Deserialize)]
struct IdsArg {
    ids: Vec<i64>,
}

#[derive(Deserialize)]
struct CaptureFinishArg {
    token: String,
    /// Where the person chose to save it; absent when the dialog was cancelled.
    #[serde(default)]
    destination: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StateArg {
    state: Option<String>,
}

/// Declares the commands once: the list the shells and the UI rely on
/// ([`COMMANDS`]) and the dispatcher that runs them cannot drift apart.
macro_rules! commands {
    ($( $name:literal => |$e:ident, $a:ident| $body:expr ),+ $(,)?) => {
        /// Every command [`Engine::dispatch`] understands.
        pub const COMMANDS: &[&str] = &[$($name),+];

        impl Engine {
            /// Runs one command. `args` is a JSON object (`null` for commands
            /// without arguments); the answer is JSON in the camelCase shapes of
            /// `models::dto`.
            ///
            /// Every command runs in its own heap-allocated future: the dispatcher's own
            /// future would otherwise be as large as the largest command's, and everything
            /// that waits for a command (a test on a 2 MiB stack, say) would carry that.
            pub async fn dispatch(self: &Arc<Self>, command: &str, args: Value) -> Result<Value> {
                match command {
                    $($name => {
                        let $e = self;
                        let $a = args;
                        Box::pin(async move { $body }).await
                    })+
                    other => Err(NoirError::UnknownCommand(other.to_string())),
                }
            }
        }
    };
}

commands! {
    // --- application
    "app_info" => |e, _a| ok(e.app_info().await),
    "onboarding_complete" => |e, _a| ok(e.onboarding_complete().await),
    "logs_tail" => |e, a| { let x: LinesArg = arg(a)?; ok(e.logs_tail(x.lines).await) },
    "fs_list_dir" => |e, a| { let x: ListDirArg = arg(a)?; ok(e.fs_list_dir(x.path, x.show_hidden).await) },
    "folder_inspect" => |e, a| { let x: PathArg = arg(a)?; ok(e.folder_inspect(x.path).await) },

    // --- settings, credentials, connectivity
    "settings_get" => |e, _a| done(e.settings_get()),
    "settings_update" => |e, a| { let x: PatchArg = arg(a)?; ok(e.settings_update(x.patch).await) },
    "settings_reset" => |e, _a| ok(e.settings_reset().await),
    "discord_status" => |e, _a| done(e.discord_status()),
    "credential_status" => |e, _a| done(e.credential_status()),
    "credential_set" => |e, a| { let x: ValueArg = arg(a)?; ok(e.credential_set(x.value).await) },
    "credential_test" => |e, a| { let x: ValueArg = arg(a)?; ok(e.credential_test(x.value).await) },
    "anilist_test" => |e, _a| ok(e.anilist_test().await),
    "connectivity_get" => |e, _a| done(e.connectivity_get()),
    "connectivity_retry" => |e, _a| ok(e.connectivity_retry().await),

    // --- library folders
    "roots_list" => |e, _a| ok(e.roots_list().await),
    "root_add" => |e, a| { let x: AddRootArg = arg(a)?; ok(e.root_add(x.path, x.label).await) },
    "root_update" => |e, a| { let x: RootUpdateArg = arg(a)?; ok(e.root_update(x.id, x.enabled, x.label).await) },
    "root_remove" => |e, a| { let x: IdArg = arg(a)?; ok(e.root_remove(x.id).await) },

    // --- scans and synchronisation
    "scan_start" => |e, a| { let x: RootIdArg = arg(a)?; ok(e.scan_start(x.root_id).await) },
    "scan_cancel" => |e, a| { let x: JobIdArg = arg(a)?; done(e.scan_cancel(x.job_id)) },
    "scan_status" => |e, _a| done(e.scan_status()),
    "scan_history" => |e, a| { let x: LimitArg = arg(a)?; ok(e.scan_history(x.limit).await) },
    "sync_start" => |e, a| { let x: SyncArg = arg(a)?; ok(e.sync_start(x.request).await) },
    "sync_status" => |e, _a| ok(e.sync_status().await),
    "sync_cancel" => |e, _a| done(e.sync_cancel()),
    "sync_history" => |e, a| { let x: LimitArg = arg(a)?; ok(e.sync_history(x.limit).await) },

    // --- browsing
    "home" => |e, _a| ok(e.home().await),
    "continue_watching" => |e, a| { let x: LimitArg = arg(a)?; ok(e.continue_watching(x.limit).await) },
    "discover" => |e, a| { let x: ForceArg = arg(a)?; ok(e.discover(x.force).await) },
    "library_list" => |e, a| { let x: QueryArg = arg(a)?; ok(e.library_list(x.query).await) },
    "library_counts" => |e, _a| ok(e.library_counts().await),
    "missing_media_list" => |e, _a| ok(e.missing_media_list().await),
    "missing_media_purge" => |e, a| { let x: IdsArg = arg(a)?; ok(e.missing_media_purge(x.ids).await) },
    "search" => |e, a| { let x: SearchArg = arg(a)?; ok(e.search(x.text, x.limit).await) },
    "media_details" => |e, a| { let x: IdArg = arg(a)?; ok(e.media_details(x.id).await) },
    "media_episodes" => |e, a| { let x: IdArg = arg(a)?; ok(e.media_episodes(x.id).await) },
    "media_unassigned" => |e, a| { let x: IdArg = arg(a)?; ok(e.media_unassigned(x.id).await) },

    // --- watch state and corrections
    "media_favorite" => |e, a| { let x: FavoriteArg = arg(a)?; ok(e.media_favorite(x.id, x.favorite).await) },
    "media_watched" => |e, a| { let x: WatchedArg = arg(a)?; ok(e.media_watched(x.id, x.season, x.watched).await) },
    "diagnostics_view" => |e, a| { let x: ViewArg = arg(a)?; ok(e.diagnostics_view(x.id, x.season).await) },
    "episode_watched" => |e, a| { let x: EpisodeWatchedArg = arg(a)?; ok(e.episode_watched(x.id, x.watched).await) },
    "file_assign" => |e, a| { let x: AssignArg = arg(a)?; ok(e.file_assign(x.file_id, x.season, x.episode).await) },
    "file_extra" => |e, a| { let x: ExtraArg = arg(a)?; ok(e.file_extra(x.file_id, x.extra).await) },
    "media_repair" => |e, a| { let x: IdArg = arg(a)?; ok(e.media_repair(x.id).await) },

    // --- metadata
    "match_candidates" => |e, a| { let x: CandidatesArg = arg(a)?; ok(e.match_candidates(x.media_id, x.query, x.provider).await) },
    "match_set" => |e, a| { let x: MatchArg = arg(a)?; ok(e.match_set(x.media_id, x.provider, x.external_id).await) },
    "match_reset" => |e, a| { let x: MediaIdArg = arg(a)?; ok(e.match_reset(x.media_id).await) },
    "media_refresh" => |e, a| { let x: RefreshArg = arg(a)?; ok(e.media_refresh(x.media_id, x.fields).await) },
    "season_refresh" => |e, a| { let x: SeasonArg = arg(a)?; ok(e.season_refresh(x.media_id, x.season).await) },
    "season_match_candidates" => |e, a| { let x: SeasonCandidatesArg = arg(a)?; ok(e.season_match_candidates(x.media_id, x.season, x.query).await) },
    "season_match_set" => |e, a| { let x: SeasonMatchArg = arg(a)?; ok(e.season_match_set(x.media_id, x.season, x.external_id).await) },
    "season_match_clear" => |e, a| { let x: SeasonArg = arg(a)?; ok(e.season_match_clear(x.media_id, x.season).await) },
    "metadata_status" => |e, _a| ok(e.metadata_status().await),
    "cache_stats" => |e, _a| ok(e.cache_stats().await),
    "cache_clear" => |e, a| { let x: KindArg = arg(a)?; ok(e.cache_clear(&x.kind).await) },
    "artwork_retry" => |e, _a| ok(e.artwork_retry().await),
    "artwork_report" => |e, a| { let x: KeyArg = arg(a)?; ok(e.artwork_report(&x.key).await) },

 // --- playback
    "player_status" => |e, _a| ok(e.player_status().await),
    "player_open" => |e, a| { let x: PlayerOpenArg = arg(a)?; ok(e.player_open(x.episode_id, x.start_at).await) },
    "player_command" => |e, a| { let x: PlayerCommandArg = arg(a)?; ok(e.player_command(x.command).await) },
    "player_snapshot" => |e, _a| done(e.player_snapshot()),
    "player_diagnostics" => |e, a| { let x: DiagnosticsArg = arg(a)?; ok(e.player_diagnostics(x.sample, x.reset).await) },
    "player_stop" => |e, _a| ok(e.player_stop().await),
    "player_capture_frame" => |e, _a| ok(e.player_capture_frame().await),
    "player_capture_finish" => |e, a| { let x: CaptureFinishArg = arg(a)?; ok(e.player_capture_finish(&x.token, x.destination.as_deref()).await) },
    "player_picture_report" => |e, a| { let x: PictureReport = arg(a)?; ok(e.player_picture_report(x).await) },

    // --- discoveries
    "discoveries_list" => |e, a| { let x: StateArg = arg(a)?; ok(e.discoveries_list(x.state).await) },
    "discovery_import" => |e, a| { let x: IdArg = arg(a)?; ok(e.discovery_import(x.id).await) },
    "discovery_ignore" => |e, a| { let x: IdArg = arg(a)?; ok(e.discovery_ignore(x.id).await) },
    "discovery_import_all" => |e, _a| ok(e.discovery_import_all().await),
    "ignored_list" => |e, _a| ok(e.ignored_list().await),
    "ignored_restore" => |e, a| { let x: IdArg = arg(a)?; ok(e.ignored_restore(x.id).await) },
    "ignored_reset" => |e, _a| ok(e.ignored_reset().await),
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
