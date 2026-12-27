use sqlx::{Executor, Sqlite, SqliteConnection};

use crate::errors::Result;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EpisodeRow {
    pub id: i64,
    pub media_item_id: i64,
    pub season_number: i64,
    pub episode_number: i64,
    pub title: Option<String>,
    pub title_norm: Option<String>,
    pub description: Option<String>,
    pub air_date: Option<String>,
    pub duration_seconds: Option<i64>,
    pub still_cache_key: Option<String>,
    pub metadata_source: Option<String>,
    pub new_since: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub const EPISODE_COLS: &str =
    "id, media_item_id, season_number, episode_number, title, title_norm, description, air_date, \
    duration_seconds, still_cache_key, metadata_source, new_since, created_at, updated_at";

pub async fn get<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    id: i64,
) -> Result<Option<EpisodeRow>> {
    Ok(sqlx::query_as::<_, EpisodeRow>(&format!(
        "SELECT {EPISODE_COLS} FROM episodes WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(ex)
    .await?)
}

pub async fn find_key<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    media_id: i64,
    season: i64,
    episode: i64,
) -> Result<Option<EpisodeRow>> {
    Ok(sqlx::query_as::<_, EpisodeRow>(&format!(
        "SELECT {EPISODE_COLS} FROM episodes WHERE media_item_id = ? AND season_number = ? AND episode_number = ?"
    ))
    .bind(media_id)
    .bind(season)
    .bind(episode)
    .fetch_optional(ex)
    .await?)
}

/// Returns the logical episode for `(season, episode)`, creating a bare row when
/// it does not exist yet. `new_since` is only applied to freshly created rows.
pub async fn ensure(
    conn: &mut SqliteConnection,
    media_id: i64,
    season: i64,
    episode: i64,
    now: i64,
    new_since: Option<i64>,
) -> Result<(i64, bool)> {
    if let Some(row) = find_key(&mut *conn, media_id, season, episode).await? {
        return Ok((row.id, false));
    }
    let res = sqlx::query(
        "INSERT INTO episodes(media_item_id, season_number, episode_number, new_since, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(media_id)
    .bind(season)
    .bind(episode)
    .bind(new_since)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok((res.last_insert_rowid(), true))
}

/// Removes logical episodes that carry no information at all: no file (present or
/// missing), no provider metadata and no watch history.
pub async fn prune_orphans(conn: &mut SqliteConnection, media_id: i64) -> Result<u64> {
    let res = sqlx::query(
        "DELETE FROM episodes WHERE media_item_id = ?
           AND metadata_source IS NULL AND title IS NULL
           AND NOT EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = episodes.id)
           AND NOT EXISTS (SELECT 1 FROM watch_progress wp WHERE wp.episode_id = episodes.id)",
    )
    .bind(media_id)
    .execute(&mut *conn)
    .await?;
    Ok(res.rows_affected())
}

/// Forgets what a provider said about this item's episodes - titles, summaries,
/// air dates, stills - without touching the episodes themselves (files, watch
/// progress and "new" flags stay). Rows that came from one of the `keep` sources are
/// left alone. Rows left carrying nothing at all are pruned.
pub async fn clear_provider_metadata(
    conn: &mut SqliteConnection,
    media_id: i64,
    keep: &[&str],
) -> Result<u64> {
    // at most two sources are ever kept together (a main one and the one that fills its gaps)
    let (first, second) = (keep.first().copied(), keep.get(1).copied());
    let res = sqlx::query(
        "UPDATE episodes
            SET title = NULL, title_norm = NULL, description = NULL, air_date = NULL,
                duration_seconds = NULL, still_cache_key = NULL, rating = NULL, vote_count = NULL,
                metadata_source = NULL
          WHERE media_item_id = ? AND metadata_source IS NOT NULL
            AND (? IS NULL OR metadata_source != ?) AND (? IS NULL OR metadata_source != ?)",
    )
    .bind(media_id)
    .bind(first)
    .bind(first)
    .bind(second)
    .bind(second)
    .execute(&mut *conn)
    .await?;
    prune_orphans(&mut *conn, media_id).await?;
    Ok(res.rows_affected())
}

/// "New" flags expire so the New Episodes shelf does not grow forever.
pub async fn expire_new_flags(conn: &mut SqliteConnection, older_than: i64) -> Result<u64> {
    let res = sqlx::query(
        "UPDATE episodes SET new_since = NULL WHERE new_since IS NOT NULL AND new_since < ?",
    )
    .bind(older_than)
    .execute(&mut *conn)
    .await?;
    Ok(res.rows_affected())
}
