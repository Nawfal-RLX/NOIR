//! The read side of the library: listing, searching, item details and the
//! Home shelves. Nothing in here writes, and nothing talks to a provider; it only
//! turns what is stored into the shapes the UI renders.
//!
//! The counters shown on a card are kept strictly apart, because they answer
//! different questions: what the provider says exists (`metadata_episode_count`),
//! what is on disk (`local_episode_count`), and how much of that has been watched
//! (`watched_count`) or not (`unwatched_count`).

use std::collections::HashMap;

use sqlx::{QueryBuilder, Row, Sqlite};

use crate::database::repo::media::{self, CardRow, CARD_SELECT, IN_PROGRESS_SQL};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::library::discovery;
use crate::models::{
    Category, EpisodeDto, EpisodeRef, EpisodeStats, HeroItem, HomeData, LibraryCounts, MediaCard,
    MediaDetails, MediaPage, MediaQuery, NewEpisodesItem, Provider, RelatedMedia, SearchHit,
    SeasonDto, SeasonSource, SortDir, SortKey, UnassignedFile, WatchFilter,
};
use crate::services::watch;
use crate::util::{normalize_title, now_secs, parse_json_string_array};

/// "Recently added" means added within this window.
pub const RECENT_WINDOW_SECS: i64 = 30 * 24 * 3600;
/// Upper bound for one page; the UI virtualises, so this is only a safety net.
const MAX_PAGE: u32 = 20_000;

const NEEDS_REVIEW_SQL: &str =
    "m.metadata_state IN ('ambiguous', 'not_found', 'error', 'needs_credentials')";

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

/// Splits free text into the tokens a search matches against `search_text`.
/// `search_text` only contains normalised words, so the tokens are normalised the
/// same way (case, accents and punctuation never matter).
pub fn search_tokens(text: &str) -> Vec<String> {
    normalize_title(text)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn like_escape(token: &str) -> String {
    let mut out = String::with_capacity(token.len() + 2);
    for c in token.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn push_filters(qb: &mut QueryBuilder<'_, Sqlite>, q: &MediaQuery, now: i64) {
    qb.push(" WHERE 1 = 1");
    if !q.categories.is_empty() {
        qb.push(" AND m.category IN (");
        let mut sep = qb.separated(", ");
        for c in &q.categories {
            sep.push_bind(c.as_str());
        }
        sep.push_unseparated(")");
    }
    if let Some(text) = q.search.as_deref() {
        for token in search_tokens(text) {
            qb.push(" AND m.search_text LIKE ");
            qb.push_bind(format!("%{}%", like_escape(&token)));
            qb.push(" ESCAPE '\\'");
        }
    }
    if q.favorites_only {
        qb.push(" AND fav.media_item_id IS NOT NULL");
    }
    match q.watch {
        WatchFilter::All => {}
        WatchFilter::Watched => {
            qb.push(
                " AND m.local_episode_count > 0 AND m.watched_local_count >= m.local_episode_count",
            );
        }
        WatchFilter::Unwatched => {
            qb.push(" AND m.local_episode_count > m.watched_local_count");
        }
        WatchFilter::InProgress => {
            qb.push(" AND ");
            qb.push(IN_PROGRESS_SQL);
        }
    }
    if q.recently_added {
        qb.push(" AND m.created_at >= ");
        qb.push_bind(now - RECENT_WINDOW_SECS);
    }
    if q.missing_only {
        // none of the item is on disk any more, or at least one of its files has gone missing
        qb.push(format!(
            " AND (m.missing_on_disk = 1 OR EXISTS (SELECT 1 FROM episodes e JOIN file_entries f ON {VANISHED_FILE} WHERE e.media_item_id = m.id))"
        ));
    }
    match q.has_local {
        Some(true) => {
            qb.push(" AND m.local_episode_count > 0");
        }
        Some(false) => {
            qb.push(" AND m.local_episode_count = 0");
        }
        None => {}
    }
    if q.needs_review {
        qb.push(" AND ");
        qb.push(NEEDS_REVIEW_SQL);
    }
}

/// The natural direction of a sort key when the caller does not choose one:
/// titles read A-Z, everything else starts with the most/newest.
fn default_dir(sort: SortKey) -> SortDir {
    match sort {
        SortKey::Title => SortDir::Asc,
        _ => SortDir::Desc,
    }
}

fn order_clause(sort: SortKey, dir: Option<SortDir>) -> String {
    let dir = match dir.unwrap_or_else(|| default_dir(sort)) {
        SortDir::Asc => "ASC",
        SortDir::Desc => "DESC",
    };
    // items without a value (no rating yet, never watched) always sink to the bottom
    let nulls_last = |expr: &str| format!("({expr} IS NULL), {expr} {dir}");
    let primary = match sort {
        SortKey::Title => format!("m.normalized_title {dir}"),
        SortKey::Year => nulls_last("COALESCE(m.release_year, m.folder_year)"),
        SortKey::Rating => nulls_last("m.rating"),
        SortKey::RecentlyAdded => format!("m.created_at {dir}"),
        SortKey::RecentlyWatched => nulls_last("m.last_watched_at"),
        SortKey::Unwatched => format!("(m.local_episode_count - m.watched_local_count) {dir}"),
    };
    format!("{primary}, m.normalized_title ASC, m.id ASC")
}

/// One page of the library for a filter/sort combination, plus the total number of
/// matches so the UI can size its scroll area.
pub async fn list_media(db: &Db, query: &MediaQuery) -> Result<MediaPage> {
    let now = now_secs();
    let mut qb = QueryBuilder::<Sqlite>::new(CARD_SELECT);
    push_filters(&mut qb, query, now);
    qb.push(" ORDER BY ");
    qb.push(order_clause(query.sort, query.dir));
    let limit = query.limit.unwrap_or(MAX_PAGE).min(MAX_PAGE);
    qb.push(" LIMIT ");
    qb.push_bind(i64::from(limit));
    qb.push(" OFFSET ");
    qb.push_bind(i64::from(query.offset.unwrap_or(0)));
    let rows = qb.build_query_as::<CardRow>().fetch_all(db.pool()).await?;

    let mut count = QueryBuilder::<Sqlite>::new(
        "SELECT COUNT(*) FROM media_items m LEFT JOIN favorites fav ON fav.media_item_id = m.id",
    );
    push_filters(&mut count, query, now);
    let total: i64 = count.build_query_scalar().fetch_one(db.pool()).await?;

    Ok(MediaPage {
        items: rows.into_iter().map(CardRow::into_card).collect(),
        total: total.max(0) as u32,
    })
}

/// Numbers for the sidebar badges and the Home header.
pub async fn counts(db: &Db) -> Result<LibraryCounts> {
    let now = now_secs();
    let row = sqlx::query(&format!(
        "SELECT COUNT(*) AS total,
                COALESCE(SUM(m.category = 'movie'), 0) AS movies,
                COALESCE(SUM(m.category = 'series'), 0) AS series,
                COALESCE(SUM(m.category = 'anime'), 0) AS anime,
                COALESCE(SUM(m.category = 'anime-movie'), 0) AS anime_movies,
                COALESCE(SUM(fav.media_item_id IS NOT NULL), 0) AS favorites,
                COALESCE(SUM(m.created_at >= ?1 AND m.local_episode_count > 0), 0) AS recent,
                COALESCE(SUM(m.new_local_count > 0), 0) AS new_episodes,
                COALESCE(SUM({NEEDS_REVIEW_SQL}), 0) AS review,
                COALESCE(SUM(m.missing_on_disk = 1), 0) AS missing
           FROM media_items m LEFT JOIN favorites fav ON fav.media_item_id = m.id"
    ))
    .bind(now - RECENT_WINDOW_SECS)
    .fetch_one(db.pool())
    .await?;
    let n = |col: &str| row.get::<i64, _>(col).max(0) as u32;
    Ok(LibraryCounts {
        all: n("total"),
        movies: n("movies"),
        series: n("series"),
        anime: n("anime"),
        anime_movies: n("anime_movies"),
        favorites: n("favorites"),
        continue_watching: watch::continue_watching(db, 200).await?.len() as u32,
        recently_added: n("recent"),
        new_episodes: n("new_episodes"),
        needs_review: n("review"),
        pending_discoveries: discovery::pending_count(db).await?,
        missing: n("missing"),
    })
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Global search: library items first (exact title, then prefix, then anywhere in
/// the title or any alternative title), followed by items that matched only
/// through the title of one of their episodes.
pub async fn search(db: &Db, text: &str, limit: u32) -> Result<Vec<SearchHit>> {
    let tokens = search_tokens(text);
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 200);
    let phrase = tokens.join(" ");

    let mut qb = QueryBuilder::<Sqlite>::new(CARD_SELECT);
    qb.push(" WHERE 1 = 1");
    for token in &tokens {
        qb.push(" AND m.search_text LIKE ");
        qb.push_bind(format!("%{}%", like_escape(token)));
        qb.push(" ESCAPE '\\'");
    }
    qb.push(" ORDER BY CASE WHEN m.normalized_title = ");
    qb.push_bind(phrase.clone());
    qb.push(" THEN 0 WHEN m.normalized_title LIKE ");
    qb.push_bind(format!("{}%", like_escape(&phrase)));
    qb.push(" ESCAPE '\\' THEN 1 WHEN m.normalized_title LIKE ");
    qb.push_bind(format!("%{}%", like_escape(&phrase)));
    qb.push(" ESCAPE '\\' THEN 2 ELSE 3 END, m.missing_on_disk ASC, m.normalized_title ASC, m.id ASC LIMIT ");
    qb.push_bind(i64::from(limit));
    let rows = qb.build_query_as::<CardRow>().fetch_all(db.pool()).await?;
    let mut hits: Vec<SearchHit> = rows
        .into_iter()
        .map(|r| SearchHit {
            media: r.into_card(),
            episode: None,
        })
        .collect();

    // Episode titles: one hit per item, only for items that are not listed yet.
    let room = (limit as usize).saturating_sub(hits.len());
    if room > 0 {
        let mut eq = QueryBuilder::<Sqlite>::new(
            "SELECT e.media_item_id, e.id, e.season_number, e.episode_number, e.title
               FROM episodes e JOIN media_items m ON m.id = e.media_item_id
              WHERE e.title_norm IS NOT NULL",
        );
        for token in &tokens {
            eq.push(" AND e.title_norm LIKE ");
            eq.push_bind(format!("%{}%", like_escape(token)));
            eq.push(" ESCAPE '\\'");
        }
        eq.push(" ORDER BY m.normalized_title, e.season_number, e.episode_number LIMIT 400");
        let episode_rows = eq.build().fetch_all(db.pool()).await?;
        let mut seen: std::collections::HashSet<i64> = hits.iter().map(|h| h.media.id).collect();
        for r in episode_rows {
            if hits.len() >= limit as usize {
                break;
            }
            let media_id: i64 = r.get("media_item_id");
            if !seen.insert(media_id) {
                continue;
            }
            let Some(card) = media::card(db.pool(), media_id).await? else {
                continue;
            };
            hits.push(SearchHit {
                media: card,
                episode: Some(EpisodeRef {
                    episode_id: r.get("id"),
                    season: r.get::<i64, _>("season_number") as i32,
                    number: r.get::<i64, _>("episode_number") as i32,
                    title: r.get("title"),
                }),
            });
        }
    }
    Ok(hits)
}

// ---------------------------------------------------------------------------
// Episodes, seasons and files
// ---------------------------------------------------------------------------

const AVAILABLE_FILE: &str = "f.episode_id = e.id AND f.status = 'present' AND f.role = 'episode'";
const VANISHED_FILE: &str = "f.episode_id = e.id AND f.status = 'missing' AND f.role = 'episode'";

/// Every logical episode of an item: the ones on disk, the ones only a provider
/// knows about (shown as "not in your library") and the ones whose files vanished.
pub async fn episodes(db: &Db, media_id: i64) -> Result<Vec<EpisodeDto>> {
    let sql = format!(
        "SELECT e.id, e.media_item_id, e.season_number, e.episode_number, e.title, e.description, e.air_date,
                e.duration_seconds, e.still_cache_key, e.rating, e.vote_count, e.metadata_source, e.new_since,
                (SELECT COUNT(*) FROM file_entries f WHERE {AVAILABLE_FILE}) AS file_count,
                (SELECT MAX(f.parsed_episode_end) FROM file_entries f WHERE {AVAILABLE_FILE}) AS number_end,
                (SELECT COUNT(*) FROM file_entries f WHERE {VANISHED_FILE}) AS missing_count,
                (SELECT f.file_name FROM file_entries f WHERE {VANISHED_FILE}
                  ORDER BY f.last_seen_at DESC, f.id DESC LIMIT 1) AS missing_name,
                pf.file_name AS file_name, pf.path AS file_path, pf.size AS file_size, pf.numbering AS numbering,
                wp.position_seconds AS position, CAST(wp.duration_seconds AS REAL) AS wp_duration,
                COALESCE(wp.watched, 0) AS watched, wp.last_watched_at AS last_watched_at,
                COALESCE(wp.play_count, 0) AS play_count
           FROM episodes e
           LEFT JOIN file_entries pf ON pf.id = (
                SELECT f.id FROM file_entries f WHERE {AVAILABLE_FILE} ORDER BY f.first_seen_at, f.id LIMIT 1)
           LEFT JOIN watch_progress wp ON wp.episode_id = e.id
          WHERE e.media_item_id = ?
          ORDER BY e.season_number, e.episode_number"
    );
    let rows = sqlx::query(&sql)
        .bind(media_id)
        .fetch_all(db.pool())
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let file_count = r.get::<i64, _>("file_count").max(0) as u32;
        let available = file_count > 0;
        let watched: bool = r.get("watched");
        let position: Option<f64> = r.get("position");
        let wp_duration: Option<f64> = r.get("wp_duration");
        let runtime: Option<i64> = r.get("duration_seconds");
        let duration = wp_duration.or(runtime.map(|d| d as f64));
        let position = position.unwrap_or(0.0);
        let percent = if watched {
            100.0
        } else {
            duration
                .filter(|d| *d > 0.0)
                .map(|d| (position / d * 100.0).clamp(0.0, 100.0) as f32)
                .unwrap_or(0.0)
        };
        out.push(EpisodeDto {
            id: r.get("id"),
            media_id: r.get("media_item_id"),
            season: r.get::<i64, _>("season_number") as i32,
            number: r.get::<i64, _>("episode_number") as i32,
            number_end: r.get::<Option<i64>, _>("number_end").map(|n| n as i32),
            title: r.get("title"),
            description: r.get("description"),
            air_date: r.get("air_date"),
            duration_seconds: runtime.map(|d| d as i32),
            still: r.get("still_cache_key"),
            rating: r.get("rating"),
            vote_count: r
                .get::<Option<i64>, _>("vote_count")
                .map(|n| n.max(0) as u32),
            metadata_source: r.get("metadata_source"),
            available,
            file_count,
            file_name: r.get("file_name"),
            file_path: r.get("file_path"),
            file_size: r.get("file_size"),
            missing_files: r.get::<i64, _>("missing_count").max(0) as u32,
            missing_file_name: r.get("missing_name"),
            numbering: r
                .get::<Option<String>, _>("numbering")
                .unwrap_or_else(|| "none".into()),
            progress: crate::models::EpisodeProgress {
                position_seconds: position,
                duration_seconds: duration,
                watched,
                percent,
                last_watched_at: r.get("last_watched_at"),
                play_count: r.get::<i64, _>("play_count").max(0) as u32,
            },
            is_new: available && !watched && r.get::<Option<i64>, _>("new_since").is_some(),
        });
    }
    Ok(out)
}

/// Seasons the provider lists and seasons that exist only locally. Each carries its *own* record (what
/// the provider says about that season, `None` where it says nothing) and its own metadata / on disk /
/// watched / unwatched numbers. Choosing a season on the details page reads this and nothing else.
pub async fn seasons(db: &Db, media_id: i64) -> Result<Vec<SeasonDto>> {
    let sql = format!(
        "WITH local AS (
            SELECT e.season_number AS season,
                   COUNT(*) AS local_count,
                   COALESCE(SUM(COALESCE(wp.watched, 0)), 0) AS watched_count
              FROM episodes e LEFT JOIN watch_progress wp ON wp.episode_id = e.id
             WHERE e.media_item_id = ?1
               AND EXISTS (SELECT 1 FROM file_entries f WHERE {AVAILABLE_FILE})
             GROUP BY e.season_number
         ), listed AS (
            SELECT e.season_number AS season, COUNT(*) AS listed_count
              FROM episodes e
             WHERE e.media_item_id = ?1 AND e.metadata_source IS NOT NULL
             GROUP BY e.season_number
         ), elsewhere AS (
            -- marked watched, no file on the disk: seen, but not something to play
            SELECT e.season_number AS season, COUNT(*) AS off_count
              FROM episodes e JOIN watch_progress wp ON wp.episode_id = e.id AND wp.watched = 1
             WHERE e.media_item_id = ?1
               AND NOT EXISTS (SELECT 1 FROM file_entries f WHERE {AVAILABLE_FILE})
             GROUP BY e.season_number
         ), known AS (
            SELECT season_number AS season FROM seasons WHERE media_item_id = ?1
            UNION SELECT season FROM local
            UNION SELECT season FROM elsewhere
         )
         SELECT k.season AS season, s.title AS title, s.original_title AS original_title,
                s.overview AS overview, s.air_date AS air_date, s.release_year AS release_year,
                s.rating AS rating, s.vote_count AS vote_count,
                s.poster_cache_key AS poster, s.backdrop_cache_key AS backdrop,
                s.source AS source, s.external_id AS external_id, s.source_type AS source_type,
                s.metadata_updated_at AS metadata_updated_at, s.extra AS extra,
                COALESCE(s.metadata_episode_count, li.listed_count) AS metadata_count,
                COALESCE(l.local_count, 0) AS local_count, COALESCE(l.watched_count, 0) AS watched_count,
                COALESCE(w.off_count, 0) AS off_count
           FROM known k
           LEFT JOIN seasons s ON s.media_item_id = ?1 AND s.season_number = k.season
           LEFT JOIN local l ON l.season = k.season
           LEFT JOIN listed li ON li.season = k.season
           LEFT JOIN elsewhere w ON w.season = k.season
          ORDER BY k.season"
    );
    let rows = sqlx::query(&sql)
        .bind(media_id)
        .fetch_all(db.pool())
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let local = r.get::<i64, _>("local_count").max(0) as u32;
            let watched = (r.get::<i64, _>("watched_count").max(0) as u32).min(local);
            SeasonDto {
                season: r.get::<i64, _>("season") as i32,
                title: r.get("title"),
                original_title: r.get("original_title"),
                overview: r.get("overview"),
                air_date: r.get("air_date"),
                release_year: r.get::<Option<i64>, _>("release_year").map(|y| y as i32),
                rating: r.get("rating"),
                vote_count: r
                    .get::<Option<i64>, _>("vote_count")
                    .map(|n| n.max(0) as u32),
                poster: r.get("poster"),
                backdrop: r.get("backdrop"),
                provider: r
                    .get::<Option<String>, _>("source")
                    .as_deref()
                    .and_then(Provider::parse),
                external_id: r.get("external_id"),
                source_type: r
                    .get::<Option<String>, _>("source_type")
                    .as_deref()
                    .map(SeasonSource::parse)
                    .unwrap_or_default(),
                metadata_updated_at: r.get("metadata_updated_at"),
                extra: r
                    .get::<Option<String>, _>("extra")
                    .and_then(|j| serde_json::from_str(&j).ok())
                    .unwrap_or_default(),
                stats: EpisodeStats {
                    metadata: r
                        .get::<Option<i64>, _>("metadata_count")
                        .map(|n| n.max(0) as u32),
                    local,
                    watched,
                    unwatched: local - watched,
                    watched_off_disk: r.get::<i64, _>("off_count").max(0) as u32,
                },
            }
        })
        .collect())
}

/// Files that are on disk but not tied to an episode: either the parser could not
/// tell which episode they are (role `episode`) or they were classified as extras.
/// The details page lets the user assign them.
pub async fn unassigned_files(db: &Db, media_id: i64) -> Result<Vec<UnassignedFile>> {
    let rows = sqlx::query(
        "SELECT id, file_name, rel_path, size, parsed_season, parsed_episode, role
           FROM file_entries
          WHERE media_item_id = ? AND status = 'present' AND episode_id IS NULL
          ORDER BY role, rel_path",
    )
    .bind(media_id)
    .fetch_all(db.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| UnassignedFile {
            file_id: r.get("id"),
            file_name: r.get("file_name"),
            rel_path: r.get("rel_path"),
            size: r.get("size"),
            suggested_season: r.get::<Option<i64>, _>("parsed_season").map(|n| n as i32),
            suggested_episode: r.get::<Option<i64>, _>("parsed_episode").map(|n| n as i32),
            role: r.get("role"),
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Details
// ---------------------------------------------------------------------------

/// Links "related titles" to the local library when the related title is matched
/// to one of the user's own items (same provider and external id).
async fn link_related(db: &Db, related: &mut [RelatedMedia]) -> Result<()> {
    if related.is_empty() {
        return Ok(());
    }
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, metadata_provider, external_metadata_id FROM media_items
          WHERE metadata_provider IS NOT NULL AND external_metadata_id IS NOT NULL",
    )
    .fetch_all(db.pool())
    .await?;
    let by_key: HashMap<(String, String), i64> = rows
        .into_iter()
        .map(|(id, provider, ext)| ((provider, ext), id))
        .collect();
    for r in related {
        r.library_id = by_key
            .get(&(r.provider.as_str().to_string(), r.external_id.clone()))
            .copied();
    }
    Ok(())
}

pub async fn details(db: &Db, media_id: i64) -> Result<MediaDetails> {
    let row = media::get(db.pool(), media_id)
        .await?
        .ok_or_else(|| NoirError::not_found("library item"))?;
    let card = media::card(db.pool(), media_id)
        .await?
        .ok_or_else(|| NoirError::not_found("library item"))?;
    let extra = row.extra();
    let category: Category = row.category;

    let seasons = if category.is_movie() {
        Vec::new()
    } else {
        seasons(db, media_id).await?
    };
    let resume = {
        let mut conn = db.pool().acquire().await?;
        watch::resume_target(&mut conn, media_id).await?
    };
    let unassigned: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM file_entries
          WHERE media_item_id = ? AND status = 'present' AND role = 'episode' AND episode_id IS NULL",
    )
    .bind(media_id)
    .fetch_one(db.pool())
    .await?;

    let watched_off_disk: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM episodes e JOIN watch_progress wp ON wp.episode_id = e.id AND wp.watched = 1
          WHERE e.media_item_id = ? AND NOT EXISTS (SELECT 1 FROM file_entries f WHERE {AVAILABLE_FILE})"
    ))
    .bind(media_id)
    .fetch_one(db.pool())
    .await?;

    let mut related = extra.related.clone();
    link_related(db, &mut related).await?;

    let state = row.state();
    let candidates_available = !extra.candidates.is_empty()
        || matches!(
            state,
            crate::models::MetadataState::Ambiguous
                | crate::models::MetadataState::NotFound
                | crate::models::MetadataState::Error
        );

    Ok(MediaDetails {
        stats: EpisodeStats {
            metadata: card.metadata_episode_count,
            local: card.local_episode_count,
            watched: card.watched_count,
            unwatched: card.unwatched_count,
            watched_off_disk: watched_off_disk.max(0) as u32,
        },
        folder_path: row.folder_path.clone(),
        folder_name: row.folder_name.clone(),
        folder_title: row.folder_title.clone(),
        description: row.description.clone(),
        genres: parse_json_string_array(&row.genres),
        tags: extra.tags.clone(),
        studios: extra.studios.clone(),
        title_english: extra.title_english.clone(),
        title_romaji: extra.title_romaji.clone(),
        title_native: extra.title_native.clone(),
        format: extra.format.clone(),
        status: extra.status.clone(),
        season_label: extra.season_label.clone(),
        tagline: extra.tagline.clone(),
        runtime_minutes: row.runtime_minutes.map(|n| n.max(0) as u32),
        season_count: row.season_count.map(|n| n.max(0) as u32),
        popularity: row.popularity,
        vote_count: row.vote_count.map(|n| n.max(0) as u32),
        provider: row.metadata_provider.as_deref().and_then(Provider::parse),
        external_id: row.external_metadata_id.clone(),
        metadata_error: row.metadata_error.clone(),
        last_metadata_refresh: row.last_metadata_refresh,
        fallback: extra.fallback.clone(),
        related,
        seasons,
        resume,
        unassigned_files: unassigned.max(0) as u32,
        candidates_available,
        card,
    })
}

// ---------------------------------------------------------------------------
// Home
// ---------------------------------------------------------------------------

const HERO_COUNT: usize = 5;
const SHELF_LEN: u32 = 20;

async fn recent_cards(db: &Db, limit: u32) -> Result<Vec<MediaCard>> {
    media::cards(
        db.pool(),
        &format!(
            "WHERE m.missing_on_disk = 0 AND m.local_episode_count > 0
             ORDER BY m.created_at DESC, m.id DESC LIMIT {limit}"
        ),
    )
    .await
}

/// Items that gained unwatched episodes after they were first imported, newest
/// first, each with the latest of those episodes.
async fn new_episode_items(db: &Db, limit: u32) -> Result<Vec<NewEpisodesItem>> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT m.id FROM media_items m
          WHERE m.new_local_count > 0 AND m.missing_on_disk = 0
          ORDER BY (SELECT MAX(e.new_since) FROM episodes e WHERE e.media_item_id = m.id AND e.new_since IS NOT NULL) DESC, m.id DESC
          LIMIT ?",
    )
    .bind(i64::from(limit))
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for id in ids {
        let Some(card) = media::card(db.pool(), id).await? else {
            continue;
        };
        let latest = sqlx::query(&format!(
            "SELECT e.id, e.season_number, e.episode_number, e.title, e.new_since
               FROM episodes e LEFT JOIN watch_progress wp ON wp.episode_id = e.id
              WHERE e.media_item_id = ? AND e.new_since IS NOT NULL AND COALESCE(wp.watched, 0) = 0
                AND EXISTS (SELECT 1 FROM file_entries f WHERE {AVAILABLE_FILE})
              ORDER BY e.new_since DESC, e.season_number DESC, e.episode_number DESC LIMIT 1"
        ))
        .bind(id)
        .fetch_optional(db.pool())
        .await?;
        let Some(latest) = latest else {
            continue;
        };
        out.push(NewEpisodesItem {
            count: card.new_episode_count,
            added_at: latest
                .get::<Option<i64>, _>("new_since")
                .unwrap_or(card.added_at),
            latest: EpisodeRef {
                episode_id: latest.get("id"),
                season: latest.get::<i64, _>("season_number") as i32,
                number: latest.get::<i64, _>("episode_number") as i32,
                title: latest.get("title"),
            },
            media: card,
        });
    }
    Ok(out)
}

/// The featured carousel: what the user was watching, what arrived recently, and
/// the best rated titles with artwork. Only real items with real data qualify;
/// titles with a backdrop come first because the hero is a wide picture.
async fn hero_items(
    db: &Db,
    continuing: &[MediaCard],
    recent: &[MediaCard],
) -> Result<Vec<HeroItem>> {
    let mut picked: Vec<MediaCard> = Vec::new();
    let push = |card: &MediaCard, picked: &mut Vec<MediaCard>| {
        if picked.len() < HERO_COUNT
            && !card.missing_on_disk
            && card.local_episode_count > 0
            && !picked.iter().any(|p| p.id == card.id)
        {
            picked.push(card.clone());
        }
    };
    for c in continuing.iter().filter(|c| c.backdrop.is_some()).take(2) {
        push(c, &mut picked);
    }
    for c in recent.iter().filter(|c| c.backdrop.is_some()).take(3) {
        push(c, &mut picked);
    }
    if picked.len() < HERO_COUNT {
        let top = media::cards(
            db.pool(),
            &format!(
                "WHERE m.missing_on_disk = 0 AND m.local_episode_count > 0 AND m.backdrop_cache_key IS NOT NULL
                 ORDER BY (m.rating IS NULL), m.rating DESC, m.id DESC LIMIT {HERO_COUNT}"
            ),
        )
        .await?;
        for c in &top {
            push(c, &mut picked);
        }
    }
    if picked.is_empty() {
        // no artwork anywhere yet (fresh import, offline): feature what is there
        for c in recent.iter().take(3) {
            push(c, &mut picked);
        }
    }
    let mut out = Vec::new();
    for card in picked {
        let row = media::get(db.pool(), card.id).await?;
        let resume = {
            let mut conn = db.pool().acquire().await?;
            watch::resume_target(&mut conn, card.id).await?
        };
        out.push(HeroItem {
            description: row.as_ref().and_then(|r| r.description.clone()),
            genres: row
                .as_ref()
                .map(|r| parse_json_string_array(&r.genres))
                .unwrap_or_default(),
            resume,
            media: card,
        });
    }
    Ok(out)
}

pub async fn home(db: &Db) -> Result<HomeData> {
    let mut totals = counts(db).await?;
    let continue_watching = watch::continue_watching(db, 12).await?;
    let continuing: Vec<MediaCard> = continue_watching.iter().map(|c| c.media.clone()).collect();
    let recently_added = recent_cards(db, SHELF_LEN).await?;
    let heroes = hero_items(db, &continuing, &recently_added).await?;
    let new_episodes = new_episode_items(db, SHELF_LEN).await?;
    let favorites = media::cards(
        db.pool(),
        &format!(
            "WHERE fav.media_item_id IS NOT NULL AND m.missing_on_disk = 0
             ORDER BY fav.added_at DESC, m.id DESC LIMIT {SHELF_LEN}"
        ),
    )
    .await?;
    let recently_watched = media::cards(
        db.pool(),
        &format!(
            "WHERE m.last_watched_at IS NOT NULL AND m.missing_on_disk = 0 AND m.local_episode_count > 0
             ORDER BY m.last_watched_at DESC, m.id DESC LIMIT {SHELF_LEN}"
        ),
    )
    .await?;
    // the shelf is capped at 12; the badge must still agree with what it can show
    totals.continue_watching = totals.continue_watching.max(continue_watching.len() as u32);
    Ok(HomeData {
        counts: totals,
        heroes,
        continue_watching,
        recently_added,
        new_episodes,
        favorites,
        recently_watched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{MetadataState, ResumeKind};
    use crate::testutil as t;

    async fn set(db: &Db, id: i64, sql_set: &str) {
        sqlx::query(&format!("UPDATE media_items SET {sql_set} WHERE id = ?"))
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        media::rebuild_search_text(&mut conn, id).await.unwrap();
    }

    fn titles(page: &MediaPage) -> Vec<&str> {
        page.items.iter().map(|c| c.title.as_str()).collect()
    }

    /// A small library: two movies, a series (3 local episodes, 1 watched), an anime
    /// (2 local episodes, nothing watched) and an anime movie.
    struct Lib {
        db: Db,
        dune: i64,
        heat: i64,
        office: i64,
        naruto: i64,
        akira: i64,
    }

    async fn lib() -> Lib {
        let db = t::db().await;
        let dune = t::media(&db, "Dune", Some(2021), Category::Movie).await;
        t::episode(&db, dune, 1, 1, false).await;
        let heat = t::media(&db, "Heat", Some(1995), Category::Movie).await;
        t::episode(&db, heat, 1, 1, true).await;
        let office = t::media(&db, "The Office", None, Category::Series).await;
        t::episode(&db, office, 1, 1, true).await;
        t::episode(&db, office, 1, 2, false).await;
        t::episode(&db, office, 1, 3, false).await;
        let naruto = t::media(&db, "Naruto", None, Category::Anime).await;
        t::episode(&db, naruto, 1, 1, false).await;
        t::episode(&db, naruto, 1, 2, false).await;
        let akira = t::media(&db, "Akira", Some(1988), Category::AnimeMovie).await;
        t::episode(&db, akira, 1, 1, false).await;
        set(&db, dune, "rating = 8.0, release_year = 2021").await;
        set(&db, heat, "rating = 8.3, release_year = 1995").await;
        set(&db, office, "rating = 8.9").await;
        set(&db, naruto, "rating = 8.4").await;
        // make the creation order deterministic (older first)
        for (i, id) in [dune, heat, office, naruto, akira].into_iter().enumerate() {
            sqlx::query("UPDATE media_items SET created_at = ? WHERE id = ?")
                .bind(now_secs() - 1000 + i as i64 * 10)
                .bind(id)
                .execute(db.pool())
                .await
                .unwrap();
        }
        Lib {
            db,
            dune,
            heat,
            office,
            naruto,
            akira,
        }
    }

    #[tokio::test]
    async fn categories_filter_and_sort_by_title_by_default() {
        let l = lib().await;
        let all = list_media(&l.db, &MediaQuery::default()).await.unwrap();
        assert_eq!(all.total, 5);
        assert_eq!(
            titles(&all),
            ["Akira", "Dune", "Heat", "Naruto", "The Office"]
        );

        let q = MediaQuery {
            categories: vec![Category::Movie, Category::AnimeMovie],
            ..Default::default()
        };
        assert_eq!(
            titles(&list_media(&l.db, &q).await.unwrap()),
            ["Akira", "Dune", "Heat"]
        );
        let q = MediaQuery {
            categories: vec![Category::Anime],
            ..Default::default()
        };
        assert_eq!(titles(&list_media(&l.db, &q).await.unwrap()), ["Naruto"]);
    }

    #[tokio::test]
    async fn cards_keep_the_four_episode_numbers_apart() {
        let l = lib().await;
        // the provider knows 6 episodes of The Office season 1; three are on disk
        set(&l.db, l.office, "metadata_episode_count = 6").await;
        let page = list_media(&l.db, &MediaQuery::default()).await.unwrap();
        let office = page.items.iter().find(|c| c.id == l.office).unwrap();
        assert_eq!(office.metadata_episode_count, Some(6));
        assert_eq!(office.local_episode_count, 3);
        assert_eq!(office.watched_count, 1);
        assert_eq!(office.unwatched_count, 2);
        let naruto = page.items.iter().find(|c| c.id == l.naruto).unwrap();
        assert_eq!(
            naruto.metadata_episode_count, None,
            "no provider data is never invented"
        );
        assert_eq!((naruto.local_episode_count, naruto.watched_count), (2, 0));
    }

    #[tokio::test]
    async fn sorting_by_every_key_with_empty_values_last() {
        let l = lib().await;
        let sorted = |sort, dir| {
            let db = l.db.clone();
            async move {
                let q = MediaQuery {
                    sort,
                    dir,
                    ..Default::default()
                };
                let page = list_media(&db, &q).await.unwrap();
                page.items.into_iter().map(|c| c.title).collect::<Vec<_>>()
            }
        };
        assert_eq!(
            sorted(SortKey::Title, Some(SortDir::Desc)).await,
            ["The Office", "Naruto", "Heat", "Dune", "Akira"]
        );
        // newest year first; items without a year (series/anime) sink
        assert_eq!(
            sorted(SortKey::Year, None).await,
            ["Dune", "Heat", "Akira", "Naruto", "The Office"]
        );
        assert_eq!(
            sorted(SortKey::Year, Some(SortDir::Asc)).await,
            ["Akira", "Heat", "Dune", "Naruto", "The Office"]
        );
        // best rated first; the unrated anime movie is last in both directions
        assert_eq!(
            sorted(SortKey::Rating, None).await,
            ["The Office", "Naruto", "Heat", "Dune", "Akira"]
        );
        assert_eq!(
            sorted(SortKey::Rating, Some(SortDir::Asc)).await,
            ["Dune", "Heat", "Naruto", "The Office", "Akira"]
        );
        assert_eq!(
            sorted(SortKey::RecentlyAdded, None).await,
            ["Akira", "Naruto", "The Office", "Heat", "Dune"]
        );
        // only watched items have a date; Heat and The Office were both just watched
        let watched = sorted(SortKey::RecentlyWatched, None).await;
        assert_eq!(&watched[2..], ["Akira", "Dune", "Naruto"]);
        // most unwatched episodes first; The Office and Naruto tie on 2, so the title decides
        assert_eq!(
            sorted(SortKey::Unwatched, None).await,
            ["Naruto", "The Office", "Akira", "Dune", "Heat"]
        );
    }

    #[tokio::test]
    async fn watch_filters() {
        let l = lib().await;
        let run = |watch| {
            let db = l.db.clone();
            async move {
                let q = MediaQuery {
                    watch,
                    ..Default::default()
                };
                list_media(&db, &q)
                    .await
                    .unwrap()
                    .items
                    .into_iter()
                    .map(|c| c.title)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(run(WatchFilter::Watched).await, ["Heat"]);
        assert_eq!(
            run(WatchFilter::Unwatched).await,
            ["Akira", "Dune", "Naruto", "The Office"]
        );
        assert!(run(WatchFilter::InProgress).await.is_empty());
        let ep = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM episodes WHERE media_item_id = ? AND episode_number = 2",
        )
        .bind(l.naruto)
        .fetch_one(l.db.pool())
        .await
        .unwrap();
        watch::report_progress(&l.db, ep, 300.0, Some(1200.0), 90, false)
            .await
            .unwrap();
        assert_eq!(run(WatchFilter::InProgress).await, ["Naruto"]);
    }

    #[tokio::test]
    async fn favourites_missing_local_review_and_recent_filters() {
        let l = lib().await;
        watch::set_favorite(&l.db, l.dune, true).await.unwrap();
        watch::set_favorite(&l.db, l.akira, true).await.unwrap();
        let run = |q: MediaQuery| {
            let db = l.db.clone();
            async move {
                list_media(&db, &q)
                    .await
                    .unwrap()
                    .items
                    .into_iter()
                    .map(|c| c.title)
                    .collect::<Vec<_>>()
            }
        };
        let fav = MediaQuery {
            favorites_only: true,
            ..Default::default()
        };
        assert_eq!(run(fav.clone()).await, ["Akira", "Dune"]);
        let fav_movie = MediaQuery {
            categories: vec![Category::Movie],
            ..fav
        };
        assert_eq!(run(fav_movie).await, ["Dune"]);

        set(&l.db, l.heat, "missing_on_disk = 1").await;
        let missing = MediaQuery {
            missing_only: true,
            ..Default::default()
        };
        assert_eq!(run(missing.clone()).await, ["Heat"]);
        // one vanished file is enough to be listed, although the rest of the show is still there
        sqlx::query(
            "UPDATE file_entries SET status = 'missing'
              WHERE episode_id = (SELECT id FROM episodes WHERE media_item_id = ? AND episode_number = 2)",
        )
        .bind(l.office)
        .execute(l.db.pool())
        .await
        .unwrap();
        assert_eq!(run(missing.clone()).await, ["Heat", "The Office"]);
        // and it leaves the list when the file is back
        sqlx::query("UPDATE file_entries SET status = 'present' WHERE status = 'missing'")
            .execute(l.db.pool())
            .await
            .unwrap();
        assert_eq!(run(missing).await, ["Heat"]);

        set(&l.db, l.naruto, "metadata_state = 'ambiguous'").await;
        set(&l.db, l.office, "metadata_state = 'not_found'").await;
        set(&l.db, l.dune, "metadata_state = 'matched'").await;
        let review = MediaQuery {
            needs_review: true,
            ..Default::default()
        };
        assert_eq!(run(review).await, ["Naruto", "The Office"]);

        // an item with no local files at all (e.g. only provider data)
        let ghost = t::media(&l.db, "Ghost", None, Category::Series).await;
        t::provider_episode(&l.db, ghost, 1, 1, "Pilot").await;
        let local_only = MediaQuery {
            has_local: Some(true),
            ..Default::default()
        };
        assert_eq!(run(local_only).await.len(), 5);
        let no_local = MediaQuery {
            has_local: Some(false),
            ..Default::default()
        };
        assert_eq!(run(no_local).await, ["Ghost"]);

        // old items fall out of "recently added"
        sqlx::query("UPDATE media_items SET created_at = ? WHERE id = ?")
            .bind(now_secs() - RECENT_WINDOW_SECS - 100)
            .bind(l.dune)
            .execute(l.db.pool())
            .await
            .unwrap();
        let recent = MediaQuery {
            recently_added: true,
            ..Default::default()
        };
        let got = run(recent).await;
        assert!(!got.contains(&"Dune".to_string()) && got.contains(&"Akira".to_string()));
    }

    #[tokio::test]
    async fn paging_returns_the_total_and_slices() {
        let l = lib().await;
        let q = MediaQuery {
            limit: Some(2),
            offset: Some(1),
            ..Default::default()
        };
        let page = list_media(&l.db, &q).await.unwrap();
        assert_eq!(page.total, 5);
        assert_eq!(titles(&page), ["Dune", "Heat"]);
        let q = MediaQuery {
            limit: Some(10),
            offset: Some(4),
            ..Default::default()
        };
        assert_eq!(
            titles(&list_media(&l.db, &q).await.unwrap()),
            ["The Office"]
        );
        let q = MediaQuery {
            offset: Some(50),
            ..Default::default()
        };
        let page = list_media(&l.db, &q).await.unwrap();
        assert_eq!((page.items.len(), page.total), (0, 5));
    }

    #[tokio::test]
    async fn text_search_ignores_case_accents_punctuation_and_wildcards() {
        let l = lib().await;
        let run = |s: &str| {
            let db = l.db.clone();
            let q = MediaQuery {
                search: Some(s.to_string()),
                ..Default::default()
            };
            async move { titles_of(list_media(&db, &q).await.unwrap()) }
        };
        fn titles_of(p: MediaPage) -> Vec<String> {
            p.items.into_iter().map(|c| c.title).collect()
        }
        assert_eq!(run("DUNE").await, ["Dune"]);
        assert_eq!(run("  the   office ").await, ["The Office"]);
        assert_eq!(
            run("office the").await,
            ["The Office"],
            "word order does not matter"
        );
        assert_eq!(run("hea").await, ["Heat"]);
        assert!(run("matrix").await.is_empty());
        // wildcard characters are plain text, never patterns
        assert!(
            run("%").await.len() == 5,
            "punctuation-only text is no filter"
        );
        assert!(run("100%").await.is_empty());

        // alternative titles and genres are searchable
        set(
            &l.db,
            l.akira,
            "alt_titles = '[\"アキラ\",\"Katsuhiro Otomo\"]', genres = '[\"Cyberpunk\"]'",
        )
        .await;
        assert_eq!(run("otomo").await, ["Akira"]);
        assert_eq!(run("アキラ").await, ["Akira"]);
        assert_eq!(run("cyberpunk").await, ["Akira"]);
    }

    #[tokio::test]
    async fn counts_describe_the_library() {
        let l = lib().await;
        watch::set_favorite(&l.db, l.dune, true).await.unwrap();
        set(&l.db, l.naruto, "metadata_state = 'ambiguous'").await;
        let ep = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM episodes WHERE media_item_id = ? AND episode_number = 2",
        )
        .bind(l.office)
        .fetch_one(l.db.pool())
        .await
        .unwrap();
        watch::report_progress(&l.db, ep, 200.0, Some(1500.0), 90, false)
            .await
            .unwrap();
        // The Office got a new, unwatched episode after its first import
        sqlx::query(
            "UPDATE episodes SET new_since = ? WHERE media_item_id = ? AND episode_number = 3",
        )
        .bind(now_secs())
        .bind(l.office)
        .execute(l.db.pool())
        .await
        .unwrap();
        t::recompute(&l.db, l.office).await;

        let c = counts(&l.db).await.unwrap();
        assert_eq!(
            (c.all, c.movies, c.series, c.anime, c.anime_movies),
            (5, 2, 1, 1, 1)
        );
        assert_eq!((c.favorites, c.needs_review, c.new_episodes), (1, 1, 1));
        assert_eq!(c.recently_added, 5);
        assert_eq!(c.continue_watching, 1, "The Office is partway through");
        assert_eq!(c.pending_discoveries, 0);
        assert_eq!(c.missing, 0, "nothing is marked Files missing yet");

        set(&l.db, l.naruto, "missing_on_disk = 1").await;
        set(&l.db, l.dune, "missing_on_disk = 1").await;
        assert_eq!(
            counts(&l.db).await.unwrap().missing,
            2,
            "the Missing Media Manager's number"
        );
    }

    #[tokio::test]
    async fn search_ranks_titles_and_finds_episodes_by_their_titles() {
        let l = lib().await;
        let m2 = t::media(&l.db, "Dune: Part Two", Some(2024), Category::Movie).await;
        t::episode(&l.db, m2, 1, 1, false).await;
        let ghost = t::media(&l.db, "Dunesday", None, Category::Series).await;
        t::episode(&l.db, ghost, 1, 1, false).await;
        // an episode of The Office is called "Dunder Mifflin Infinity"
        sqlx::query("UPDATE episodes SET title = 'Dunder Mifflin Infinity', title_norm = 'dunder mifflin infinity' WHERE media_item_id = ? AND episode_number = 3")
            .bind(l.office)
            .execute(l.db.pool())
            .await
            .unwrap();

        let hits = search(&l.db, "dune", 10).await.unwrap();
        let view: Vec<_> = hits.iter().map(|h| h.media.title.as_str()).collect();
        assert_eq!(
            view,
            ["Dune", "Dune: Part Two", "Dunesday"],
            "exact, then prefix; ties by title"
        );
        assert!(hits.iter().all(|h| h.episode.is_none()));

        let hits = search(&l.db, "mifflin infinity", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].media.title, "The Office");
        let ep = hits[0].episode.as_ref().unwrap();
        assert_eq!(
            (ep.season, ep.number, ep.title.as_deref()),
            (1, 3, Some("Dunder Mifflin Infinity"))
        );

        // a title hit is not repeated as an episode hit; the limit is honoured
        assert_eq!(search(&l.db, "dune", 2).await.unwrap().len(), 2);
        assert!(search(&l.db, "!!", 10).await.unwrap().is_empty());
        assert!(search(&l.db, "nothing like it", 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn episode_lists_include_provider_only_and_missing_episodes() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        let e1 = t::episode(&db, m, 1, 1, true).await;
        let e2 = t::episode(&db, m, 1, 2, false).await;
        let e3 = t::provider_episode(&db, m, 1, 3, "Not on disk").await;
        let e4 = t::episode(&db, m, 2, 1, false).await;
        sqlx::query("UPDATE file_entries SET status = 'missing' WHERE episode_id = ?")
            .bind(e4)
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE episodes SET title = 'Pilot', description = 'It begins.', air_date = '2020-01-01', duration_seconds = 1320, metadata_source = 'tmdb', new_since = 5 WHERE id = ?")
            .bind(e2)
            .execute(db.pool())
            .await
            .unwrap();
        t::recompute(&db, m).await;
        watch::report_progress(&db, e2, 660.0, None, 90, false)
            .await
            .unwrap();

        let eps = episodes(&db, m).await.unwrap();
        let key: Vec<_> = eps
            .iter()
            .map(|e| (e.season, e.number, e.available))
            .collect();
        assert_eq!(
            key,
            [(1, 1, true), (1, 2, true), (1, 3, false), (2, 1, false)]
        );

        let first = &eps[0];
        assert_eq!(first.id, e1);
        assert!(first.progress.watched && first.progress.percent == 100.0);
        assert_eq!((first.file_count, first.numbering.as_str()), (1, "season"));
        assert!(first.file_name.as_deref().unwrap().starts_with("S01E01"));
        assert!(first.file_path.is_some() && first.file_size == Some(100));
        assert!(!first.is_new);

        let second = &eps[1];
        assert_eq!(second.title.as_deref(), Some("Pilot"));
        assert_eq!(second.description.as_deref(), Some("It begins."));
        assert_eq!(second.duration_seconds, Some(1320));
        assert_eq!(second.metadata_source.as_deref(), Some("tmdb"));
        assert!(second.is_new, "available, unwatched and flagged new");
        assert_eq!(second.progress.position_seconds, 660.0);
        assert_eq!(
            second.progress.duration_seconds,
            Some(1320.0),
            "falls back to the provider runtime"
        );
        assert!((second.progress.percent - 50.0).abs() < 0.01);

        let ghost = &eps[2];
        assert_eq!(ghost.id, e3);
        assert_eq!(
            (
                ghost.file_count,
                ghost.file_name.clone(),
                ghost.numbering.as_str()
            ),
            (0, None, "none")
        );
        assert!(!ghost.is_new && !ghost.progress.watched);
        // a file that vanished: the episode stays listed, but is not available, and says that a
        // file went missing (which a provider-only episode never does)
        assert!(!eps[3].available && eps[3].file_name.is_none());
        assert_eq!(eps[3].missing_files, 1);
        assert!(
            eps[3].missing_file_name.is_some(),
            "the name it had is remembered"
        );
        assert_eq!(
            ghost.missing_files, 0,
            "an episode only a provider knows has lost nothing"
        );
        assert_eq!(first.missing_files, 0);
    }

    #[tokio::test]
    async fn season_summaries_combine_provider_and_local_data() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        t::episode(&db, m, 1, 1, true).await;
        t::episode(&db, m, 1, 2, false).await;
        t::episode(&db, m, 3, 1, false).await;
        t::provider_episode(&db, m, 1, 3, "Not on disk").await;
        sqlx::query("INSERT INTO seasons(media_item_id, season_number, title, overview, air_date, metadata_episode_count, created_at, updated_at) VALUES (?, 1, 'Season One', 'The first.', '2020-01-01', 10, 1, 1), (?, 2, 'Season Two', NULL, NULL, 8, 1, 1)")
            .bind(m)
            .bind(m)
            .execute(db.pool())
            .await
            .unwrap();
        let s = seasons(&db, m).await.unwrap();
        assert_eq!(
            s.iter()
                .map(|s| (
                    s.season,
                    s.stats.metadata,
                    s.stats.local,
                    s.stats.watched,
                    s.stats.unwatched
                ))
                .collect::<Vec<_>>(),
            [
                (1, Some(10), 2, 1, 1),
                (2, Some(8), 0, 0, 0),
                (3, None, 1, 0, 1)
            ]
        );
        assert_eq!(s[0].title.as_deref(), Some("Season One"));
        assert_eq!(s[0].overview.as_deref(), Some("The first."));
        assert_eq!(
            s[2].title, None,
            "a local-only season has no invented title"
        );
    }

    #[tokio::test]
    async fn episodes_seen_without_a_file_are_counted_apart_from_the_ones_on_the_disk() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        t::episode(&db, m, 1, 1, true).await; // on the disk, watched
        t::episode(&db, m, 1, 2, false).await; // on the disk, not watched
        let listed = t::provider_episode(&db, m, 1, 3, "Not on disk").await;
        let other = t::provider_episode(&db, m, 2, 1, "Season two, not on disk").await;
        t::provider_episode(&db, m, 2, 2, "Not seen").await;
        crate::services::watch::set_episode_watched(&db, listed, true)
            .await
            .unwrap();
        crate::services::watch::set_episode_watched(&db, other, true)
            .await
            .unwrap();

        let s = seasons(&db, m).await.unwrap();
        assert_eq!(
            s.iter()
                .map(|s| (
                    s.season,
                    s.stats.local,
                    s.stats.watched,
                    s.stats.unwatched,
                    s.stats.watched_off_disk
                ))
                .collect::<Vec<_>>(),
            // season 2 has no row of its own and nothing on the disk, and is there all the same
            [(1, 2, 1, 1, 1), (2, 0, 0, 0, 1)]
        );
        let d = details(&db, m).await.unwrap();
        assert_eq!(
            (d.stats.local, d.stats.watched, d.stats.unwatched),
            (2, 1, 1),
            "the on-disk numbers do not move"
        );
        assert_eq!(d.stats.watched_off_disk, 2);

        // a file for it turns up: it is no longer "off the disk" but on it, and watched
        t::file_for(&db, m, listed, 1, 3, 100).await;
        t::recompute(&db, m).await;
        let s = seasons(&db, m).await.unwrap();
        assert_eq!(
            (
                s[0].stats.local,
                s[0].stats.watched,
                s[0].stats.watched_off_disk
            ),
            (3, 2, 0)
        );
    }

    #[tokio::test]
    async fn unassigned_files_are_listed_for_correction() {
        let db = t::db().await;
        let m = t::media(&db, "Show", None, Category::Series).await;
        t::episode(&db, m, 1, 1, false).await;
        for (path, role, season, episode, episode_id) in [
            ("odd name.mkv", "episode", Some(1), None::<i64>, None::<i64>),
            ("NCOP.mkv", "extra", None, None, None),
            ("gone.mkv", "episode", Some(1), Some(9), None),
        ] {
            sqlx::query(
                "INSERT INTO file_entries(media_item_id, path, rel_path, file_name, size, mtime_ms, status, role, parsed_season, parsed_episode, episode_id, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?3, 5, 1, ?4, ?5, ?6, ?7, ?8, 1, 1)",
            )
            .bind(m)
            .bind(format!("/lib/Show/{path}"))
            .bind(path)
            .bind(if path == "gone.mkv" { "missing" } else { "present" })
            .bind(role)
            .bind(season)
            .bind(episode)
            .bind(episode_id)
            .execute(db.pool())
            .await
            .unwrap();
        }
        let files = unassigned_files(&db, m).await.unwrap();
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.file_name.as_str(),
                    f.role.as_str(),
                    f.suggested_season,
                    f.suggested_episode,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("odd name.mkv", "episode", Some(1), None),
                ("NCOP.mkv", "extra", None, None)
            ]
        );
        // only files that need a decision count towards the banner
        assert_eq!(details(&db, m).await.unwrap().unassigned_files, 1);
    }

    #[tokio::test]
    async fn details_combine_item_provider_data_and_local_state() {
        let l = lib().await;
        sqlx::query(
            "UPDATE media_items SET description = 'Office life.', genres = '[\"Comedy\"]', runtime_minutes = 22, season_count = 9,
                    popularity = 12.5, vote_count = 4000, metadata_provider = 'tmdb', external_metadata_id = '2316',
                    metadata_episode_count = 201, metadata_state = 'matched', last_metadata_refresh = 99,
                    extra = ? WHERE id = ?",
        )
        .bind(
            serde_json::json!({
                "format": "TV", "status": "Ended", "tagline": "A workplace comedy", "tags": ["mockumentary"],
                "studios": ["Deedle-Dee"], "titleEnglish": "The Office (US)",
                "related": [
                    {"provider": "tmdb", "externalId": "2316", "title": "The Office", "relation": "self", "format": null, "year": null, "poster": null, "libraryId": null},
                    {"provider": "tmdb", "externalId": "999", "title": "Elsewhere", "relation": "spinoff", "format": null, "year": null, "poster": null, "libraryId": null}
                ]
            })
            .to_string(),
        )
        .bind(l.office)
        .execute(l.db.pool())
        .await
        .unwrap();
        let d = details(&l.db, l.office).await.unwrap();
        assert_eq!(d.card.title, "The Office");
        assert_eq!(d.folder_name, "The Office,series");
        assert_eq!(d.folder_title, "The Office");
        assert_eq!(d.description.as_deref(), Some("Office life."));
        assert_eq!(d.genres, ["Comedy"]);
        assert_eq!(
            (d.runtime_minutes, d.season_count, d.vote_count),
            (Some(22), Some(9), Some(4000))
        );
        assert_eq!(d.provider, Some(Provider::Tmdb));
        assert_eq!(d.external_id.as_deref(), Some("2316"));
        assert_eq!(d.title_english.as_deref(), Some("The Office (US)"));
        assert_eq!(
            (d.format.as_deref(), d.status.as_deref()),
            (Some("TV"), Some("Ended"))
        );
        assert_eq!(d.tags, ["mockumentary"]);
        assert_eq!(d.studios, ["Deedle-Dee"]);
        assert_eq!(d.last_metadata_refresh, Some(99));
        // the four numbers are separate
        assert_eq!(
            d.stats,
            EpisodeStats {
                metadata: Some(201),
                local: 3,
                watched: 1,
                unwatched: 2,
                watched_off_disk: 0
            }
        );
        assert_eq!(d.seasons.len(), 1);
        assert_eq!(d.seasons[0].stats.local, 3);
        // "related" links to the library only when the related title is a local item
        set(
            &l.db,
            l.dune,
            "metadata_provider = 'tmdb', external_metadata_id = '999'",
        )
        .await;
        let d = details(&l.db, l.office).await.unwrap();
        assert_eq!(
            d.related.iter().map(|r| r.library_id).collect::<Vec<_>>(),
            [Some(l.office), Some(l.dune)]
        );
        // the resume target points at the next unwatched episode
        let resume = d.resume.clone().unwrap();
        assert_eq!((resume.kind, resume.episode.number), (ResumeKind::Next, 2));
        assert_eq!(d.unassigned_files, 0);
        assert!(
            !d.candidates_available,
            "matched items need no manual choice"
        );

        // JSON shape is what the frontend expects
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["title"], "The Office");
        assert_eq!(json["stats"]["metadata"], 201);
        assert_eq!(
            json["card"],
            serde_json::Value::Null,
            "the card is flattened into the details"
        );

        assert!(matches!(
            details(&l.db, 4242).await,
            Err(NoirError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn movies_have_no_seasons_and_unmatched_items_offer_manual_selection() {
        let l = lib().await;
        set(&l.db, l.dune, "metadata_state = 'ambiguous'").await;
        let d = details(&l.db, l.dune).await.unwrap();
        assert!(d.seasons.is_empty());
        assert_eq!(d.card.metadata_state, MetadataState::Ambiguous);
        assert!(d.candidates_available);
        assert_eq!((d.provider, d.external_id), (None, None));
        assert_eq!(d.stats.metadata, None);
        // not-matched items still show the folder's own title, nothing invented
        assert_eq!(d.card.title, "Dune");
        assert_eq!(d.description, None);
    }

    #[tokio::test]
    async fn home_shelves() {
        let l = lib().await;
        watch::set_favorite(&l.db, l.heat, true).await.unwrap();
        let ep = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM episodes WHERE media_item_id = ? AND episode_number = 2",
        )
        .bind(l.office)
        .fetch_one(l.db.pool())
        .await
        .unwrap();
        watch::report_progress(&l.db, ep, 200.0, Some(1500.0), 90, false)
            .await
            .unwrap();
        sqlx::query("UPDATE episodes SET new_since = ?, title = 'The Merger' WHERE media_item_id = ? AND episode_number = 3")
            .bind(now_secs())
            .bind(l.office)
            .execute(l.db.pool())
            .await
            .unwrap();
        t::recompute(&l.db, l.office).await;
        set(&l.db, l.dune, "backdrop_cache_key = 'bd-dune'").await;
        set(&l.db, l.akira, "missing_on_disk = 1").await;

        let h = home(&l.db).await.unwrap();
        assert_eq!(h.counts.all, 5);
        assert_eq!(h.continue_watching.len(), 1);
        assert_eq!(h.continue_watching[0].media.title, "The Office");
        assert_eq!(h.continue_watching[0].target.kind, ResumeKind::Resume);
        // newest first; the missing item never appears on a shelf
        let recent: Vec<_> = h.recently_added.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(recent, ["Naruto", "The Office", "Heat", "Dune"]);
        assert_eq!(h.new_episodes.len(), 1);
        let n = &h.new_episodes[0];
        assert_eq!((n.media.title.as_str(), n.count), ("The Office", 1));
        assert_eq!(
            (n.latest.season, n.latest.number, n.latest.title.as_deref()),
            (1, 3, Some("The Merger"))
        );
        assert_eq!(h.favorites.len(), 1);
        assert_eq!(h.favorites[0].title, "Heat");
        let watched: Vec<_> = h
            .recently_watched
            .iter()
            .map(|c| c.title.as_str())
            .collect();
        assert!(watched.contains(&"Heat") && watched.contains(&"The Office") && watched.len() == 2);
        // the hero prefers items with a real backdrop; none is invented for the others
        assert!(!h.heroes.is_empty() && h.heroes.len() <= HERO_COUNT);
        assert!(h.heroes.iter().all(|x| !x.media.missing_on_disk));
        let ids: std::collections::HashSet<_> = h.heroes.iter().map(|x| x.media.id).collect();
        assert_eq!(ids.len(), h.heroes.len(), "no duplicates");
        assert!(h
            .heroes
            .iter()
            .any(|x| x.media.id == l.dune && x.resume.is_some()));
    }

    #[tokio::test]
    async fn an_empty_library_produces_empty_shelves() {
        let db = t::db().await;
        let h = home(&db).await.unwrap();
        assert_eq!(h.counts.all, 0);
        assert!(
            h.heroes.is_empty() && h.continue_watching.is_empty() && h.recently_added.is_empty()
        );
        assert!(
            h.new_episodes.is_empty() && h.favorites.is_empty() && h.recently_watched.is_empty()
        );
        assert_eq!(
            list_media(&db, &MediaQuery::default()).await.unwrap().total,
            0
        );
        assert!(search(&db, "anything", 5).await.unwrap().is_empty());
    }
}
