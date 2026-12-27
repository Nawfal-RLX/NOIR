use sqlx::{Executor, Sqlite, SqliteConnection};

use crate::errors::Result;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RootRow {
    pub id: i64,
    pub path: String,
    pub label: Option<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub last_scan_started_at: Option<i64>,
    pub last_scan_finished_at: Option<i64>,
    pub last_successful_scan_at: Option<i64>,
}

const COLS: &str = "id, path, label, enabled, created_at, last_scan_started_at, last_scan_finished_at, last_successful_scan_at";

pub async fn list<'e, E: Executor<'e, Database = Sqlite>>(ex: E) -> Result<Vec<RootRow>> {
    Ok(
        sqlx::query_as::<_, RootRow>(&format!("SELECT {COLS} FROM library_roots ORDER BY id"))
            .fetch_all(ex)
            .await?,
    )
}

pub async fn get<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    id: i64,
) -> Result<Option<RootRow>> {
    Ok(
        sqlx::query_as::<_, RootRow>(&format!("SELECT {COLS} FROM library_roots WHERE id = ?"))
            .bind(id)
            .fetch_optional(ex)
            .await?,
    )
}

pub async fn find_by_path<'e, E: Executor<'e, Database = Sqlite>>(
    ex: E,
    path: &str,
) -> Result<Option<RootRow>> {
    Ok(
        sqlx::query_as::<_, RootRow>(&format!("SELECT {COLS} FROM library_roots WHERE path = ?"))
            .bind(path)
            .fetch_optional(ex)
            .await?,
    )
}

pub async fn insert(
    conn: &mut SqliteConnection,
    path: &str,
    label: Option<&str>,
    now: i64,
) -> Result<i64> {
    let res = sqlx::query(
        "INSERT INTO library_roots(path, label, enabled, created_at) VALUES (?, ?, 1, ?)",
    )
    .bind(path)
    .bind(label)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn set_enabled(conn: &mut SqliteConnection, id: i64, enabled: bool) -> Result<()> {
    sqlx::query("UPDATE library_roots SET enabled = ? WHERE id = ?")
        .bind(enabled)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn set_label(conn: &mut SqliteConnection, id: i64, label: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE library_roots SET label = ? WHERE id = ?")
        .bind(label)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn delete(conn: &mut SqliteConnection, id: i64) -> Result<()> {
    sqlx::query("DELETE FROM library_roots WHERE id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn scan_started(conn: &mut SqliteConnection, id: i64, now: i64) -> Result<()> {
    sqlx::query("UPDATE library_roots SET last_scan_started_at = ? WHERE id = ?")
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn scan_finished(
    conn: &mut SqliteConnection,
    id: i64,
    now: i64,
    success: bool,
) -> Result<()> {
    sqlx::query(
        "UPDATE library_roots SET last_scan_finished_at = ?1,
            last_successful_scan_at = CASE WHEN ?2 THEN ?1 ELSE last_successful_scan_at END
         WHERE id = ?3",
    )
    .bind(now)
    .bind(success)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn item_count<'e, E: Executor<'e, Database = Sqlite>>(ex: E, id: i64) -> Result<i64> {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items WHERE root_id = ?")
        .bind(id)
        .fetch_one(ex)
        .await?;
    Ok(n)
}
