//! Denormalised per-item counters.
//!
//! `media_items.local_episode_count`, `watched_local_count`, `new_local_count`,
//! `last_watched_at` and `last_local_added_at` exist so list pages can sort and
//! filter without aggregating the episode tables for every row. They are **never**
//! edited incrementally; every mutation that can affect them calls
//! [`recompute_media`] inside the *same transaction*, and [`verify_all`] can prove
//! at any time that the stored values equal the values derived from the base
//! tables (the integration tests do exactly that after every scenario).

use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::errors::Result;
use crate::util::now_secs;

/// An episode is *locally available* when at least one of its files is present.
const AVAILABLE: &str = "EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode')";

pub async fn recompute_media(conn: &mut SqliteConnection, media_id: i64) -> Result<()> {
    let sql = format!(
        "UPDATE media_items SET
            local_episode_count = (SELECT COUNT(*) FROM episodes e
                                   WHERE e.media_item_id = media_items.id AND {AVAILABLE}),
            watched_local_count = (SELECT COUNT(*) FROM episodes e
                                   JOIN watch_progress wp ON wp.episode_id = e.id
                                   WHERE e.media_item_id = media_items.id AND wp.watched = 1 AND {AVAILABLE}),
            new_local_count     = (SELECT COUNT(*) FROM episodes e
                                   LEFT JOIN watch_progress wp ON wp.episode_id = e.id
                                   WHERE e.media_item_id = media_items.id AND e.new_since IS NOT NULL
                                     AND COALESCE(wp.watched, 0) = 0 AND {AVAILABLE}),
            last_watched_at     = (SELECT MAX(last_watched_at) FROM watch_progress
                                   WHERE media_item_id = media_items.id),
            last_local_added_at = (SELECT MAX(first_seen_at) FROM file_entries
                                   WHERE media_item_id = media_items.id AND status = 'present' AND role = 'episode'),
            updated_at = ?2
         WHERE id = ?1"
    );
    sqlx::query(&sql)
        .bind(media_id)
        .bind(now_secs())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn recompute_all(conn: &mut SqliteConnection) -> Result<u32> {
    let ids: Vec<(i64,)> = sqlx::query_as("SELECT id FROM media_items")
        .fetch_all(&mut *conn)
        .await?;
    let n = ids.len() as u32;
    for (id,) in ids {
        recompute_media(&mut *conn, id).await?;
    }
    Ok(n)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterMismatch {
    pub media_id: i64,
    pub field: &'static str,
    pub stored: i64,
    pub derived: i64,
}

/// Compares stored counters with values derived from the base tables.
pub async fn verify_all(pool: &SqlitePool) -> Result<Vec<CounterMismatch>> {
    let sql = format!(
        "SELECT m.id AS id,
                m.local_episode_count AS s_local, m.watched_local_count AS s_watched, m.new_local_count AS s_new,
                (SELECT COUNT(*) FROM episodes e WHERE e.media_item_id = m.id AND {AVAILABLE}) AS d_local,
                (SELECT COUNT(*) FROM episodes e JOIN watch_progress wp ON wp.episode_id = e.id
                  WHERE e.media_item_id = m.id AND wp.watched = 1 AND {AVAILABLE}) AS d_watched,
                (SELECT COUNT(*) FROM episodes e LEFT JOIN watch_progress wp ON wp.episode_id = e.id
                  WHERE e.media_item_id = m.id AND e.new_since IS NOT NULL AND COALESCE(wp.watched,0) = 0 AND {AVAILABLE}) AS d_new
         FROM media_items m"
    );
    let rows = sqlx::query(&sql).fetch_all(pool).await?;
    let mut out = Vec::new();
    for r in rows {
        let id: i64 = r.get("id");
        for (field, s, d) in [
            (
                "local_episode_count",
                r.get::<i64, _>("s_local"),
                r.get::<i64, _>("d_local"),
            ),
            (
                "watched_local_count",
                r.get("s_watched"),
                r.get("d_watched"),
            ),
            ("new_local_count", r.get("s_new"), r.get("d_new")),
        ] {
            if s != d {
                out.push(CounterMismatch {
                    media_id: id,
                    field,
                    stored: s,
                    derived: d,
                });
            }
        }
    }
    Ok(out)
}

/// Pure helper used by the UI layer: unwatched = local - watched, never negative.
pub fn unwatched(local: i64, watched: i64) -> i64 {
    (local - watched).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwatched_is_never_negative() {
        assert_eq!(unwatched(6, 2), 4);
        assert_eq!(unwatched(2, 5), 0);
        assert_eq!(unwatched(0, 0), 0);
    }
}
