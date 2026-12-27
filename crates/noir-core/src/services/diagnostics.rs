//! What NOIR knows about a title and its seasons, written to the log for whoever is developing NOIR.
//!
//! None of it is in the interface: a viewer has no use for entry numbers, for the way a season was matched or
//! for when a provider was last asked. In a development build (what `tauri dev` runs) the page reports which
//! title or season is on screen and this module writes one structured event for it, a line of `key=value`
//! fields that `grep`, `jq`-style tools and the log file can all read. In a release build all of it is
//! compiled out: it prints nothing, writes nothing and costs nothing.

use crate::database::Db;
use crate::errors::Result;

/// Reports that a title (`season: None`) or one of its seasons is on screen.
///
/// The same view reported again, which is what every refetch of the page does, writes nothing: an event is
/// written only when what it says differs from the one before.
pub async fn log_view(db: &Db, media_id: i64, season: Option<i32>) -> Result<()> {
    #[cfg(debug_assertions)]
    {
        imp::log_view(db, media_id, season).await
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (db, media_id, season);
        Ok(())
    }
}

#[cfg(debug_assertions)]
mod imp {
    use std::sync::Mutex;

    use super::*;
    use crate::models::MediaDetails;
    use crate::services::query;
    use crate::util::now_secs;

    /// What was written last, to leave out a repeat.
    static LAST: Mutex<Option<String>> = Mutex::new(None);

    pub async fn log_view(db: &Db, media_id: i64, season: Option<i32>) -> Result<()> {
        let d = query::details(db, media_id).await?;
        let now = now_secs();
        match season {
            None => series(&d, now),
            Some(n) => self::season(&d, n, now),
        }
        Ok(())
    }

    fn once(key: String, write: impl FnOnce()) {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() != Some(key.as_str()) {
            *last = Some(key);
            write();
        }
    }

    fn ago(then: Option<i64>, now: i64) -> String {
        match then {
            Some(t) if t > 0 => format!("{}s", (now - t).max(0)),
            _ => "never".to_string(),
        }
    }

    fn series(d: &MediaDetails, now: i64) {
        let s = &d.stats;
        let provider = d.provider.map(|p| p.as_str()).unwrap_or("none");
        let entry = d.external_id.as_deref().unwrap_or("none");
        let key = format!(
            "series|{}|{provider}|{entry}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}",
            d.card.id,
            d.card.metadata_state,
            d.last_metadata_refresh,
            d.seasons.len(),
            s.metadata.unwrap_or(0),
            s.local,
            s.watched,
            s.watched_off_disk,
            s.unwatched,
            d.fallback.is_some(),
        );
        once(key, || {
            tracing::info!(
                media_id = d.card.id,
                title = %d.card.title,
                category = ?d.card.category,
                scope = "series",
                provider,
                entry,
                match_state = ?d.card.metadata_state,
                last_refresh = ago(d.last_metadata_refresh, now),
                seasons = d.seasons.len(),
                listed = s.metadata.unwrap_or(0),
                on_disk = s.local,
                watched = s.watched,
                watched_off_disk = s.watched_off_disk,
                unwatched = s.unwatched,
                episode_fallback = d.fallback.is_some(),
                folder = %d.folder_path,
                "series on screen",
            );
        });
    }

    fn season(d: &MediaDetails, n: i32, now: i64) {
        let Some(s) = d.seasons.iter().find(|s| s.season == n) else {
            let key = format!("season|{}|{n}|none", d.card.id);
            once(key, || {
                tracing::info!(
                    media_id = d.card.id,
                    title = %d.card.title,
                    scope = "season",
                    season = n,
                    record = "none (the season exists only as files on the disk)",
                    "season on screen",
                );
            });
            return;
        };
        let provider = s.provider.map(|p| p.as_str()).unwrap_or("none");
        let entry = s.external_id.as_deref().unwrap_or("none");
        let st = &s.stats;
        let key = format!(
            "season|{}|{n}|{provider}|{entry}|{}|{:?}|{}|{}|{}|{}|{}",
            d.card.id,
            s.source_type.as_str(),
            s.metadata_updated_at,
            st.metadata.unwrap_or(0),
            st.local,
            st.watched,
            st.watched_off_disk,
            st.unwatched,
        );
        once(key, || {
            tracing::info!(
                media_id = d.card.id,
                title = %d.card.title,
                scope = "season",
                season = n,
                season_title = s.title.as_deref().unwrap_or(""),
                provider,
                entry,
                source = s.source_type.as_str(),
                last_checked = ago(s.metadata_updated_at, now),
                has_poster = s.poster.is_some(),
                has_overview = s.overview.is_some(),
                listed = st.metadata.unwrap_or(0),
                on_disk = st.local,
                watched = st.watched,
                watched_off_disk = st.watched_off_disk,
                unwatched = st.unwatched,
                "season on screen",
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Category;
    use crate::testutil as t;

    #[tokio::test]
    async fn reporting_a_view_never_fails_and_never_changes_anything() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        t::episode(&db, m, 1, 1, false).await;
        let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watch_progress")
            .fetch_one(db.pool())
            .await
            .unwrap();
        log_view(&db, m, None).await.unwrap();
        log_view(&db, m, Some(1)).await.unwrap();
        // a season the title only has as files, and one it does not have at all
        log_view(&db, m, Some(7)).await.unwrap();
        let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watch_progress")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(before, after);
        // a title that is not there is the same error as everywhere else
        #[cfg(debug_assertions)]
        assert!(log_view(&db, 999, None).await.is_err());
    }
}
