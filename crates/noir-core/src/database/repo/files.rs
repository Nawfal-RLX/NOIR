use sqlx::{Executor, Sqlite, SqliteConnection};

use crate::errors::Result;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FileRow {
    pub id: i64,
    pub media_item_id: i64,
    pub path: String,
    pub rel_path: String,
    pub file_name: String,
    pub size: i64,
    pub mtime_ms: i64,
    pub file_key: Option<String>,
    pub status: String,
    pub role: String,
    pub parsed_season: Option<i64>,
    pub parsed_episode: Option<i64>,
    pub parsed_episode_end: Option<i64>,
    pub numbering: String,
    pub parse_source: String,
    pub file_title: Option<String>,
    pub manual_override: bool,
    pub episode_id: Option<i64>,
    pub discovered_incrementally: bool,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub missing_since: Option<i64>,
}

impl FileRow {
    pub fn is_present(&self) -> bool {
        self.status == "present"
    }
}

pub const FILE_COLS: &str = "id, media_item_id, path, rel_path, file_name, size, mtime_ms, file_key, status, role, parsed_season, \
    parsed_episode, parsed_episode_end, numbering, parse_source, file_title, manual_override, episode_id, discovered_incrementally, \
    first_seen_at, last_seen_at, missing_since";

pub async fn get<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    id: i64,
) -> Result<Option<FileRow>> {
    Ok(sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {FILE_COLS} FROM file_entries WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(ex)
    .await?)
}

pub async fn find_by_path<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    path: &str,
) -> Result<Option<FileRow>> {
    Ok(sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {FILE_COLS} FROM file_entries WHERE path = ?"
    ))
    .bind(path)
    .fetch_optional(ex)
    .await?)
}

pub async fn list_for_media<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    media_id: i64,
) -> Result<Vec<FileRow>> {
    Ok(sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {FILE_COLS} FROM file_entries WHERE media_item_id = ? ORDER BY rel_path"
    ))
    .bind(media_id)
    .fetch_all(ex)
    .await?)
}

/// Looks for a previously seen file that vanished and may simply have been
/// moved or renamed: same filesystem identity, otherwise same name *and* size.
pub async fn find_moved(
    conn: &mut SqliteConnection,
    key: Option<&str>,
    size: i64,
    file_name: &str,
) -> Result<Option<FileRow>> {
    if let Some(key) = key {
        let by_key = sqlx::query_as::<_, FileRow>(&format!(
            "SELECT {FILE_COLS} FROM file_entries WHERE file_key = ? AND status = 'missing' ORDER BY last_seen_at DESC LIMIT 1"
        ))
        .bind(key)
        .fetch_optional(&mut *conn)
        .await?;
        if by_key.is_some() {
            return Ok(by_key);
        }
    }
    let candidates = sqlx::query_as::<_, FileRow>(&format!(
        "SELECT {FILE_COLS} FROM file_entries WHERE status = 'missing' AND size = ? AND file_name = ? LIMIT 2"
    ))
    .bind(size)
    .bind(file_name)
    .fetch_all(&mut *conn)
    .await?;
    // Only an unambiguous match counts.
    Ok(if candidates.len() == 1 {
        candidates.into_iter().next()
    } else {
        None
    })
}

pub struct NewFile<'a> {
    pub media_item_id: i64,
    pub path: &'a str,
    pub rel_path: &'a str,
    pub file_name: &'a str,
    pub size: i64,
    pub mtime_ms: i64,
    pub file_key: Option<&'a str>,
    pub role: &'a str,
    pub parsed_season: Option<i64>,
    pub parsed_episode: Option<i64>,
    pub parsed_episode_end: Option<i64>,
    pub numbering: &'a str,
    pub parse_source: &'a str,
    pub file_title: Option<&'a str>,
    pub discovered_incrementally: bool,
    pub now: i64,
}

pub async fn insert(conn: &mut SqliteConnection, f: &NewFile<'_>) -> Result<i64> {
    let res = sqlx::query(
        "INSERT INTO file_entries(media_item_id, path, rel_path, file_name, size, mtime_ms, file_key, status, role,
                                  parsed_season, parsed_episode, parsed_episode_end, numbering, parse_source, file_title,
                                  discovered_incrementally, first_seen_at, last_seen_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'present', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(f.media_item_id)
    .bind(f.path)
    .bind(f.rel_path)
    .bind(f.file_name)
    .bind(f.size)
    .bind(f.mtime_ms)
    .bind(f.file_key)
    .bind(f.role)
    .bind(f.parsed_season)
    .bind(f.parsed_episode)
    .bind(f.parsed_episode_end)
    .bind(f.numbering)
    .bind(f.parse_source)
    .bind(f.file_title)
    .bind(f.discovered_incrementally)
    .bind(f.now)
    .bind(f.now)
    .execute(&mut *conn)
    .await?;
    Ok(res.last_insert_rowid())
}

/// Marks a known file as seen again (restored or unchanged).
pub async fn touch_present(
    conn: &mut SqliteConnection,
    id: i64,
    size: i64,
    mtime_ms: i64,
    file_key: Option<&str>,
    now: i64,
) -> Result<()> {
    sqlx::query(
        "UPDATE file_entries SET size = ?, mtime_ms = ?, file_key = COALESCE(?, file_key), status = 'present',
                missing_since = NULL, last_seen_at = ? WHERE id = ?",
    )
    .bind(size)
    .bind(mtime_ms)
    .bind(file_key)
    .bind(now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn relocate(
    conn: &mut SqliteConnection,
    id: i64,
    media_item_id: i64,
    path: &str,
    rel_path: &str,
    file_name: &str,
) -> Result<()> {
    sqlx::query("UPDATE file_entries SET media_item_id = ?, path = ?, rel_path = ?, file_name = ? WHERE id = ?")
        .bind(media_item_id)
        .bind(path)
        .bind(rel_path)
        .bind(file_name)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// How a file was interpreted: which episode it is, and how sure the parser was.
#[derive(Debug, Clone, Copy)]
pub struct ParseInfo<'a> {
    pub role: &'a str,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub episode_end: Option<i64>,
    pub numbering: &'a str,
    pub source: &'a str,
    pub title: Option<&'a str>,
}

pub async fn set_parse(conn: &mut SqliteConnection, id: i64, p: &ParseInfo<'_>) -> Result<()> {
    sqlx::query(
        "UPDATE file_entries SET role = ?, parsed_season = ?, parsed_episode = ?, parsed_episode_end = ?,
                numbering = ?, parse_source = ?, file_title = ? WHERE id = ?",
    )
    .bind(p.role)
    .bind(p.season)
    .bind(p.episode)
    .bind(p.episode_end)
    .bind(p.numbering)
    .bind(p.source)
    .bind(p.title)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn set_episode(
    conn: &mut SqliteConnection,
    id: i64,
    episode_id: Option<i64>,
) -> Result<()> {
    sqlx::query("UPDATE file_entries SET episode_id = ? WHERE id = ?")
        .bind(episode_id)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn mark_missing(conn: &mut SqliteConnection, id: i64, now: i64) -> Result<()> {
    sqlx::query("UPDATE file_entries SET status = 'missing', missing_since = COALESCE(missing_since, ?) WHERE id = ?")
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn mark_all_missing_for_media(
    conn: &mut SqliteConnection,
    media_id: i64,
    now: i64,
) -> Result<u64> {
    let res = sqlx::query(
        "UPDATE file_entries SET status = 'missing', missing_since = COALESCE(missing_since, ?)
         WHERE media_item_id = ? AND status = 'present'",
    )
    .bind(now)
    .bind(media_id)
    .execute(&mut *conn)
    .await?;
    Ok(res.rows_affected())
}
