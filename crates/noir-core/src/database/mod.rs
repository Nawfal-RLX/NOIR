//! SQLite persistence. All access is asynchronous (SQLx) so the UI thread is
//! never blocked by database work.

pub mod counters;
pub mod repo;

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::errors::Result;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("src/database/migrations");

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Opens (creating if necessary) the database file and applies migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(15))
            .pragma("temp_store", "MEMORY")
            .pragma("cache_size", "-16384");
        Self::connect(opts).await
    }

    /// In-memory database for unit tests. A single connection keeps the
    /// private in-memory database alive and consistent.
    pub async fn open_in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    async fn connect(opts: SqliteConnectOptions) -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(6)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Starts a write transaction.
    ///
    /// The transaction takes SQLite's write lock *immediately* (waiting up to the
    /// busy timeout). A plain `BEGIN` is deferred: a transaction that first reads
    /// and then writes fails at once with `SQLITE_BUSY_SNAPSHOT` when another
    /// writer committed in between, and the library has several concurrent writers
    /// (file watcher, scans, playback progress, metadata).
    pub async fn begin(&self) -> Result<Transaction<'static, Sqlite>> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    pub async fn close(&self) {
        // Fold the WAL back into the main file so the database is a single,
        // portable file after a clean shutdown.
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&self.pool)
            .await;
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrations_create_all_required_tables() {
        let db = Db::open_in_memory().await.unwrap();
        let names: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(db.pool())
                .await
                .unwrap();
        let names: Vec<String> = names.into_iter().map(|r| r.0).collect();
        for required in [
            "library_roots",
            "media_items",
            "seasons",
            "episodes",
            "file_entries",
            "watch_progress",
            "favorites",
            "metadata_cache",
            "artwork_cache",
            "app_settings",
            "ignored_discoveries",
            "scan_jobs",
            "sync_jobs",
        ] {
            assert!(
                names.iter().any(|n| n == required),
                "missing table {required}: {names:?}"
            );
        }
    }

    #[tokio::test]
    async fn migrations_are_idempotent_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noir.db");
        let db = Db::open(&path).await.unwrap();
        sqlx::query("INSERT INTO app_settings(key, value, updated_at) VALUES ('k', 'v', 1)")
            .execute(db.pool())
            .await
            .unwrap();
        db.close().await;
        let db = Db::open(&path).await.unwrap();
        let (v,): (String,) = sqlx::query_as("SELECT value FROM app_settings WHERE key = 'k'")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(v, "v");
    }

    /// Several tasks doing read-modify-write transactions at the same time must
    /// all succeed and none of the updates may be lost.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_read_modify_write_transactions_never_fail_or_lose_updates() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("noir.db")).await.unwrap();
        sqlx::query("INSERT INTO app_settings(key, value, updated_at) VALUES ('counter', '0', 0)")
            .execute(db.pool())
            .await
            .unwrap();
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let db = db.clone();
            tasks.push(tokio::spawn(async move {
                for _ in 0..25 {
                    let mut tx = db.begin().await.expect("begin");
                    let (v,): (String,) =
                        sqlx::query_as("SELECT value FROM app_settings WHERE key = 'counter'")
                            .fetch_one(&mut *tx)
                            .await
                            .expect("read");
                    let next = v.parse::<i64>().unwrap() + 1;
                    tokio::task::yield_now().await;
                    sqlx::query("UPDATE app_settings SET value = ? WHERE key = 'counter'")
                        .bind(next.to_string())
                        .execute(&mut *tx)
                        .await
                        .expect("write");
                    tx.commit().await.expect("commit");
                }
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        let (v,): (String,) =
            sqlx::query_as("SELECT value FROM app_settings WHERE key = 'counter'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(v, "200");
    }

    /// The columns the first schema had, as the migration test reads them back.
    type OldSeasonColumns = (
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
    );
    /// The columns the season migration added.
    type NewSeasonColumns = (
        i64,
        Option<i64>,
        Option<String>,
        Option<f64>,
        String,
        String,
        Option<i64>,
    );

    /// A library made with the release before seasons had records of their own is opened by this one:
    /// everything it holds is still there, and the new columns start out empty or backfilled.
    #[tokio::test]
    async fn the_season_migration_keeps_everything_an_older_database_holds() {
        use sqlx::migrate::Migrator;
        use std::borrow::Cow;

        let opts = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        // the database exactly as the first schema left it
        let first = Migrator {
            migrations: Cow::Owned(
                MIGRATOR
                    .migrations
                    .iter()
                    .filter(|m| m.version <= 1)
                    .cloned()
                    .collect(),
            ),
            ..Migrator::DEFAULT
        };
        first.run(&pool).await.unwrap();
        let has = |table: &'static str, column: &'static str| {
            let pool = pool.clone();
            async move {
                let cols: Vec<(String,)> =
                    sqlx::query_as(&format!("SELECT name FROM pragma_table_info('{table}')"))
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                cols.iter().any(|c| c.0 == column)
            }
        };
        assert!(
            !has("seasons", "backdrop_cache_key").await,
            "the old schema"
        );

        for sql in [
            "INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)",
            "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, title, normalized_title, poster_cache_key, created_at, updated_at)
             VALUES (1, '/lib/Show', 'Show,series', 'series', 'Show', 'Show', 'show', 'show-poster', 1, 1)",
            "INSERT INTO artwork_cache(cache_key, provider, kind, variant, remote, status, created_at)
             VALUES ('s1-poster', 'tmdb', 'poster', 'w500', 'https://img/s1.jpg', 'ready', 1)",
            // a season with a poster and a provider date, one the provider never described
            "INSERT INTO seasons(media_item_id, season_number, title, overview, air_date, poster_cache_key, metadata_episode_count, external_id, source, created_at, updated_at)
             VALUES (1, 1, 'Season 1', 'The first one.', '2017-01-05', 's1-poster', 3, '1001', 'tmdb', 10, 20)",
            "INSERT INTO seasons(media_item_id, season_number, created_at, updated_at) VALUES (1, 2, 10, 20)",
            "INSERT INTO episodes(media_item_id, season_number, episode_number, title, air_date, created_at, updated_at)
             VALUES (1, 1, 1, 'Pilot', '2017-01-05', 1, 1), (1, 2, 1, 'Return', NULL, 1, 1)",
            "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, play_count, updated_at)
             VALUES (1, 1, 1300, 1, 2, 5), (2, 1, 40, 0, 1, 6)",
            "INSERT INTO favorites(media_item_id, added_at) VALUES (1, 7)",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }

        // the upgrade, the way every start of the application does it
        MIGRATOR.run(&pool).await.unwrap();
        assert!(has("seasons", "backdrop_cache_key").await);
        assert!(has("episodes", "rating").await);

        let seasons: Vec<OldSeasonColumns> =
            sqlx::query_as(
                "SELECT season_number, title, overview, air_date, poster_cache_key, metadata_episode_count, external_id, source
                   FROM seasons ORDER BY season_number",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(
            seasons,
            vec![
                (
                    1,
                    Some("Season 1".into()),
                    Some("The first one.".into()),
                    Some("2017-01-05".into()),
                    Some("s1-poster".into()),
                    Some(3),
                    Some("1001".into()),
                    Some("tmdb".into())
                ),
                (2, None, None, None, None, None, None, None),
            ],
            "every value the old season rows held is still there"
        );
        // the new columns: the year of a date that exists is backfilled, nothing is invented
        let new: Vec<NewSeasonColumns> =
            sqlx::query_as(
                "SELECT season_number, release_year, backdrop_cache_key, rating, extra, source_type, metadata_updated_at
                   FROM seasons ORDER BY season_number",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(
            new,
            vec![
                (
                    1,
                    Some(2017),
                    None,
                    None,
                    "{}".into(),
                    "provider".into(),
                    Some(20)
                ),
                (2, None, None, None, "{}".into(), "provider".into(), None),
            ]
        );
        let kept: (i64, i64, i64, i64, f64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM episodes), (SELECT COUNT(*) FROM watch_progress WHERE watched = 1),
                    (SELECT COUNT(*) FROM favorites), (SELECT play_count FROM watch_progress WHERE episode_id = 1),
                    (SELECT position_seconds FROM watch_progress WHERE episode_id = 2),
                    (SELECT COUNT(*) FROM artwork_cache WHERE cache_key = 's1-poster' AND status = 'ready')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            kept,
            (2, 1, 1, 2, 40.0, 1),
            "episodes, watch history, favorites and artwork are untouched"
        );
        let (poster,): (Option<String>,) =
            sqlx::query_as("SELECT poster_cache_key FROM media_items WHERE id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            poster.as_deref(),
            Some("show-poster"),
            "the series' own record is untouched"
        );

        // a second start applies nothing and changes nothing
        MIGRATOR.run(&pool).await.unwrap();
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM seasons")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 2);
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced() {
        let db = Db::open_in_memory().await.unwrap();
        let res = sqlx::query(
            "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, title, normalized_title, created_at, updated_at)
             VALUES (999, '/x', 'x', 'movie', 'x', 'x', 'x', 1, 1)",
        )
        .execute(db.pool())
        .await;
        assert!(res.is_err(), "insert with dangling root_id must fail");
    }
}
