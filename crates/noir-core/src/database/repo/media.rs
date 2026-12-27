use sqlx::{Executor, Sqlite, SqliteConnection};

use crate::errors::Result;
use crate::models::{Category, MediaCard, MetadataState};
use crate::util::{normalize_title, now_secs};

/// Counts as "started" in the UI (Continue Watching, in-progress filter).
pub const MIN_PROGRESS_SECONDS: f64 = 5.0;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MediaRow {
    pub id: i64,
    pub root_id: i64,
    pub folder_path: String,
    pub folder_name: String,
    pub category: Category,
    pub folder_title: String,
    pub folder_year: Option<i64>,
    pub title: String,
    pub normalized_title: String,
    pub original_title: Option<String>,
    pub alt_titles: String,
    pub release_year: Option<i64>,
    pub description: Option<String>,
    pub rating: Option<f64>,
    pub vote_count: Option<i64>,
    pub popularity: Option<f64>,
    pub runtime_minutes: Option<i64>,
    pub genres: String,
    pub season_count: Option<i64>,
    pub metadata_episode_count: Option<i64>,
    pub extra: String,
    pub poster_cache_key: Option<String>,
    pub backdrop_cache_key: Option<String>,
    pub metadata_provider: Option<String>,
    pub external_metadata_id: Option<String>,
    pub external_ids: String,
    pub metadata_state: String,
    pub metadata_error: Option<String>,
    pub metadata_attempts: i64,
    pub last_metadata_attempt: Option<i64>,
    pub last_metadata_refresh: Option<i64>,
    pub local_episode_count: i64,
    pub watched_local_count: i64,
    pub new_local_count: i64,
    pub last_watched_at: Option<i64>,
    pub last_local_added_at: Option<i64>,
    pub search_text: String,
    pub missing_on_disk: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl MediaRow {
    pub fn state(&self) -> MetadataState {
        MetadataState::parse(&self.metadata_state)
    }
    pub fn year(&self) -> Option<i32> {
        self.release_year.or(self.folder_year).map(|y| y as i32)
    }
    pub fn extra(&self) -> crate::models::MediaExtra {
        serde_json::from_str(&self.extra).unwrap_or_default()
    }
}

pub const MEDIA_COLS: &str = "id, root_id, folder_path, folder_name, category, folder_title, folder_year, title, normalized_title, \
    original_title, alt_titles, release_year, description, rating, vote_count, popularity, runtime_minutes, genres, season_count, \
    metadata_episode_count, extra, poster_cache_key, backdrop_cache_key, metadata_provider, external_metadata_id, external_ids, \
    metadata_state, metadata_error, metadata_attempts, last_metadata_attempt, last_metadata_refresh, local_episode_count, \
    watched_local_count, new_local_count, last_watched_at, last_local_added_at, search_text, missing_on_disk, created_at, updated_at";

pub async fn get<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    id: i64,
) -> Result<Option<MediaRow>> {
    Ok(sqlx::query_as::<_, MediaRow>(&format!(
        "SELECT {MEDIA_COLS} FROM media_items WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(ex)
    .await?)
}

pub async fn find_by_folder<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    path: &str,
) -> Result<Option<MediaRow>> {
    Ok(sqlx::query_as::<_, MediaRow>(&format!(
        "SELECT {MEDIA_COLS} FROM media_items WHERE folder_path = ?"
    ))
    .bind(path)
    .fetch_optional(ex)
    .await?)
}

pub async fn list_by_root<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    root_id: i64,
) -> Result<Vec<MediaRow>> {
    Ok(sqlx::query_as::<_, MediaRow>(&format!(
        "SELECT {MEDIA_COLS} FROM media_items WHERE root_id = ? ORDER BY id"
    ))
    .bind(root_id)
    .fetch_all(ex)
    .await?)
}

pub struct NewMedia<'a> {
    pub root_id: i64,
    pub folder_path: &'a str,
    pub folder_name: &'a str,
    pub category: Category,
    pub folder_title: &'a str,
    pub folder_year: Option<u16>,
    pub now: i64,
}

pub async fn insert(conn: &mut SqliteConnection, m: &NewMedia<'_>) -> Result<i64> {
    let res = sqlx::query(
        "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, folder_year,
                                 title, normalized_title, search_text, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?7, ?7, ?8, ?8)",
    )
    .bind(m.root_id)
    .bind(m.folder_path)
    .bind(m.folder_name)
    .bind(m.category)
    .bind(m.folder_title)
    .bind(m.folder_year.map(|y| y as i64))
    .bind(normalize_title(m.folder_title))
    .bind(m.now)
    .execute(&mut *conn)
    .await?;
    let id = res.last_insert_rowid();
    rebuild_search_text(conn, id).await?;
    Ok(id)
}

/// Re-targets an existing item after its folder was renamed or moved.
pub async fn relocate(
    conn: &mut SqliteConnection,
    id: i64,
    folder_path: &str,
    folder_name: &str,
    category: Category,
    folder_title: &str,
    folder_year: Option<u16>,
) -> Result<()> {
    sqlx::query(
        "UPDATE media_items SET folder_path = ?, folder_name = ?, category = ?, folder_title = ?, folder_year = ?,
                updated_at = ? WHERE id = ?",
    )
    .bind(folder_path)
    .bind(folder_name)
    .bind(category)
    .bind(folder_title)
    .bind(folder_year.map(|y| y as i64))
    .bind(now_secs())
    .bind(id)
    .execute(&mut *conn)
    .await?;
    rebuild_search_text(conn, id).await
}

pub async fn set_missing(conn: &mut SqliteConnection, id: i64, missing: bool) -> Result<()> {
    sqlx::query("UPDATE media_items SET missing_on_disk = ?, updated_at = ? WHERE id = ?")
        .bind(missing)
        .bind(now_secs())
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn set_root_missing(
    conn: &mut SqliteConnection,
    root_id: i64,
    missing: bool,
) -> Result<()> {
    sqlx::query("UPDATE media_items SET missing_on_disk = ?, updated_at = ? WHERE root_id = ?")
        .bind(missing)
        .bind(now_secs())
        .bind(root_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn delete(conn: &mut SqliteConnection, id: i64) -> Result<()> {
    sqlx::query("DELETE FROM media_items WHERE id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Forgets everything a provider told us about the item and returns it to the
/// "not matched yet" state: the title goes back to the folder's, descriptions,
/// ratings, artwork references, provider ids, seasons and provider episode data
/// are cleared. The folder identity, files, watch progress, favourites and
/// "new" flags are untouched, so nothing the user did is lost.
pub async fn reset_provider_data(conn: &mut SqliteConnection, id: i64) -> Result<()> {
    let Some(row) = get(&mut *conn, id).await? else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE media_items SET
            title = folder_title, normalized_title = ?2, original_title = NULL, alt_titles = '[]',
            release_year = NULL, description = NULL, rating = NULL, vote_count = NULL, popularity = NULL,
            runtime_minutes = NULL, genres = '[]', season_count = NULL, metadata_episode_count = NULL,
            extra = '{}', poster_cache_key = NULL, backdrop_cache_key = NULL,
            metadata_provider = NULL, external_metadata_id = NULL, external_ids = '{}',
            metadata_state = 'pending', metadata_error = NULL, metadata_attempts = 0,
            last_metadata_attempt = NULL, last_metadata_refresh = NULL, updated_at = ?3
          WHERE id = ?1",
    )
    .bind(id)
    .bind(normalize_title(&row.folder_title))
    .bind(now_secs())
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM seasons WHERE media_item_id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    super::episodes::clear_provider_metadata(&mut *conn, id, &[]).await?;
    rebuild_search_text(&mut *conn, id).await?;
    Ok(())
}

/// Rebuilds the denormalised text blob used by the search box: normalised titles,
/// synonyms, genres, tags and the folder name.
pub async fn rebuild_search_text(conn: &mut SqliteConnection, id: i64) -> Result<()> {
    let Some(row) = get(&mut *conn, id).await? else {
        return Ok(());
    };
    let extra = row.extra();
    let mut parts: Vec<String> = vec![
        row.title.clone(),
        row.folder_title.clone(),
        row.folder_name.clone(),
    ];
    parts.extend(row.original_title.clone());
    parts.extend(extra.title_english.clone());
    parts.extend(extra.title_romaji.clone());
    parts.extend(extra.title_native.clone());
    parts.extend(extra.synonyms.iter().cloned());
    parts.extend(crate::util::parse_json_string_array(&row.alt_titles));
    parts.extend(crate::util::parse_json_string_array(&row.genres));
    parts.extend(extra.tags.iter().cloned());
    parts.extend(extra.studios.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    let text = parts
        .iter()
        .map(|p| normalize_title(p))
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect::<Vec<_>>()
        .join(" | ");
    sqlx::query("UPDATE media_items SET search_text = ? WHERE id = ?")
        .bind(text)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

/// A partially watched, still available episode exists.
pub const IN_PROGRESS_SQL: &str = "EXISTS (SELECT 1 FROM watch_progress wp JOIN episodes pe ON pe.id = wp.episode_id \
    WHERE wp.media_item_id = m.id AND wp.watched = 0 AND wp.position_seconds >= 5 \
    AND EXISTS (SELECT 1 FROM file_entries pf WHERE pf.episode_id = pe.id AND pf.status = 'present' AND pf.role = 'episode'))";

pub const CARD_SELECT: &str = "SELECT m.id, m.category, m.title, m.original_title, \
    COALESCE(m.release_year, m.folder_year) AS year, m.rating, \
    m.poster_cache_key AS poster, m.backdrop_cache_key AS backdrop, \
    (fav.media_item_id IS NOT NULL) AS favorite, \
    m.local_episode_count, m.watched_local_count, m.new_local_count, m.metadata_episode_count, \
    m.missing_on_disk, m.metadata_state, m.last_watched_at, m.created_at AS added_at, \
    EXISTS (SELECT 1 FROM watch_progress wp JOIN episodes pe ON pe.id = wp.episode_id \
        WHERE wp.media_item_id = m.id AND wp.watched = 0 AND wp.position_seconds >= 5 \
        AND EXISTS (SELECT 1 FROM file_entries pf WHERE pf.episode_id = pe.id AND pf.status = 'present' AND pf.role = 'episode')) AS in_progress \
    FROM media_items m LEFT JOIN favorites fav ON fav.media_item_id = m.id";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CardRow {
    pub id: i64,
    pub category: Category,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub rating: Option<f64>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub favorite: bool,
    pub local_episode_count: i64,
    pub watched_local_count: i64,
    pub new_local_count: i64,
    pub metadata_episode_count: Option<i64>,
    pub missing_on_disk: bool,
    pub metadata_state: String,
    pub last_watched_at: Option<i64>,
    pub added_at: i64,
    pub in_progress: bool,
}

impl CardRow {
    pub fn into_card(self) -> MediaCard {
        let local = self.local_episode_count.max(0);
        let watched = self.watched_local_count.max(0);
        MediaCard {
            id: self.id,
            category: self.category,
            title: self.title,
            original_title: self.original_title,
            year: self.year.map(|y| y as i32),
            rating: self.rating,
            poster: self.poster,
            backdrop: self.backdrop,
            favorite: self.favorite,
            local_episode_count: local as u32,
            watched_count: watched as u32,
            unwatched_count: crate::database::counters::unwatched(local, watched) as u32,
            metadata_episode_count: self.metadata_episode_count.map(|n| n.max(0) as u32),
            missing_on_disk: self.missing_on_disk,
            metadata_state: MetadataState::parse(&self.metadata_state),
            last_watched_at: self.last_watched_at,
            added_at: self.added_at,
            new_episode_count: self.new_local_count.max(0) as u32,
            in_progress: self.in_progress,
        }
    }
}

pub async fn card<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    id: i64,
) -> Result<Option<MediaCard>> {
    let row = sqlx::query_as::<_, CardRow>(&format!("{CARD_SELECT} WHERE m.id = ?"))
        .bind(id)
        .fetch_optional(ex)
        .await?;
    Ok(row.map(CardRow::into_card))
}

pub async fn cards<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    sql_tail: &str,
) -> Result<Vec<MediaCard>> {
    let rows = sqlx::query_as::<_, CardRow>(&format!("{CARD_SELECT} {sql_tail}"))
        .fetch_all(ex)
        .await?;
    Ok(rows.into_iter().map(CardRow::into_card).collect())
}
