//! Watch tracking: how far the user got, what counts as watched, favourites and
//! what to play next.
//!
//! Progress hangs off the *logical* episode, so replacing, renaming or briefly
//! losing a file never loses history. Every write recomputes the item's
//! denormalised counters in the same transaction.

use sqlx::{Row, SqliteConnection};

use crate::database::repo::media::{self, MIN_PROGRESS_SECONDS};
use crate::database::{counters, Db};
use crate::errors::{NoirError, Result};
use crate::models::{
    ContinueItem, EpisodeProgress, EpisodeRef, MediaCard, ResumeKind, ResumeTarget,
};
use crate::util::now_secs;

/// A partially watched episode counts as "in progress" only when this much of it
/// remains unwatched; and finishing within this many seconds of the end counts as finished.
const END_TOLERANCE_SECONDS: f64 = 1.5;

/// What a progress report changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressUpdate {
    pub media_id: i64,
    pub watched: bool,
    /// This report is the one that made the episode "watched".
    pub newly_watched: bool,
    pub percent: f32,
}

fn clean_seconds(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

/// Records the playback position of an episode.
///
/// * positions below [`MIN_PROGRESS_SECONDS`] are not remembered for episodes with
///   no history (opening a file and closing it again is not "watching");
/// * the episode becomes *watched* once `threshold_percent` of its runtime has been
///   reached (or when playback `finished`), and stays watched afterwards;
/// * a finished episode's resume position goes back to the start.
pub async fn report_progress(
    db: &Db,
    episode_id: i64,
    position: f64,
    duration: Option<f64>,
    threshold_percent: u8,
    finished: bool,
) -> Result<ProgressUpdate> {
    let position = clean_seconds(position);
    let duration = duration.map(clean_seconds).filter(|d| *d > 0.0);
    let now = now_secs();
    let mut tx = db.begin().await?;
    let media_id: i64 = sqlx::query_scalar("SELECT media_item_id FROM episodes WHERE id = ?")
        .bind(episode_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| NoirError::not_found("episode"))?;

    let existing: Option<(bool, f64, Option<f64>)> = sqlx::query_as(
        "SELECT watched, position_seconds, duration_seconds FROM watch_progress WHERE episode_id = ?",
    )
    .bind(episode_id)
    .fetch_optional(&mut *tx)
    .await?;

    let percent = duration
        .map(|d| (position / d * 100.0).clamp(0.0, 100.0) as f32)
        .unwrap_or(0.0);
    let near_end =
        duration.is_some_and(|d| d - position <= END_TOLERANCE_SECONDS && position > 0.0);
    let reached =
        finished || near_end || (duration.is_some() && percent >= f32::from(threshold_percent));
    let was_watched = existing.as_ref().is_some_and(|e| e.0);

    if existing.is_none() && position < MIN_PROGRESS_SECONDS && !reached {
        tx.commit().await?;
        return Ok(ProgressUpdate {
            media_id,
            watched: false,
            newly_watched: false,
            percent,
        });
    }

    let watched = was_watched || reached;
    let newly_watched = watched && !was_watched;
    // finished episodes start over next time; others resume where they stopped
    let stored_position = if finished { 0.0 } else { position };
    let stored_duration = duration.or(existing.as_ref().and_then(|e| e.2));
    sqlx::query(
        "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, duration_seconds, watched, completed_at, last_watched_at, play_count, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?7)
         ON CONFLICT(episode_id) DO UPDATE SET
            position_seconds = excluded.position_seconds,
            duration_seconds = COALESCE(excluded.duration_seconds, watch_progress.duration_seconds),
            watched = excluded.watched,
            completed_at = COALESCE(watch_progress.completed_at, excluded.completed_at),
            last_watched_at = excluded.last_watched_at,
            play_count = watch_progress.play_count + ?8,
            updated_at = excluded.updated_at",
    )
    .bind(episode_id)
    .bind(media_id)
    .bind(stored_position)
    .bind(stored_duration)
    .bind(watched)
    .bind(newly_watched.then_some(now))
    .bind(now)
    .bind(i64::from(newly_watched))
    .execute(&mut *tx)
    .await?;
    counters::recompute_media(&mut tx, media_id).await?;
    tx.commit().await?;
    Ok(ProgressUpdate {
        media_id,
        watched,
        newly_watched,
        percent,
    })
}

/// A finished play-through (or a stopped one) for the viewing history.
pub async fn record_history(
    db: &Db,
    episode_id: i64,
    started_at: i64,
    start_position: f64,
    end_position: f64,
    duration: Option<f64>,
    completed: bool,
) -> Result<()> {
    // seconds of actual viewing: nothing worth recording below a few seconds
    if (end_position - start_position).abs() < MIN_PROGRESS_SECONDS && !completed {
        return Ok(());
    }
    let media_id: Option<i64> =
        sqlx::query_scalar("SELECT media_item_id FROM episodes WHERE id = ?")
            .bind(episode_id)
            .fetch_optional(db.pool())
            .await?;
    let Some(media_id) = media_id else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO watch_history(episode_id, media_item_id, started_at, ended_at, start_position, end_position, duration_seconds, completed)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(episode_id)
    .bind(media_id)
    .bind(started_at)
    .bind(now_secs())
    .bind(clean_seconds(start_position))
    .bind(clean_seconds(end_position))
    .bind(duration.map(clean_seconds))
    .bind(completed)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// Marks one episode watched or forgets its progress ("mark as unwatched").
pub async fn set_episode_watched(db: &Db, episode_id: i64, watched: bool) -> Result<i64> {
    let mut tx = db.begin().await?;
    let media_id: i64 = sqlx::query_scalar("SELECT media_item_id FROM episodes WHERE id = ?")
        .bind(episode_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| NoirError::not_found("episode"))?;
    write_watched(&mut tx, media_id, &[episode_id], watched).await?;
    counters::recompute_media(&mut tx, media_id).await?;
    tx.commit().await?;
    Ok(media_id)
}

/// Which episodes a bulk "mark watched" reaches. One counts when it has aired (or the provider gives it no
/// date) or when its file is on the disk. One the provider dates in the future does not: nobody has seen it,
/// and marking it now would hide it the day it comes out. Whether a file *exists* is deliberately not a
/// condition: that somebody watched an episode and that a copy of it is on this disk are two separate facts.
const BULK_ELIGIBLE: &str = "(e.air_date IS NULL OR TRIM(e.air_date) = ''
        OR substr(e.air_date, 1, 10) <= date('now', 'localtime')
        OR EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode'))";

/// Marks the episodes of an item watched, or takes the mark away again. This is the one place that decides
/// what a bulk change covers:
///
/// * `season: Some(n)` is season `n` of this item and nothing else; no other season of the item, and no
///   other item, is read or written. `None` is every season of the item.
/// * marking covers every listed episode of that scope whether or not a file for it is on the disk (see
///   [`BULK_ELIGIBLE`] for the one exception);
/// * taking the mark away only touches episodes that are marked: the position of an episode that is half
///   watched, and the viewing history (`watch_history`), are left as they are;
/// * the item's counters are recomputed in the same transaction.
///
/// Returns how many episodes changed.
pub async fn set_media_watched(
    db: &Db,
    media_id: i64,
    season: Option<i32>,
    watched: bool,
) -> Result<u32> {
    let mut tx = db.begin().await?;
    if media::get(&mut *tx, media_id).await?.is_none() {
        return Err(NoirError::not_found("library item"));
    }
    let only = if watched {
        format!("AND {BULK_ELIGIBLE} AND NOT EXISTS (SELECT 1 FROM watch_progress wp WHERE wp.episode_id = e.id AND wp.watched = 1)")
    } else {
        "AND EXISTS (SELECT 1 FROM watch_progress wp WHERE wp.episode_id = e.id AND wp.watched = 1)"
            .to_string()
    };
    let sql = format!(
        "SELECT e.id FROM episodes e
          WHERE e.media_item_id = ?1 AND (?2 IS NULL OR e.season_number = ?2) {only}"
    );
    let ids: Vec<i64> = sqlx::query_scalar(&sql)
        .bind(media_id)
        .bind(season.map(i64::from))
        .fetch_all(&mut *tx)
        .await?;
    write_watched(&mut tx, media_id, &ids, watched).await?;
    counters::recompute_media(&mut tx, media_id).await?;
    tx.commit().await?;
    Ok(ids.len() as u32)
}

async fn write_watched(
    conn: &mut SqliteConnection,
    media_id: i64,
    episode_ids: &[i64],
    watched: bool,
) -> Result<()> {
    let now = now_secs();
    for id in episode_ids {
        if watched {
            sqlx::query(
                "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, completed_at, last_watched_at, play_count, updated_at)
                 VALUES (?1, ?2, 0, 1, ?3, ?3, 1, ?3)
                 ON CONFLICT(episode_id) DO UPDATE SET
                    watched = 1, position_seconds = 0,
                    completed_at = COALESCE(watch_progress.completed_at, excluded.completed_at),
                    last_watched_at = COALESCE(watch_progress.last_watched_at, excluded.last_watched_at),
                    play_count = MAX(watch_progress.play_count, 1),
                    updated_at = excluded.updated_at",
            )
            .bind(id)
            .bind(media_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        } else {
            // the item is named as well: a stray id could never reach another item's progress
            sqlx::query("DELETE FROM watch_progress WHERE episode_id = ? AND media_item_id = ?")
                .bind(id)
                .bind(media_id)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

pub async fn set_favorite(db: &Db, media_id: i64, favorite: bool) -> Result<()> {
    if media::get(db.pool(), media_id).await?.is_none() {
        return Err(NoirError::not_found("library item"));
    }
    if favorite {
        sqlx::query("INSERT OR IGNORE INTO favorites(media_item_id, added_at) VALUES (?, ?)")
            .bind(media_id)
            .bind(now_secs())
            .execute(db.pool())
            .await?;
    } else {
        sqlx::query("DELETE FROM favorites WHERE media_item_id = ?")
            .bind(media_id)
            .execute(db.pool())
            .await?;
    }
    Ok(())
}

pub async fn progress_of(db: &Db, episode_id: i64) -> Result<EpisodeProgress> {
    let row = sqlx::query(
        "SELECT position_seconds, duration_seconds, watched, last_watched_at, play_count FROM watch_progress WHERE episode_id = ?",
    )
    .bind(episode_id)
    .fetch_optional(db.pool())
    .await?;
    Ok(row.map(|r| progress_from_row(&r)).unwrap_or_default())
}

pub fn progress_from_row(r: &sqlx::sqlite::SqliteRow) -> EpisodeProgress {
    let position: f64 = r.get("position_seconds");
    let duration: Option<f64> = r.get("duration_seconds");
    let watched: bool = r.get("watched");
    EpisodeProgress {
        position_seconds: position,
        duration_seconds: duration,
        watched,
        percent: if watched {
            100.0
        } else {
            duration
                .filter(|d| *d > 0.0)
                .map(|d| (position / d * 100.0).clamp(0.0, 100.0) as f32)
                .unwrap_or(0.0)
        },
        last_watched_at: r.get("last_watched_at"),
        play_count: r.get::<i64, _>("play_count").max(0) as u32,
    }
}

// ---------------------------------------------------------------------------
// What to play next
// ---------------------------------------------------------------------------

struct Entry {
    id: i64,
    season: i32,
    number: i32,
    title: Option<String>,
    watched: bool,
    position: f64,
    duration: Option<f64>,
    last_watched_at: Option<i64>,
}

impl Entry {
    fn episode_ref(&self) -> EpisodeRef {
        EpisodeRef {
            episode_id: self.id,
            season: self.season,
            number: self.number,
            title: self.title.clone(),
        }
    }

    fn target(&self, kind: ResumeKind) -> ResumeTarget {
        let position = if kind == ResumeKind::Resume {
            self.position
        } else {
            0.0
        };
        ResumeTarget {
            episode: self.episode_ref(),
            kind,
            position_seconds: position,
            duration_seconds: self.duration,
            percent: if kind == ResumeKind::Resume {
                self.duration
                    .filter(|d| *d > 0.0)
                    .map(|d| (self.position / d * 100.0).clamp(0.0, 100.0) as f32)
                    .unwrap_or(0.0)
            } else {
                0.0
            },
        }
    }
}

async fn available_entries(conn: &mut SqliteConnection, media_id: i64) -> Result<Vec<Entry>> {
    let rows = sqlx::query(
        "SELECT e.id, e.season_number, e.episode_number, e.title,
                COALESCE(wp.watched, 0) AS watched, CAST(COALESCE(wp.position_seconds, 0.0) AS REAL) AS position,
                CAST(COALESCE(wp.duration_seconds, e.duration_seconds) AS REAL) AS duration, wp.last_watched_at
           FROM episodes e LEFT JOIN watch_progress wp ON wp.episode_id = e.id
          WHERE e.media_item_id = ?
            AND EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode')
          ORDER BY e.season_number, e.episode_number",
    )
    .bind(media_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Entry {
            id: r.get("id"),
            season: r.get::<i64, _>("season_number") as i32,
            number: r.get::<i64, _>("episode_number") as i32,
            title: r.get("title"),
            watched: r.get("watched"),
            position: r.get("position"),
            duration: r.get("duration"),
            last_watched_at: r.get("last_watched_at"),
        })
        .collect())
}

/// What the *Play* button of an item does.
///
/// 1. a partially watched episode: continue it;
/// 2. otherwise the first unwatched episode after the one watched last;
/// 3. nothing watched yet: the first episode;
/// 4. everything watched: start again from the first episode.
pub async fn resume_target(
    conn: &mut SqliteConnection,
    media_id: i64,
) -> Result<Option<ResumeTarget>> {
    let entries = available_entries(conn, media_id).await?;
    Ok(pick_target(&entries))
}

fn pick_target(entries: &[Entry]) -> Option<ResumeTarget> {
    let first = entries.first()?;
    let partial = entries
        .iter()
        .filter(|e| !e.watched && e.position >= MIN_PROGRESS_SECONDS)
        .max_by_key(|e| (e.last_watched_at.unwrap_or(0), e.id));
    if let Some(p) = partial {
        return Some(p.target(ResumeKind::Resume));
    }
    let last_watched = entries
        .iter()
        .filter(|e| e.watched)
        .max_by_key(|e| (e.last_watched_at.unwrap_or(0), e.id));
    let Some(last) = last_watched else {
        return Some(first.target(ResumeKind::Start));
    };
    let after = entries
        .iter()
        .skip_while(|e| e.id != last.id)
        .skip(1)
        .find(|e| !e.watched);
    let anywhere = || entries.iter().find(|e| !e.watched);
    match after.or_else(anywhere) {
        Some(next) => Some(next.target(ResumeKind::Next)),
        None => Some(first.target(ResumeKind::Restart)),
    }
}

/// Items the user started and has not finished, most recent first.
pub async fn continue_watching(db: &Db, limit: u32) -> Result<Vec<ContinueItem>> {
    let ids: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT m.id FROM media_items m
          WHERE m.last_watched_at IS NOT NULL AND m.missing_on_disk = 0 AND m.local_episode_count > 0
            AND (m.watched_local_count < m.local_episode_count OR {})
          ORDER BY m.last_watched_at DESC, m.id DESC LIMIT ?",
        media::IN_PROGRESS_SQL
    ))
    .bind(i64::from(limit.saturating_mul(2).max(limit)))
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for id in ids {
        let mut conn = db.pool().acquire().await?;
        let Some(target) = resume_target(&mut conn, id).await? else {
            continue;
        };
        drop(conn);
        // A fully watched item restarts from the top; it is not "continue watching".
        if target.kind == ResumeKind::Restart || target.kind == ResumeKind::Start {
            continue;
        }
        let Some(card): Option<MediaCard> = media::card(db.pool(), id).await? else {
            continue;
        };
        out.push(ContinueItem {
            last_watched_at: card.last_watched_at,
            media: card,
            target,
        });
        if out.len() as u32 >= limit {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Category;
    use crate::testutil as t;

    async fn row(db: &Db, episode: i64) -> Option<(bool, f64, Option<f64>, i64)> {
        sqlx::query_as(
            "SELECT watched, position_seconds, duration_seconds, play_count FROM watch_progress WHERE episode_id = ?",
        )
        .bind(episode)
        .fetch_optional(db.pool())
        .await
        .unwrap()
    }

    async fn counters_ok(db: &Db) {
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn progress_is_remembered_and_the_threshold_marks_an_episode_watched() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e1 = t::episode(&db, m, 1, 1, false).await;

        // opening a file and closing it again is not watching
        let u = report_progress(&db, e1, 2.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert!(!u.watched && row(&db, e1).await.is_none());

        // a real position is remembered
        let u = report_progress(&db, e1, 300.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert_eq!((u.watched, u.newly_watched, u.media_id), (false, false, m));
        assert!((u.percent - 25.0).abs() < 0.01);
        assert_eq!(row(&db, e1).await, Some((false, 300.0, Some(1200.0), 0)));

        // crossing the threshold marks it watched exactly once
        let u = report_progress(&db, e1, 1100.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert!(u.watched && u.newly_watched);
        let u = report_progress(&db, e1, 1150.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert!(u.watched && !u.newly_watched);
        assert_eq!(row(&db, e1).await, Some((true, 1150.0, Some(1200.0), 1)));

        // the end of playback resets the resume position and never un-watches
        report_progress(&db, e1, 1200.0, Some(1200.0), 90, true)
            .await
            .unwrap();
        assert_eq!(row(&db, e1).await, Some((true, 0.0, Some(1200.0), 1)));
        // seeking back later does not un-watch either
        report_progress(&db, e1, 30.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert!(row(&db, e1).await.unwrap().0);

        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        assert_eq!(
            (
                card.local_episode_count,
                card.watched_count,
                card.unwatched_count
            ),
            (1, 1, 0)
        );
        assert!(card.last_watched_at.is_some());
        counters_ok(&db).await;
    }

    #[tokio::test]
    async fn the_threshold_is_the_users_setting() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e = t::episode(&db, m, 1, 1, false).await;
        assert!(
            !report_progress(&db, e, 600.0, Some(1200.0), 90, false)
                .await
                .unwrap()
                .watched
        );
        assert!(
            report_progress(&db, e, 600.0, Some(1200.0), 50, false)
                .await
                .unwrap()
                .watched
        );
    }

    #[tokio::test]
    async fn unknown_runtimes_and_garbage_positions_are_handled() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e = t::episode(&db, m, 1, 1, false).await;
        // no duration known: only the end of playback can finish it
        let u = report_progress(&db, e, 5000.0, None, 90, false)
            .await
            .unwrap();
        assert!(!u.watched && u.percent == 0.0);
        assert_eq!(row(&db, e).await.unwrap().1, 5000.0);
        report_progress(&db, e, f64::NAN, Some(f64::INFINITY), 90, false)
            .await
            .unwrap();
        assert_eq!(row(&db, e).await.unwrap().1, 0.0);
        assert!(matches!(
            report_progress(&db, 9999, 10.0, None, 90, false).await,
            Err(NoirError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn marking_watched_and_unwatched_by_episode_season_and_item() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e11 = t::episode(&db, m, 1, 1, false).await;
        let e12 = t::episode(&db, m, 1, 2, false).await;
        let e21 = t::episode(&db, m, 2, 1, false).await;
        // an episode the provider lists but the user does not have
        let ghost = t::provider_episode(&db, m, 2, 2, "Not on disk").await;

        assert_eq!(set_episode_watched(&db, e11, true).await.unwrap(), m);
        assert_eq!(row(&db, e11).await.map(|r| r.0), Some(true));
        // season 2 is two episodes: the one on the disk and the one that is only listed
        assert_eq!(set_media_watched(&db, m, Some(2), true).await.unwrap(), 2);
        assert_eq!(row(&db, ghost).await.map(|r| r.0), Some(true));
        assert_eq!(row(&db, e21).await.map(|r| r.0), Some(true));
        assert!(row(&db, e12).await.is_none(), "season 1 was not asked for");
        // the whole item: what is left is the one episode of season 1 that was not marked yet
        assert_eq!(set_media_watched(&db, m, None, true).await.unwrap(), 1);
        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        assert_eq!((card.watched_count, card.unwatched_count), (3, 0));
        counters_ok(&db).await;

        // un-watching forgets the progress
        set_episode_watched(&db, e11, false).await.unwrap();
        assert!(row(&db, e11).await.is_none());
        assert_eq!(set_media_watched(&db, m, None, false).await.unwrap(), 3);
        assert!(row(&db, ghost).await.is_none());
        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        assert_eq!(
            (
                card.watched_count,
                card.unwatched_count,
                card.last_watched_at
            ),
            (0, 3, None)
        );
        counters_ok(&db).await;
        assert!(matches!(
            set_media_watched(&db, 77, None, true).await,
            Err(NoirError::NotFound(_))
        ));
    }

    /// Three seasons, one with episodes that are only listed, and a second title with a season 2 of its own.
    struct Seasons {
        media: i64,
        s1: Vec<i64>,
        s2: Vec<i64>,
        s3: Vec<i64>,
        other: Vec<i64>,
    }

    async fn seasons_fixture(db: &Db) -> Seasons {
        let m = t::media(db, "Show", None, Category::Series).await;
        let s1 = vec![
            t::episode(db, m, 1, 1, false).await,
            t::episode(db, m, 1, 2, false).await,
        ];
        let s2 = vec![
            t::episode(db, m, 2, 1, false).await,
            t::episode(db, m, 2, 2, false).await,
            t::provider_episode(db, m, 2, 3, "Listed only").await,
        ];
        let s3 = vec![
            t::episode(db, m, 3, 1, false).await,
            t::provider_episode(db, m, 3, 2, "Listed only").await,
        ];
        let o = t::media(db, "Another Show", None, Category::Series).await;
        let other = vec![
            t::episode(db, o, 2, 1, false).await,
            t::provider_episode(db, o, 2, 2, "Listed only").await,
        ];
        Seasons {
            media: m,
            s1,
            s2,
            s3,
            other,
        }
    }

    async fn watched_of(db: &Db, ids: &[i64]) -> Vec<bool> {
        let mut out = Vec::new();
        for id in ids {
            out.push(row(db, *id).await.is_some_and(|r| r.0));
        }
        out
    }

    #[tokio::test]
    async fn marking_season_two_watched_leaves_every_other_season_and_title_alone() {
        let db = t::db().await;
        let f = seasons_fixture(&db).await;
        // what must survive: a half-watched episode of season 1 and the viewing history of season 3
        report_progress(&db, f.s1[1], 300.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        record_history(&db, f.s3[0], 1_000, 0.0, 600.0, Some(1200.0), false)
            .await
            .unwrap();
        let history_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watch_history")
            .fetch_one(db.pool())
            .await
            .unwrap();
        let s1_row = row(&db, f.s1[1]).await;
        assert_eq!(s1_row, Some((false, 300.0, Some(1200.0), 0)));

        // season 2 is three episodes: two on the disk, one only listed
        assert_eq!(
            set_media_watched(&db, f.media, Some(2), true)
                .await
                .unwrap(),
            3
        );
        assert_eq!(watched_of(&db, &f.s2).await, [true, true, true]);
        assert_eq!(watched_of(&db, &f.s1).await, [false, false], "season 1");
        assert_eq!(watched_of(&db, &f.s3).await, [false, false], "season 3");
        assert_eq!(
            watched_of(&db, &f.other).await,
            [false, false],
            "another title"
        );
        assert_eq!(row(&db, f.s1[1]).await, s1_row, "a position is kept");
        let history_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watch_history")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(history_after, history_before, "the viewing history is kept");
        counters_ok(&db).await;
        // doing it again changes nothing
        assert_eq!(
            set_media_watched(&db, f.media, Some(2), true)
                .await
                .unwrap(),
            0
        );

        // the way back is the same size: season 2 only
        assert_eq!(
            set_media_watched(&db, f.media, Some(2), false)
                .await
                .unwrap(),
            3
        );
        assert_eq!(watched_of(&db, &f.s2).await, [false, false, false]);
        assert_eq!(row(&db, f.s1[1]).await, s1_row, "still kept");
        counters_ok(&db).await;
    }

    #[tokio::test]
    async fn marking_the_whole_series_reaches_every_season_and_only_that_title() {
        let db = t::db().await;
        let f = seasons_fixture(&db).await;
        // season 3 has a mark of its own already, and half of an episode of season 1 is seen
        set_episode_watched(&db, f.s3[1], true).await.unwrap();
        report_progress(&db, f.s1[0], 400.0, Some(1200.0), 90, false)
            .await
            .unwrap();

        // the whole title: 2 + 3 + 2 episodes, one already marked
        assert_eq!(
            set_media_watched(&db, f.media, None, true).await.unwrap(),
            6
        );
        assert_eq!(watched_of(&db, &f.s1).await, [true, true]);
        assert_eq!(watched_of(&db, &f.s2).await, [true, true, true]);
        assert_eq!(watched_of(&db, &f.s3).await, [true, true]);
        assert_eq!(watched_of(&db, &f.other).await, [false, false]);
        counters_ok(&db).await;

        // taking it back is the whole title too
        assert_eq!(
            set_media_watched(&db, f.media, None, false).await.unwrap(),
            7
        );
        for ids in [&f.s1, &f.s2, &f.s3] {
            assert!(watched_of(&db, ids).await.iter().all(|w| !w));
        }
        counters_ok(&db).await;
    }

    #[tokio::test]
    async fn taking_a_season_back_keeps_the_half_watched_episodes_of_that_season() {
        let db = t::db().await;
        let f = seasons_fixture(&db).await;
        set_media_watched(&db, f.media, Some(2), true)
            .await
            .unwrap();
        // later another episode of season 2 turns up, and it is half watched
        let started = t::episode(&db, f.media, 2, 4, false).await;
        report_progress(&db, started, 250.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert_eq!(
            set_media_watched(&db, f.media, Some(2), false)
                .await
                .unwrap(),
            3,
            "only what was marked"
        );
        assert_eq!(
            row(&db, started).await,
            Some((false, 250.0, Some(1200.0), 0)),
            "the half-watched episode keeps its place"
        );
    }

    #[tokio::test]
    async fn an_episode_without_a_file_can_be_marked_and_the_mark_outlives_the_file() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let local = t::episode(&db, m, 1, 1, false).await;
        let listed = t::provider_episode(&db, m, 1, 2, "Only listed").await;

        // never downloaded, and it can be marked
        assert_eq!(set_episode_watched(&db, listed, true).await.unwrap(), m);
        assert_eq!(row(&db, listed).await.map(|r| r.0), Some(true));
        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        // the local counters describe what is on the disk: one episode there, none of it watched
        assert_eq!((card.watched_count, card.unwatched_count), (0, 1));
        counters_ok(&db).await;

        // the file turns up later: the mark was waiting for it
        t::file_for(&db, m, listed, 1, 2, 100).await;
        t::recompute(&db, m).await;
        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        assert_eq!((card.watched_count, card.unwatched_count), (1, 1));
        counters_ok(&db).await;

        // the file goes away (the drive is unplugged): the mark stays, and so does the episode
        sqlx::query("UPDATE file_entries SET status = 'missing' WHERE episode_id = ?")
            .bind(listed)
            .execute(db.pool())
            .await
            .unwrap();
        t::recompute(&db, m).await;
        assert_eq!(row(&db, listed).await.map(|r| r.0), Some(true));
        // ... even when a re-match has made the provider forget it and housekeeping looks for leftovers
        let mut conn = db.begin().await.unwrap();
        crate::database::repo::episodes::clear_provider_metadata(&mut conn, m, &[])
            .await
            .unwrap();
        crate::database::repo::episodes::prune_orphans(&mut conn, m)
            .await
            .unwrap();
        conn.commit().await.unwrap();
        let still: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM episodes WHERE id = ?")
            .bind(listed)
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(still, 1, "an episode with a mark on it is not pruned");
        assert_eq!(
            row(&db, listed).await.map(|r| r.0),
            Some(true),
            "not forgotten"
        );
        let card = media::card(db.pool(), m).await.unwrap().unwrap();
        assert_eq!((card.watched_count, card.unwatched_count), (0, 1));
        counters_ok(&db).await;

        // and it can be taken back like any other
        assert_eq!(set_episode_watched(&db, listed, false).await.unwrap(), m);
        assert!(row(&db, listed).await.is_none());
        assert!(row(&db, local).await.is_none());
    }

    #[tokio::test]
    async fn episodes_that_have_not_aired_are_left_out_of_a_bulk_change_but_can_be_marked_by_hand()
    {
        let db = t::db().await;
        let m = t::media(&db, "Airing", None, Category::Series).await;
        let aired = t::provider_episode(&db, m, 1, 1, "Out").await;
        let unknown = t::provider_episode(&db, m, 1, 2, "No date").await;
        let future = t::provider_episode(&db, m, 1, 3, "Next week").await;
        let leaked = t::episode(&db, m, 1, 4, false).await;
        for (id, date) in [
            (aired, Some("2020-05-01")),
            (unknown, None),
            (future, Some("2099-01-01")),
            (leaked, Some("2099-01-01")),
        ] {
            sqlx::query("UPDATE episodes SET air_date = ? WHERE id = ?")
                .bind(date)
                .bind(id)
                .execute(db.pool())
                .await
                .unwrap();
        }
        assert_eq!(set_media_watched(&db, m, Some(1), true).await.unwrap(), 3);
        assert_eq!(
            watched_of(&db, &[aired, unknown, future, leaked]).await,
            [true, true, false, true],
            "the future one waits; one with a file counts whatever its date says"
        );
        // by hand it can be marked all the same
        set_episode_watched(&db, future, true).await.unwrap();
        assert_eq!(row(&db, future).await.map(|r| r.0), Some(true));
        counters_ok(&db).await;
    }

    #[tokio::test]
    async fn favourites_are_toggled_idempotently() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        set_favorite(&db, m, true).await.unwrap();
        set_favorite(&db, m, true).await.unwrap();
        assert!(media::card(db.pool(), m).await.unwrap().unwrap().favorite);
        set_favorite(&db, m, false).await.unwrap();
        set_favorite(&db, m, false).await.unwrap();
        assert!(!media::card(db.pool(), m).await.unwrap().unwrap().favorite);
        assert!(matches!(
            set_favorite(&db, 99, true).await,
            Err(NoirError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn the_play_button_knows_where_to_continue() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let mut conn = db.pool().acquire().await.unwrap();
        assert!(
            resume_target(&mut conn, m).await.unwrap().is_none(),
            "no episodes, nothing to play"
        );
        drop(conn);
        let e1 = t::episode(&db, m, 1, 1, false).await;
        let e2 = t::episode(&db, m, 1, 2, false).await;
        let e3 = t::episode(&db, m, 1, 3, false).await;
        t::provider_episode(&db, m, 1, 4, "Not on disk").await;
        // the provider's runtime is an INTEGER column; it must still decode as a duration
        sqlx::query("UPDATE episodes SET duration_seconds = 1320 WHERE id = ?")
            .bind(e1)
            .execute(db.pool())
            .await
            .unwrap();

        let target = |db: Db| async move {
            let mut c = db.pool().acquire().await.unwrap();
            resume_target(&mut c, m).await.unwrap().unwrap()
        };
        // nothing watched: start
        let t0 = target(db.clone()).await;
        assert_eq!(
            (t0.kind, t0.episode.episode_id, t0.position_seconds),
            (ResumeKind::Start, e1, 0.0)
        );
        assert_eq!(t0.duration_seconds, Some(1320.0));
        // a partial episode wins over everything
        report_progress(&db, e2, 300.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        let t1 = target(db.clone()).await;
        assert_eq!(
            (t1.kind, t1.episode.episode_id, t1.position_seconds),
            (ResumeKind::Resume, e2, 300.0)
        );
        assert!((t1.percent - 25.0).abs() < 0.01);
        // finishing it moves on to the next
        report_progress(&db, e2, 1200.0, Some(1200.0), 90, true)
            .await
            .unwrap();
        let t2 = target(db.clone()).await;
        assert_eq!((t2.kind, t2.episode.episode_id), (ResumeKind::Next, e3));
        // watched out of order: continue after the one watched last, skipping watched ones
        set_episode_watched(&db, e3, true).await.unwrap();
        let t3 = target(db.clone()).await;
        assert_eq!(
            (t3.kind, t3.episode.episode_id),
            (ResumeKind::Next, e1),
            "wraps around to what is still unwatched"
        );
        // everything watched: begin again
        set_episode_watched(&db, e1, true).await.unwrap();
        let t4 = target(db.clone()).await;
        assert_eq!((t4.kind, t4.episode.episode_id), (ResumeKind::Restart, e1));
    }

    #[tokio::test]
    async fn continue_watching_lists_started_unfinished_items_most_recent_first() {
        let db = t::db().await;
        let started = t::media(&db, "Started", None, Category::Series).await;
        let s1 = t::episode(&db, started, 1, 1, false).await;
        t::episode(&db, started, 1, 2, false).await;
        let partial_movie = t::media(&db, "Movie", Some(2020), Category::Movie).await;
        let mv = t::episode(&db, partial_movie, 1, 1, false).await;
        let finished = t::media(&db, "Finished", None, Category::Series).await;
        t::episode(&db, finished, 1, 1, true).await;
        let untouched = t::media(&db, "Untouched", None, Category::Series).await;
        t::episode(&db, untouched, 1, 1, false).await;

        report_progress(&db, s1, 1200.0, Some(1200.0), 90, true)
            .await
            .unwrap();
        // make the ordering deterministic regardless of the clock resolution
        sqlx::query("UPDATE watch_progress SET last_watched_at = last_watched_at - 100 WHERE episode_id = ?")
            .bind(s1)
            .execute(db.pool())
            .await
            .unwrap();
        report_progress(&db, mv, 600.0, Some(7200.0), 90, false)
            .await
            .unwrap();

        let items = continue_watching(&db, 10).await.unwrap();
        let view: Vec<_> = items
            .iter()
            .map(|i| (i.media.title.as_str(), i.target.kind))
            .collect();
        assert_eq!(
            view,
            vec![("Movie", ResumeKind::Resume), ("Started", ResumeKind::Next)]
        );
        assert_eq!(continue_watching(&db, 1).await.unwrap().len(), 1);

        // an item whose files are gone is not offered
        sqlx::query("UPDATE media_items SET missing_on_disk = 1 WHERE id = ?")
            .bind(partial_movie)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(continue_watching(&db, 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn history_ignores_blips_and_records_real_sessions() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e = t::episode(&db, m, 1, 1, false).await;
        record_history(&db, e, 1, 0.0, 2.0, Some(1200.0), false)
            .await
            .unwrap();
        record_history(&db, e, 1, 0.0, 600.0, Some(1200.0), false)
            .await
            .unwrap();
        record_history(&db, e, 1, 0.0, 1200.0, Some(1200.0), true)
            .await
            .unwrap();
        record_history(&db, 999, 1, 0.0, 600.0, None, false)
            .await
            .unwrap();
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM watch_history")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(n, 2);
    }
}
