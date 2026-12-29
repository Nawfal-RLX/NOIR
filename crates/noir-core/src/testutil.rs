//! Helpers shared by the unit tests of the service layer.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;

use crate::config::{SecretsStore, SettingsStore};
use crate::database::repo::roots::{self, RootRow};
use crate::database::{counters, Db};
use crate::metadata::http::HttpConfig;
use crate::metadata::{HttpTuning, MetadataDeps, MetadataService, ProviderEndpoints};
use crate::models::Category;
use crate::services::events::EventBus;
use crate::services::importer::Importer;
use crate::util::{normalize_title, now_secs};

/// An in-memory database with one library root (`/lib`, id 1).
pub async fn db() -> Db {
    let db = Db::open_in_memory().await.unwrap();
    sqlx::query("INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)")
        .execute(db.pool())
        .await
        .unwrap();
    db
}

pub async fn media(db: &Db, folder_title: &str, year: Option<i64>, category: Category) -> i64 {
    let now = now_secs();
    let folder_name = format!("{folder_title},{}", category.as_str());
    let id = sqlx::query(
        "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, folder_year, title, normalized_title, created_at, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?4, ?6, ?7, ?7)",
    )
    .bind(format!("/lib/{folder_name}"))
    .bind(&folder_name)
    .bind(category.as_str())
    .bind(folder_title)
    .bind(year)
    .bind(normalize_title(folder_title))
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap()
    .last_insert_rowid();
    // the importer always builds the search blob; so do the tests
    let mut conn = db.pool().acquire().await.unwrap();
    crate::database::repo::media::rebuild_search_text(&mut conn, id)
        .await
        .unwrap();
    id
}

/// A logical episode with one present file; optionally watched.
pub async fn episode(db: &Db, media: i64, season: i64, number: i64, watched: bool) -> i64 {
    let now = now_secs();
    let id = sqlx::query(
        "INSERT INTO episodes(media_item_id, season_number, episode_number, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(media)
    .bind(season)
    .bind(number)
    .bind(now)
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap()
    .last_insert_rowid();
    file_for(db, media, id, season, number, 100).await;
    if watched {
        sqlx::query(
            "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, duration_seconds, watched, completed_at, last_watched_at, play_count, updated_at)
             VALUES (?, ?, 0, 1200, 1, ?, ?, 1, ?)",
        )
        .bind(id)
        .bind(media)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(db.pool())
        .await
        .unwrap();
    }
    recompute(db, media).await;
    id
}

/// A provider-only episode (no file on disk).
pub async fn provider_episode(db: &Db, media: i64, season: i64, number: i64, title: &str) -> i64 {
    let now = now_secs();
    sqlx::query(
        "INSERT INTO episodes(media_item_id, season_number, episode_number, title, title_norm, metadata_source, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 'tmdb', ?, ?)",
    )
    .bind(media)
    .bind(season)
    .bind(number)
    .bind(title)
    .bind(normalize_title(title))
    .bind(now)
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap()
    .last_insert_rowid()
}

pub async fn file_for(db: &Db, media: i64, episode_id: i64, season: i64, number: i64, size: i64) {
    sqlx::query(
        "INSERT INTO file_entries(media_item_id, path, rel_path, file_name, size, mtime_ms, episode_id, parsed_season, parsed_episode, first_seen_at, last_seen_at)
         VALUES (?1, ?2, ?3, ?3, ?7, 1, ?4, ?5, ?6, ?8, ?8)",
    )
    .bind(media)
    .bind(format!("/lib/{media}/S{season:02}E{number:02}-{size}.mkv"))
    .bind(format!("S{season:02}E{number:02}-{size}.mkv"))
    .bind(episode_id)
    .bind(season)
    .bind(number)
    .bind(size)
    .bind(now_secs())
    .execute(db.pool())
    .await
    .unwrap();
}

pub async fn recompute(db: &Db, media: i64) {
    let mut conn = db.pool().acquire().await.unwrap();
    counters::recompute_media(&mut conn, media).await.unwrap();
}

/// `root` plus a relative path written with `/`, joined one part at a time so that it ends up with the
/// platform's own separator. (`root.join("a/b")` leaves a `/` in the middle of a Windows path, which
/// opens the same file but is a different *string* from the path the scanner reports for it, and some
/// tests compare strings.)
pub fn join_rel(root: &Path, rel: &str) -> std::path::PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
}

/// Creates `files` (relative paths, parents included) below `root` with a few bytes each.
pub fn tree(root: &Path, files: &[&str]) {
    for f in files {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"0123456789abcdef0123456789abcdef").unwrap();
    }
}

/// A handle on a folder that is good enough to change its times. Unix opens a directory like a
/// file; Windows refuses that (access denied) unless the open asks for backup semantics, and
/// changing a time needs the write-attributes right.
fn open_dir_for_times(dir: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(dir)
    }
}

/// Sets the modification time of every file and folder below `root` that is newer than
/// `secs` seconds ago to exactly that, so they count as complete (not "still being copied").
pub fn age_files(root: &Path, secs: u64) {
    use std::time::{Duration, SystemTime};
    fn walk(dir: &Path, when: SystemTime) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, when);
            } else if std::fs::metadata(&path).unwrap().modified().unwrap() > when {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(when)
                    .unwrap();
            }
        }
        if std::fs::metadata(dir).unwrap().modified().unwrap() > when {
            open_dir_for_times(dir).unwrap().set_modified(when).unwrap();
        }
    }
    walk(root, SystemTime::now() - Duration::from_secs(secs));
}

// ---------------------------------------------------------------------------
// A fully wired set of services over a temporary library
// ---------------------------------------------------------------------------

fn fast(mut cfg: HttpConfig) -> HttpConfig {
    cfg.requests_per_second = 0.0;
    cfg.base_backoff = Duration::from_millis(1);
    cfg.max_backoff = Duration::from_millis(4);
    cfg.max_retry_after = Duration::from_secs(1);
    cfg.timeout = Duration::from_secs(5);
    cfg.connect_timeout = Duration::from_secs(2);
    cfg
}

pub fn fast_http() -> HttpTuning {
    HttpTuning {
        tmdb: fast(HttpConfig::tmdb()),
        anilist: fast(HttpConfig::anilist()),
        images: fast(HttpConfig::images(2)),
    }
}

/// Endpoints on a port nothing listens on: connections are refused at once.
pub fn dead_endpoints() -> ProviderEndpoints {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    ProviderEndpoints {
        tmdb_api: format!("http://127.0.0.1:{port}/3"),
        tmdb_image_base: None,
        anilist_api: format!("http://127.0.0.1:{port}/graphql"),
    }
}

pub struct Kit {
    /// The library root and the scratch folder live as long as the kit does.
    _lib: tempfile::TempDir,
    _scratch: tempfile::TempDir,
    pub db: Db,
    pub settings: Arc<SettingsStore>,
    pub secrets: Arc<SecretsStore>,
    pub events: EventBus,
    pub poke: Arc<Notify>,
    pub metadata: Arc<MetadataService>,
    pub importer: Importer,
    pub root: RootRow,
}

impl Kit {
    /// Providers are unreachable.
    pub async fn new() -> Self {
        Self::with_endpoints(dead_endpoints()).await
    }

    pub async fn with_endpoints(endpoints: ProviderEndpoints) -> Self {
        Self::with_endpoints_and_http(endpoints, fast_http()).await
    }

    /// As [`Kit::with_endpoints`], with the HTTP pacing and breaker settings of the caller.
    pub async fn with_endpoints_and_http(endpoints: ProviderEndpoints, http: HttpTuning) -> Self {
        let lib = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let root_path = crate::library::scanner::normalize_root(lib.path()).unwrap();
        let db = Db::open_in_memory().await.unwrap();
        let root_id = {
            let mut conn = db.pool().acquire().await.unwrap();
            roots::insert(&mut conn, root_path.to_str().unwrap(), None, 1)
                .await
                .unwrap()
        };
        let settings = Arc::new(SettingsStore::load(&db).await.unwrap());
        let secrets = Arc::new(SecretsStore::load(scratch.path().join("secrets.json")));
        // the developer's own environment must never leak into a test
        secrets.set_env_override(Some(None));
        let metadata = Arc::new(
            MetadataService::new(MetadataDeps {
                db: db.clone(),
                settings: settings.clone(),
                secrets: secrets.clone(),
                artwork_dir: scratch.path().join("art"),
                endpoints,
                http,
            })
            .unwrap(),
        );
        let events = EventBus::new();
        let poke = Arc::new(Notify::new());
        let importer = Importer::new(db.clone(), settings.clone(), events.clone(), poke.clone());
        let root = roots::get(db.pool(), root_id).await.unwrap().unwrap();
        Self {
            _lib: lib,
            _scratch: scratch,
            db,
            settings,
            secrets,
            events,
            poke,
            metadata,
            importer,
            root,
        }
    }

    pub fn path(&self) -> PathBuf {
        PathBuf::from(&self.root.path)
    }

    /// Creates files below the root and makes them look complete (not "still being copied").
    pub fn add(&self, files: &[&str]) {
        tree(&self.path(), files);
        age_files(&self.path(), 3600);
    }

    pub async fn patch(&self, patch: serde_json::Value) {
        self.settings.update(patch).await.unwrap();
    }

    pub async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }
}
