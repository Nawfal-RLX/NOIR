//! Writing provider data into the library tables.
//!
//! Everything here runs inside a transaction owned by the caller and touches only
//! provider-owned columns: titles, descriptions, ratings, artwork references,
//! seasons and the metadata of logical episodes. Files, watch progress,
//! favourites, the folder identity and the "new episode" flags are never modified,
//! so refreshing, re-matching or switching provider can never cost the user any
//! of their own data.
//!
//! Rules that keep refreshes safe:
//!
//! * **Same title, newer data** (a refresh): values the provider no longer sends
//!   are kept, never blanked.
//! * **Different title** (a new match, a manual selection, another provider):
//!   nothing of the old title survives - no mixed-up descriptions, no episode
//!   names of another show.
//! * **Episode data from another source** (for example the TMDB fallback after
//!   the user switched it off) is removed when the episodes are written again.
//! * Episodes that exist only in provider data persist as rows of their own, but
//!   never count as local, and vanish again when the provider stops listing them
//!   (unless a file or watch history is attached).

use std::collections::{BTreeMap, HashSet};

use sqlx::SqliteConnection;

use super::artwork::{ArtKind, ArtworkCache};
use super::models::{EpisodeMetadata, ImageRef, MediaMetadata, SeasonInfo};
use super::seasons::SeasonSet;
use crate::database::repo::{episodes, media};
use crate::errors::{NoirError, Result};
use crate::models::{
    FallbackInfo, MediaExtra, MetadataState, Provider, RefreshFields, SeasonExtra, SeasonSource,
};
use crate::util::{json_string_array, normalize_title, parse_json_string_array};

/// Episode-level provider data, already expressed in the *local* season numbering.
#[derive(Debug, Clone)]
pub struct EpisodeBundle {
    /// `tmdb` | `anilist` | `tmdb-fallback` (what `episodes.metadata_source` records).
    pub source: &'static str,
    /// The provider whose servers host the stills.
    pub image_provider: Provider,
    pub seasons: Vec<SeasonInfo>,
    pub episodes: Vec<EpisodeMetadata>,
    /// The listing covers everything the provider has (no season failed to load).
    /// Only then are rows the provider stopped listing cleaned up.
    pub complete: bool,
    /// Episodes of a second source, for the numbers `episodes` does not list (see [`FilledEpisodes`]).
    pub filled: Option<FilledEpisodes>,
}

/// What a second source adds to a listing that is known to have gaps. AniList's list of streaming
/// episodes is the usual case: it names some episodes of a show and not others, and the TMDB
/// fallback (when the viewer switched it on) supplies the rest. Every episode keeps the source it
/// came from, so the details page can say which titles are which.
///
/// An empty list is meaningful too: it protects what this source wrote earlier from the cleaning
/// that follows a write of the main source (a refresh made while the second source cannot be
/// reached must not wipe the titles it supplied before).
#[derive(Debug, Clone)]
pub struct FilledEpisodes {
    pub source: &'static str,
    pub image_provider: Provider,
    pub episodes: Vec<EpisodeMetadata>,
}

pub struct ApplyInput<'a> {
    pub meta: &'a MediaMetadata,
    /// `Matched` (automatic) or `Manual` (the user chose).
    pub state: MetadataState,
    pub fields: RefreshFields,
    pub episodes: Option<&'a EpisodeBundle>,
    /// The seasons of an AniList title (its sequel entries), written next to the episode data.
    pub seasons: Option<&'a SeasonSet>,
    pub fallback: Option<FallbackInfo>,
    pub now: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    /// The item is now a different title than before.
    pub identity_changed: bool,
    pub episodes_written: u32,
    pub episodes_cleared: u32,
    pub seasons_written: u32,
}

/// Where the local files of an item sit, as far as provider numbering is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeasonHint {
    /// No local episode exists yet.
    Empty,
    Single(i32),
    /// Episodes in several seasons: provider numbering cannot be attached safely.
    Mixed,
}

/// Local seasons that carry at least one file (present or missing).
pub async fn local_season_hint(conn: &mut SqliteConnection, media_id: i64) -> Result<SeasonHint> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT e.season_number FROM episodes e
          WHERE e.media_item_id = ?
            AND EXISTS (SELECT 1 FROM file_entries f WHERE f.episode_id = e.id AND f.role = 'episode')
          ORDER BY e.season_number",
    )
    .bind(media_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(match rows.as_slice() {
        [] => SeasonHint::Empty,
        [(s,)] => SeasonHint::Single(*s as i32),
        _ => SeasonHint::Mixed,
    })
}

/// The numbers of the episodes of `season` that have a file on disk right now.
pub async fn local_episode_numbers(
    conn: &mut SqliteConnection,
    media_id: i64,
    season: i32,
) -> Result<Vec<i32>> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT e.episode_number FROM episodes e
          WHERE e.media_item_id = ? AND e.season_number = ?
            AND EXISTS (SELECT 1 FROM file_entries f
                         WHERE f.episode_id = e.id AND f.role = 'episode' AND f.status = 'present')
          ORDER BY e.episode_number",
    )
    .bind(media_id)
    .bind(i64::from(season))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|(n,)| n as i32).collect())
}

/// For every season that has files on disk, the highest episode number they carry.
pub async fn local_season_extents(
    conn: &mut SqliteConnection,
    media_id: i64,
) -> Result<BTreeMap<i32, i32>> {
    // `MAX(a, b)` with two arguments is SQLite's scalar function, so the per-episode top is computed
    // in the inner query and only then aggregated per season.
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT season_number, MAX(top) FROM (
             SELECT e.season_number AS season_number,
                    MAX(COALESCE((SELECT MAX(f.parsed_episode_end) FROM file_entries f
                                   WHERE f.episode_id = e.id AND f.role = 'episode' AND f.status = 'present'),
                                 e.episode_number),
                        e.episode_number) AS top
               FROM episodes e
              WHERE e.media_item_id = ?
                AND EXISTS (SELECT 1 FROM file_entries f
                             WHERE f.episode_id = e.id AND f.role = 'episode' AND f.status = 'present'))
          GROUP BY season_number",
    )
    .bind(media_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(season, top)| (season as i32, top as i32))
        .collect())
}

fn keep<T>(new: Option<T>, old: Option<T>, same: bool) -> Option<T> {
    if same {
        new.or(old)
    } else {
        new
    }
}

fn keep_list<T>(new: Vec<T>, old: Vec<T>, same: bool) -> Vec<T> {
    if same && new.is_empty() {
        old
    } else {
        new
    }
}

/// Fields the provider did not send this time are taken over from the old record,
/// but only when it is the same title.
fn merge_extra(old: MediaExtra, mut new: MediaExtra, same: bool) -> MediaExtra {
    if same {
        new.title_english = new.title_english.or(old.title_english);
        new.title_romaji = new.title_romaji.or(old.title_romaji);
        new.title_native = new.title_native.or(old.title_native);
        new.format = new.format.or(old.format);
        new.status = new.status.or(old.status);
        new.season_label = new.season_label.or(old.season_label);
        new.tagline = new.tagline.or(old.tagline);
        new.original_language = new.original_language.or(old.original_language);
        new.episode_duration_minutes = new
            .episode_duration_minutes
            .or(old.episode_duration_minutes);
        new.tags = keep_list(new.tags, old.tags, true);
        new.studios = keep_list(new.studios, old.studios, true);
        new.related = keep_list(new.related, old.related, true);
        new.fallback = old.fallback;
    }
    // A settled item has no open question.
    new.candidates = Vec::new();
    new
}

async fn register_image(
    conn: &mut SqliteConnection,
    provider: Provider,
    kind: ArtKind,
    image: Option<&ImageRef>,
) -> Result<Option<String>> {
    match image {
        Some(img) => match ArtworkCache::register(conn, provider, kind, img).await {
            Ok(key) => Ok(Some(key)),
            // an unusable URL from a provider is no reason to fail the whole update
            Err(NoirError::InvalidInput(_)) => Ok(None),
            Err(e) => Err(e),
        },
        None => Ok(None),
    }
}

/// Writes `input` into the media item. Returns what changed.
pub async fn apply(
    conn: &mut SqliteConnection,
    media_id: i64,
    input: &ApplyInput<'_>,
) -> Result<ApplyReport> {
    let row = media::get(&mut *conn, media_id)
        .await?
        .ok_or_else(|| NoirError::not_found(format!("library item {media_id}")))?;
    let meta = input.meta;
    let same = row.metadata_provider.as_deref() == Some(meta.provider.as_str())
        && row.external_metadata_id.as_deref() == Some(meta.external_id.as_str());
    let identity_changed = input.fields.details && !same;
    // A different title needs everything of its own.
    let fields = if identity_changed {
        RefreshFields::all()
    } else {
        input.fields
    };
    let mut report = ApplyReport {
        identity_changed,
        ..ApplyReport::default()
    };

    if identity_changed {
        sqlx::query("DELETE FROM seasons WHERE media_item_id = ?")
            .bind(media_id)
            .execute(&mut *conn)
            .await?;
        report.episodes_cleared +=
            episodes::clear_provider_metadata(&mut *conn, media_id, &[]).await? as u32;
    }

    // -- text fields and identity ------------------------------------------------
    if fields.details {
        let old_extra = row.extra();
        let mut extra = merge_extra(old_extra, meta.extra.clone(), same);
        extra.synonyms = keep_list(meta.alt_titles.clone(), extra.synonyms, same);
        // related titles carry a poster: store cache keys, never remote URLs
        for rel in &mut extra.related {
            if let Some(url) = rel.poster.take() {
                let img = ImageRef {
                    url,
                    variant: "related".into(),
                };
                rel.poster =
                    register_image(&mut *conn, rel.provider, ArtKind::Candidate, Some(&img))
                        .await?;
            }
        }
        if fields.episodes {
            extra.fallback = match (input.episodes, &input.fallback) {
                (Some(_), fb) => fb.clone(),
                (None, _) if identity_changed => None,
                (None, _) => extra.fallback,
            };
        } else if identity_changed {
            extra.fallback = None;
        }

        let title = meta.title.trim().to_string();
        if title.is_empty() {
            return Err(NoirError::invalid("the provider record has no title"));
        }
        let mut external_ids: BTreeMap<String, String> = if same {
            serde_json::from_str(&row.external_ids).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        external_ids.extend(meta.external_ids.clone());
        external_ids.insert(meta.provider.as_str().to_string(), meta.external_id.clone());

        let alt_titles = keep_list(
            meta.alt_titles.clone(),
            parse_json_string_array(&row.alt_titles),
            same,
        );
        let genres = keep_list(
            meta.genres.clone(),
            parse_json_string_array(&row.genres),
            same,
        );
        let original_title = keep(
            meta.original_title.clone(),
            row.original_title.clone(),
            same,
        );
        let release_year = keep(meta.year.map(i64::from), row.release_year, same);
        let description = keep(meta.overview.clone(), row.description.clone(), same);
        let rating = keep(meta.rating, row.rating, same);
        let vote_count = keep(meta.vote_count.map(i64::from), row.vote_count, same);
        let popularity = keep(meta.popularity, row.popularity, same);
        let runtime = keep(
            meta.runtime_minutes.map(i64::from),
            row.runtime_minutes,
            same,
        );
        let season_count = keep(meta.season_count.map(i64::from), row.season_count, same);
        let episode_count = keep(
            meta.episode_count.map(i64::from),
            row.metadata_episode_count,
            same,
        );

        sqlx::query(
            "UPDATE media_items SET
                title = ?, normalized_title = ?, original_title = ?, alt_titles = ?, release_year = ?,
                description = ?, rating = ?, vote_count = ?, popularity = ?, runtime_minutes = ?, genres = ?,
                season_count = ?, metadata_episode_count = ?, extra = ?,
                metadata_provider = ?, external_metadata_id = ?, external_ids = ?,
                metadata_state = ?, metadata_error = NULL, metadata_attempts = 0,
                last_metadata_attempt = ?, last_metadata_refresh = ?, updated_at = ?
              WHERE id = ?",
        )
        .bind(&title)
        .bind(normalize_title(&title))
        .bind(original_title)
        .bind(json_string_array(&alt_titles))
        .bind(release_year)
        .bind(description)
        .bind(rating)
        .bind(vote_count)
        .bind(popularity)
        .bind(runtime)
        .bind(json_string_array(&genres))
        .bind(season_count)
        .bind(episode_count)
        .bind(serde_json::to_string(&extra)?)
        .bind(meta.provider.as_str())
        .bind(&meta.external_id)
        .bind(serde_json::to_string(&external_ids)?)
        .bind(input.state.as_str())
        .bind(input.now)
        .bind(input.now)
        .bind(input.now)
        .bind(media_id)
        .execute(&mut *conn)
        .await?;
    } else {
        // Only episodes or pictures were asked for: the title's own details stay as they are, and
        // so does the date they were last renewed. The provider was asked all the same, and that is
        // noted, so that a title it has nothing more to say about is looked at again on a schedule
        // and not on every pass of the background worker.
        sqlx::query("UPDATE media_items SET last_metadata_attempt = ? WHERE id = ?")
            .bind(input.now)
            .bind(media_id)
            .execute(&mut *conn)
            .await?;
    }

    // -- artwork references --------------------------------------------------------
    if fields.artwork {
        let poster = register_image(
            &mut *conn,
            meta.provider,
            ArtKind::Poster,
            meta.poster.as_ref(),
        )
        .await?;
        let backdrop = register_image(
            &mut *conn,
            meta.provider,
            ArtKind::Backdrop,
            meta.backdrop.as_ref(),
        )
        .await?;
        let poster = keep(poster, row.poster_cache_key.clone(), same);
        let backdrop = keep(backdrop, row.backdrop_cache_key.clone(), same);
        sqlx::query("UPDATE media_items SET poster_cache_key = ?, backdrop_cache_key = ?, updated_at = ? WHERE id = ?")
            .bind(poster)
            .bind(backdrop)
            .bind(input.now)
            .bind(media_id)
            .execute(&mut *conn)
            .await?;
    }

    // -- seasons and episodes --------------------------------------------------------
    if fields.episodes || fields.artwork {
        if let Some(bundle) = input.episodes {
            apply_bundle(
                &mut *conn,
                media_id,
                bundle,
                &fields,
                input.now,
                &mut report,
            )
            .await?;
        }
        if let Some(set) = input.seasons {
            apply_season_set(&mut *conn, media_id, set, &fields, input.now, &mut report).await?;
        }
    }

    // The provider's season and episode totals describe the episode data: they follow
    // the episodes (a new episode may have been announced) even when the text fields
    // - description, rating, genres - are left alone.
    if !fields.details && fields.episodes && input.episodes.is_some() {
        sqlx::query(
            "UPDATE media_items SET season_count = COALESCE(?, season_count),
                    metadata_episode_count = COALESCE(?, metadata_episode_count), updated_at = ?
              WHERE id = ?",
        )
        .bind(meta.season_count.map(i64::from))
        .bind(meta.episode_count.map(i64::from))
        .bind(input.now)
        .bind(media_id)
        .execute(&mut *conn)
        .await?;
    }

    // The "episode titles come from TMDB" flag describes the episode data, so it
    // follows the episodes even when the text fields are left alone.
    if !fields.details && fields.episodes && input.episodes.is_some() {
        let mut extra = row.extra();
        if extra.fallback != input.fallback {
            extra.fallback = input.fallback.clone();
            sqlx::query("UPDATE media_items SET extra = ?, updated_at = ? WHERE id = ?")
                .bind(serde_json::to_string(&extra)?)
                .bind(input.now)
                .bind(media_id)
                .execute(&mut *conn)
                .await?;
        }
    }

    media::rebuild_search_text(&mut *conn, media_id).await?;
    Ok(report)
}

/// One provider episode into its logical episode row (created when the library has none yet).
#[allow(clippy::too_many_arguments)]
async fn write_episode(
    conn: &mut SqliteConnection,
    media_id: i64,
    ep: &EpisodeMetadata,
    source: &'static str,
    image_provider: Provider,
    fields: &RefreshFields,
    now: i64,
    report: &mut ApplyReport,
) -> Result<()> {
    let still = if fields.artwork {
        register_image(
            &mut *conn,
            image_provider,
            ArtKind::Still,
            ep.still.as_ref(),
        )
        .await?
    } else {
        None
    };
    if fields.episodes {
        let title = ep.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        sqlx::query(
            "INSERT INTO episodes(media_item_id, season_number, episode_number, title, title_norm, description,
                                  air_date, duration_seconds, still_cache_key, rating, vote_count, metadata_source,
                                  created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(media_item_id, season_number, episode_number) DO UPDATE SET
                title = COALESCE(excluded.title, episodes.title),
                title_norm = COALESCE(excluded.title_norm, episodes.title_norm),
                description = COALESCE(excluded.description, episodes.description),
                air_date = COALESCE(excluded.air_date, episodes.air_date),
                duration_seconds = COALESCE(excluded.duration_seconds, episodes.duration_seconds),
                still_cache_key = COALESCE(excluded.still_cache_key, episodes.still_cache_key),
                rating = COALESCE(excluded.rating, episodes.rating),
                vote_count = COALESCE(excluded.vote_count, episodes.vote_count),
                metadata_source = excluded.metadata_source,
                updated_at = excluded.updated_at",
        )
        .bind(media_id)
        .bind(i64::from(ep.season))
        .bind(i64::from(ep.number))
        .bind(title)
        .bind(title.map(normalize_title))
        .bind(&ep.overview)
        .bind(&ep.air_date)
        .bind(ep.runtime_minutes.map(|m| i64::from(m) * 60))
        .bind(&still)
        .bind(ep.rating)
        .bind(ep.vote_count.map(i64::from))
        .bind(source)
        .bind(now)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        report.episodes_written += 1;
    } else if still.is_some() {
        sqlx::query(
            "UPDATE episodes SET still_cache_key = ?, updated_at = ?
              WHERE media_item_id = ? AND season_number = ? AND episode_number = ? AND metadata_source IS NOT NULL",
        )
        .bind(&still)
        .bind(now)
        .bind(media_id)
        .bind(i64::from(ep.season))
        .bind(i64::from(ep.number))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// What an existing season row says about where it came from.
struct SeasonFacts {
    external_id: Option<String>,
    source: Option<String>,
    source_type: SeasonSource,
    extra: SeasonExtra,
}

async fn season_facts(
    conn: &mut SqliteConnection,
    media_id: i64,
    number: i32,
) -> Result<Option<SeasonFacts>> {
    let row: Option<(Option<String>, Option<String>, String, String)> = sqlx::query_as(
        "SELECT external_id, source, source_type, extra FROM seasons
          WHERE media_item_id = ? AND season_number = ?",
    )
    .bind(media_id)
    .bind(i64::from(number))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(
        row.map(|(external_id, source, source_type, extra)| SeasonFacts {
            external_id,
            source,
            source_type: SeasonSource::parse(&source_type),
            extra: serde_json::from_str(&extra).unwrap_or_default(),
        }),
    )
}

/// Fields the provider did not send this time are taken over from the old record of the same entry.
fn merge_season_extra(old: SeasonExtra, mut new: SeasonExtra) -> SeasonExtra {
    new.title_english = new.title_english.or(old.title_english);
    new.title_romaji = new.title_romaji.or(old.title_romaji);
    new.title_native = new.title_native.or(old.title_native);
    new.format = new.format.or(old.format);
    new.status = new.status.or(old.status);
    new.season_label = new.season_label.or(old.season_label);
    new.episode_duration_minutes = new
        .episode_duration_minutes
        .or(old.episode_duration_minutes);
    new.genres = keep_list(new.genres, old.genres, true);
    new.tags = keep_list(new.tags, old.tags, true);
    new.studios = keep_list(new.studios, old.studios, true);
    new
}

fn year_of_date(date: Option<&str>) -> Option<i64> {
    date.filter(|d| d.len() >= 4 && d.is_char_boundary(4))
        .and_then(|d| d[..4].parse::<i64>().ok())
        .filter(|y| (1850..=2200).contains(y))
}

/// One season record, written the way the title's own record is:
///
/// * **Same entry, newer data** (a refresh): values the provider no longer sends are kept.
/// * **Another entry** is now this season (the person chose one, a sequel was re-resolved): nothing of
///   the old entry survives, so descriptions and pictures never mix.
/// * **A person's choice** (`manual`) is never replaced by an automatic result.
///
/// Other seasons are never touched.
#[allow(clippy::too_many_arguments)]
async fn write_season(
    conn: &mut SqliteConnection,
    media_id: i64,
    s: &SeasonInfo,
    default_source: &'static str,
    default_images: Provider,
    fields: &RefreshFields,
    now: i64,
    report: &mut ApplyReport,
) -> Result<()> {
    let source = s.provider.map_or(default_source, Provider::as_str);
    let images = s.provider.unwrap_or(default_images);
    let old = season_facts(&mut *conn, media_id, s.number).await?;
    if old
        .as_ref()
        .is_some_and(|o| o.source_type == SeasonSource::Manual && s.source != SeasonSource::Manual)
    {
        return Ok(());
    }
    let same_entry = old
        .as_ref()
        .is_some_and(|o| o.external_id == s.external_id && o.source.as_deref() == Some(source));

    let (poster, backdrop) = if fields.artwork {
        (
            register_image(&mut *conn, images, ArtKind::Poster, s.poster.as_ref()).await?,
            register_image(&mut *conn, images, ArtKind::Backdrop, s.backdrop.as_ref()).await?,
        )
    } else {
        (None, None)
    };

    if fields.episodes {
        if old.is_some() && !same_entry {
            sqlx::query("DELETE FROM seasons WHERE media_item_id = ? AND season_number = ?")
                .bind(media_id)
                .bind(i64::from(s.number))
                .execute(&mut *conn)
                .await?;
        }
        let old_extra = match (&old, same_entry) {
            (Some(o), true) => o.extra.clone(),
            _ => SeasonExtra::default(),
        };
        let extra = merge_season_extra(old_extra, s.extra.clone());
        let year = s
            .year
            .map(i64::from)
            .or_else(|| year_of_date(s.air_date.as_deref()));
        sqlx::query(
            "INSERT INTO seasons(media_item_id, season_number, title, original_title, overview, air_date,
                                 release_year, rating, vote_count, poster_cache_key, backdrop_cache_key,
                                 metadata_episode_count, external_id, source, source_type, extra,
                                 metadata_updated_at, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(media_item_id, season_number) DO UPDATE SET
                title = COALESCE(excluded.title, seasons.title),
                original_title = COALESCE(excluded.original_title, seasons.original_title),
                overview = COALESCE(excluded.overview, seasons.overview),
                air_date = COALESCE(excluded.air_date, seasons.air_date),
                release_year = COALESCE(excluded.release_year, seasons.release_year),
                rating = COALESCE(excluded.rating, seasons.rating),
                vote_count = COALESCE(excluded.vote_count, seasons.vote_count),
                poster_cache_key = COALESCE(excluded.poster_cache_key, seasons.poster_cache_key),
                backdrop_cache_key = COALESCE(excluded.backdrop_cache_key, seasons.backdrop_cache_key),
                metadata_episode_count = COALESCE(excluded.metadata_episode_count, seasons.metadata_episode_count),
                external_id = COALESCE(excluded.external_id, seasons.external_id),
                source = excluded.source,
                source_type = excluded.source_type,
                extra = excluded.extra,
                metadata_updated_at = excluded.metadata_updated_at,
                updated_at = excluded.updated_at",
        )
        .bind(media_id)
        .bind(i64::from(s.number))
        .bind(&s.name)
        .bind(&s.original_title)
        .bind(&s.overview)
        .bind(&s.air_date)
        .bind(year)
        .bind(s.rating)
        .bind(s.vote_count.map(i64::from))
        .bind(&poster)
        .bind(&backdrop)
        .bind(s.episode_count.map(i64::from))
        .bind(&s.external_id)
        .bind(source)
        .bind(s.source.as_str())
        .bind(serde_json::to_string(&extra)?)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        report.seasons_written += 1;
    } else if same_entry && (poster.is_some() || backdrop.is_some()) {
        sqlx::query(
            "UPDATE seasons SET poster_cache_key = COALESCE(?, poster_cache_key),
                    backdrop_cache_key = COALESCE(?, backdrop_cache_key), updated_at = ?
              WHERE media_item_id = ? AND season_number = ?",
        )
        .bind(&poster)
        .bind(&backdrop)
        .bind(now)
        .bind(media_id)
        .bind(i64::from(s.number))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The seasons of an AniList title (see `metadata::seasons`).
async fn apply_season_set(
    conn: &mut SqliteConnection,
    media_id: i64,
    set: &SeasonSet,
    fields: &RefreshFields,
    now: i64,
    report: &mut ApplyReport,
) -> Result<()> {
    for s in &set.seasons {
        write_season(
            &mut *conn,
            media_id,
            s,
            "anilist",
            Provider::Anilist,
            fields,
            now,
            report,
        )
        .await?;
    }
    // A complete resolution is the whole truth about the automatic seasons: those it no longer finds
    // (a relation that was removed, a fork that appeared) go. A person's choices never do.
    if fields.episodes && set.complete {
        let keep: HashSet<i64> = set.seasons.iter().map(|s| i64::from(s.number)).collect();
        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT season_number FROM seasons
              WHERE media_item_id = ? AND source = 'anilist' AND source_type != 'manual'",
        )
        .bind(media_id)
        .fetch_all(&mut *conn)
        .await?;
        for (number,) in rows {
            if !keep.contains(&number) {
                sqlx::query("DELETE FROM seasons WHERE media_item_id = ? AND season_number = ?")
                    .bind(media_id)
                    .bind(number)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(())
}

/// One season, and only that season, from a refresh of that season: its record, its pictures and the
/// episodes the provider lists for it. Everything else - the title's own record, the other seasons,
/// their episodes, files, watch history - is not read or written.
pub struct SeasonRefresh<'a> {
    pub season: &'a SeasonInfo,
    /// `tmdb` | `anilist`
    pub source: &'static str,
    pub images: Provider,
    pub episodes: &'a [EpisodeMetadata],
    pub now: i64,
}

pub async fn apply_season(
    conn: &mut SqliteConnection,
    media_id: i64,
    input: &SeasonRefresh<'_>,
) -> Result<ApplyReport> {
    let mut report = ApplyReport::default();
    let fields = RefreshFields::all();
    write_season(
        &mut *conn,
        media_id,
        input.season,
        input.source,
        input.images,
        &fields,
        input.now,
        &mut report,
    )
    .await?;
    for ep in input.episodes {
        if ep.season != input.season.number
            || !(1..=99_999).contains(&ep.number)
            || !(0..=999).contains(&ep.season)
        {
            continue;
        }
        write_episode(
            &mut *conn,
            media_id,
            ep,
            input.source,
            input.images,
            &fields,
            input.now,
            &mut report,
        )
        .await?;
    }
    Ok(report)
}

async fn apply_bundle(
    conn: &mut SqliteConnection,
    media_id: i64,
    bundle: &EpisodeBundle,
    fields: &RefreshFields,
    now: i64,
    report: &mut ApplyReport,
) -> Result<()> {
    if fields.episodes {
        // Data another source wrote (the TMDB fallback after the user turned it
        // off, an earlier provider ...) must not mix with this source's - except the
        // source that is meant to fill this one's gaps.
        let mut keep = vec![bundle.source];
        keep.extend(bundle.filled.as_ref().map(|f| f.source));
        report.episodes_cleared +=
            episodes::clear_provider_metadata(&mut *conn, media_id, &keep).await? as u32;
    }

    // seasons
    for s in &bundle.seasons {
        write_season(
            &mut *conn,
            media_id,
            s,
            bundle.source,
            bundle.image_provider,
            fields,
            now,
            report,
        )
        .await?;
    }

    // episodes
    let mut listed: HashSet<(i32, i32)> = HashSet::new();
    for ep in &bundle.episodes {
        if !(1..=99_999).contains(&ep.number) || !(0..=999).contains(&ep.season) {
            continue;
        }
        listed.insert((ep.season, ep.number));
        write_episode(
            &mut *conn,
            media_id,
            ep,
            bundle.source,
            bundle.image_provider,
            fields,
            now,
            report,
        )
        .await?;
    }
    // the second source speaks only for the numbers the first one did not list
    if let Some(filled) = &bundle.filled {
        for ep in &filled.episodes {
            if !(1..=99_999).contains(&ep.number)
                || !(0..=999).contains(&ep.season)
                || listed.contains(&(ep.season, ep.number))
            {
                continue;
            }
            write_episode(
                &mut *conn,
                media_id,
                ep,
                filled.source,
                filled.image_provider,
                fields,
                now,
                report,
            )
            .await?;
        }
    }

    // Episodes this provider no longer lists lose their provider data; rows with
    // nothing else attached disappear, rows with files or history stay.
    if fields.episodes && bundle.complete {
        let existing: Vec<(i64, i64, i64)> = sqlx::query_as(
            "SELECT id, season_number, episode_number FROM episodes WHERE media_item_id = ? AND metadata_source = ?",
        )
        .bind(media_id)
        .bind(bundle.source)
        .fetch_all(&mut *conn)
        .await?;
        for (id, season, number) in existing {
            if !listed.contains(&(season as i32, number as i32)) {
                sqlx::query(
                    "UPDATE episodes SET title = NULL, title_norm = NULL, description = NULL, air_date = NULL,
                            duration_seconds = NULL, still_cache_key = NULL, rating = NULL, vote_count = NULL,
                            metadata_source = NULL
                      WHERE id = ?",
                )
                .bind(id)
                .execute(&mut *conn)
                .await?;
                report.episodes_cleared += 1;
            }
        }
        episodes::prune_orphans(&mut *conn, media_id).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{counters, Db};
    use crate::metadata::models::EpisodeMetadata;

    struct Fx {
        db: Db,
        media: i64,
    }

    async fn fixture(category: &str) -> Fx {
        let db = Db::open_in_memory().await.unwrap();
        sqlx::query("INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)")
            .execute(db.pool())
            .await
            .unwrap();
        let res = sqlx::query(
            "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, folder_year, title, normalized_title, created_at, updated_at)
             VALUES (1, '/lib/Mr Robot,series', 'Mr Robot,series', ?, 'Mr Robot', 2015, 'Mr Robot', 'mr robot', 1, 1)",
        )
        .bind(category)
        .execute(db.pool())
        .await
        .unwrap();
        Fx {
            db,
            media: res.last_insert_rowid(),
        }
    }

    impl Fx {
        /// A local episode with a present file; optionally watched.
        async fn local_episode(&self, season: i64, number: i64, watched: bool) -> i64 {
            let res = sqlx::query(
                "INSERT INTO episodes(media_item_id, season_number, episode_number, new_since, created_at, updated_at) VALUES (?, ?, ?, 777, 1, 1)",
            )
            .bind(self.media)
            .bind(season)
            .bind(number)
            .execute(self.db.pool())
            .await
            .unwrap();
            let id = res.last_insert_rowid();
            sqlx::query(
                "INSERT INTO file_entries(media_item_id, path, rel_path, file_name, size, mtime_ms, episode_id, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?3, 100, 1, ?4, 1, 1)",
            )
            .bind(self.media)
            .bind(format!("/lib/Mr Robot,series/S{season:02}E{number:02}.mkv"))
            .bind(format!("S{season:02}E{number:02}.mkv"))
            .bind(id)
            .execute(self.db.pool())
            .await
            .unwrap();
            if watched {
                sqlx::query("INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, updated_at) VALUES (?, ?, 100, 1, 1)")
                    .bind(id)
                    .bind(self.media)
                    .execute(self.db.pool())
                    .await
                    .unwrap();
            }
            let mut conn = self.db.pool().acquire().await.unwrap();
            counters::recompute_media(&mut conn, self.media)
                .await
                .unwrap();
            id
        }

        async fn apply(&self, input: &ApplyInput<'_>) -> ApplyReport {
            let mut tx = self.db.begin().await.unwrap();
            let r = apply(&mut tx, self.media, input).await.unwrap();
            tx.commit().await.unwrap();
            r
        }

        async fn row(&self) -> media::MediaRow {
            media::get(self.db.pool(), self.media)
                .await
                .unwrap()
                .unwrap()
        }

        async fn episodes(&self) -> Vec<(i64, i64, Option<String>, Option<String>)> {
            sqlx::query_as(
                "SELECT season_number, episode_number, title, metadata_source FROM episodes WHERE media_item_id = ? ORDER BY 1, 2",
            )
            .bind(self.media)
            .fetch_all(self.db.pool())
            .await
            .unwrap()
        }
    }

    fn img(url: &str) -> ImageRef {
        ImageRef {
            url: url.into(),
            variant: "w500".into(),
        }
    }

    fn meta(provider: Provider, id: &str, title: &str) -> MediaMetadata {
        MediaMetadata {
            provider,
            external_id: id.into(),
            title: title.into(),
            original_title: None,
            alt_titles: vec![],
            year: Some(2015),
            overview: Some("A description.".into()),
            rating: Some(8.3),
            vote_count: Some(1000),
            popularity: Some(70.0),
            genres: vec!["Drama".into(), "Thriller".into()],
            runtime_minutes: None,
            season_count: Some(4),
            episode_count: Some(45),
            poster: Some(img("https://img.example/p.jpg")),
            backdrop: Some(img("https://img.example/b.jpg")),
            extra: MediaExtra {
                status: Some("Ended".into()),
                studios: vec!["USA Network".into()],
                ..MediaExtra::default()
            },
            external_ids: BTreeMap::from([("imdb".to_string(), "tt4158110".to_string())]),
            seasons: vec![],
            episodes: vec![],
            is_sequel: false,
            series_links: None,
            start_date: None,
        }
    }

    fn ep(season: i32, number: i32, title: Option<&str>) -> EpisodeMetadata {
        EpisodeMetadata {
            season,
            number,
            title: title.map(str::to_string),
            overview: title.map(|t| format!("About {t}")),
            air_date: Some("2015-05-27".into()),
            runtime_minutes: Some(45),
            still: title.map(|t| img(&format!("https://img.example/still-{t}.jpg"))),
            rating: None,
            vote_count: None,
        }
    }

    fn season(n: i32, count: u32) -> SeasonInfo {
        SeasonInfo {
            number: n,
            name: Some(format!("Season {n}")),
            overview: None,
            air_date: Some("2015-05-27".into()),
            episode_count: Some(count),
            poster: Some(img(&format!("https://img.example/season{n}.jpg"))),
            external_id: Some(format!("s{n}")),
            ..SeasonInfo::default()
        }
    }

    fn bundle(source: &'static str, eps: Vec<EpisodeMetadata>, complete: bool) -> EpisodeBundle {
        EpisodeBundle {
            source,
            image_provider: if source == "anilist" {
                Provider::Anilist
            } else {
                Provider::Tmdb
            },
            seasons: vec![season(1, 3)],
            episodes: eps,
            complete,
            filled: None,
        }
    }

    fn input<'a>(
        m: &'a MediaMetadata,
        b: Option<&'a EpisodeBundle>,
        fields: RefreshFields,
    ) -> ApplyInput<'a> {
        ApplyInput {
            meta: m,
            state: MetadataState::Matched,
            fields,
            episodes: b,
            seasons: None,
            fallback: None,
            now: 5_000,
        }
    }

    #[tokio::test]
    async fn the_first_match_fills_every_provider_owned_field() {
        let f = fixture("series").await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let report = f.apply(&input(&m, None, RefreshFields::all())).await;
        assert!(report.identity_changed);

        let row = f.row().await;
        assert_eq!(
            (row.title.as_str(), row.normalized_title.as_str()),
            ("Mr. Robot", "mr robot")
        );
        assert_eq!(row.state(), MetadataState::Matched);
        assert_eq!(
            (
                row.metadata_provider.as_deref(),
                row.external_metadata_id.as_deref()
            ),
            (Some("tmdb"), Some("62560"))
        );
        assert_eq!(
            (row.release_year, row.rating, row.vote_count),
            (Some(2015), Some(8.3), Some(1000))
        );
        assert_eq!(
            (row.season_count, row.metadata_episode_count),
            (Some(4), Some(45))
        );
        assert_eq!(
            parse_json_string_array(&row.genres),
            vec!["Drama", "Thriller"]
        );
        assert_eq!(row.extra().status.as_deref(), Some("Ended"));
        assert!(row.search_text.contains("mr robot") && row.search_text.contains("thriller"));
        assert_eq!(
            (row.last_metadata_refresh, row.metadata_error),
            (Some(5_000), None)
        );
        // artwork is referenced (pending), never downloaded here
        let ids: BTreeMap<String, String> = serde_json::from_str(&row.external_ids).unwrap();
        assert_eq!(ids.get("imdb").map(String::as_str), Some("tt4158110"));
        assert_eq!(ids.get("tmdb").map(String::as_str), Some("62560"));
        let poster = row.poster_cache_key.clone().unwrap();
        let (status, remote): (String, String) =
            sqlx::query_as("SELECT status, remote FROM artwork_cache WHERE cache_key = ?")
                .bind(&poster)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!(
            (status.as_str(), remote.as_str()),
            ("pending", "https://img.example/p.jpg")
        );
        assert!(row.backdrop_cache_key.is_some() && row.backdrop_cache_key != row.poster_cache_key);
    }

    #[tokio::test]
    async fn a_refresh_of_the_same_title_never_blanks_what_the_provider_stops_sending() {
        let f = fixture("series").await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        f.apply(&input(&m, None, RefreshFields::all())).await;
        let poster_before = f.row().await.poster_cache_key;

        let mut thinner = meta(Provider::Tmdb, "62560", "Mr. Robot (2015)");
        thinner.overview = None;
        thinner.rating = None;
        thinner.genres = vec![];
        thinner.poster = None;
        thinner.backdrop = None;
        thinner.extra = MediaExtra::default();
        thinner.popularity = Some(99.0);
        let report = f.apply(&input(&thinner, None, RefreshFields::all())).await;
        assert!(!report.identity_changed);

        let row = f.row().await;
        assert_eq!(
            row.title, "Mr. Robot (2015)",
            "values that are sent are updated"
        );
        assert_eq!(row.popularity, Some(99.0));
        assert_eq!(
            row.description.as_deref(),
            Some("A description."),
            "absent values are kept"
        );
        assert_eq!(row.rating, Some(8.3));
        assert_eq!(
            parse_json_string_array(&row.genres),
            vec!["Drama", "Thriller"]
        );
        assert_eq!(row.poster_cache_key, poster_before);
        assert_eq!(row.extra().status.as_deref(), Some("Ended"));
        assert_eq!(row.extra().studios, vec!["USA Network"]);
    }

    #[tokio::test]
    async fn a_different_title_keeps_nothing_of_the_old_one_but_all_user_data() {
        let f = fixture("series").await;
        let local = f.local_episode(1, 1, true).await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let b = bundle(
            "tmdb",
            vec![
                ep(1, 1, Some("Hello Friend")),
                ep(1, 2, Some("Ones and Zer0es")),
                ep(1, 3, Some("Three")),
            ],
            true,
        );
        f.apply(&input(&m, Some(&b), RefreshFields::all())).await;
        assert_eq!(f.episodes().await.len(), 3);

        // the user picks another provider's record for the same folder
        let mut other = meta(Provider::Anilist, "99", "Boku no Robot");
        other.overview = None;
        other.rating = None;
        other.genres = vec![];
        other.poster = None;
        other.backdrop = None;
        other.extra = MediaExtra::default();
        other.season_count = None;
        other.episode_count = None;
        other.external_ids = BTreeMap::new();
        let mut manual = input(&other, None, RefreshFields::all());
        manual.state = MetadataState::Manual;
        let report = f.apply(&manual).await;
        assert!(report.identity_changed);

        let row = f.row().await;
        assert_eq!(
            (row.title.as_str(), row.state()),
            ("Boku no Robot", MetadataState::Manual)
        );
        assert_eq!(
            (row.description, row.rating),
            (None, None),
            "no mixed-up descriptions or ratings"
        );
        assert!(row.genres == "[]" && row.poster_cache_key.is_none() && row.season_count.is_none());
        let ids: BTreeMap<String, String> = serde_json::from_str(&row.external_ids).unwrap();
        assert_eq!(ids.keys().collect::<Vec<_>>(), vec!["anilist"], "{ids:?}");
        let seasons: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM seasons WHERE media_item_id = ?")
                .bind(f.media)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!(seasons.0, 0);

        // provider-only episodes are gone, the local one lost its provider title but kept everything else
        assert_eq!(f.episodes().await, vec![(1, 1, None, None)]);
        let progress: (i64, i64) =
            sqlx::query_as("SELECT watched, play_count FROM watch_progress WHERE episode_id = ?")
                .bind(local)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!(progress.0, 1);
        let (new_since,): (Option<i64>,) =
            sqlx::query_as("SELECT new_since FROM episodes WHERE id = ?")
                .bind(local)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!(
            new_since,
            Some(777),
            "the New Episodes flag is not provider data"
        );
        assert!(counters::verify_all(f.db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn local_episodes_are_enriched_and_provider_only_ones_never_count_as_local() {
        let f = fixture("series").await;
        f.local_episode(1, 1, false).await;
        f.local_episode(1, 2, true).await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let b = bundle(
            "tmdb",
            vec![
                ep(1, 1, Some("Hello Friend")),
                ep(1, 2, Some("Ones")),
                ep(1, 3, Some("Three")),
                ep(0, 1, Some("Special")),
            ],
            true,
        );
        let report = f.apply(&input(&m, Some(&b), RefreshFields::all())).await;
        assert_eq!((report.episodes_written, report.seasons_written), (4, 1));

        assert_eq!(
            f.episodes().await,
            vec![
                (0, 1, Some("Special".into()), Some("tmdb".into())),
                (1, 1, Some("Hello Friend".into()), Some("tmdb".into())),
                (1, 2, Some("Ones".into()), Some("tmdb".into())),
                (1, 3, Some("Three".into()), Some("tmdb".into())),
            ]
        );
        let row = f.row().await;
        assert_eq!(
            (row.local_episode_count, row.watched_local_count),
            (2, 1),
            "metadata episodes are not local episodes"
        );
        assert_eq!(
            row.metadata_episode_count,
            Some(45),
            "the provider's total is kept apart"
        );
        assert!(counters::verify_all(f.db.pool()).await.unwrap().is_empty());

        let (title, desc, air, secs, still): (String, String, String, i64, Option<String>) = sqlx::query_as(
            "SELECT title, description, air_date, duration_seconds, still_cache_key FROM episodes WHERE media_item_id = ? AND season_number = 1 AND episode_number = 1",
        )
        .bind(f.media)
        .fetch_one(f.db.pool())
        .await
        .unwrap();
        assert_eq!(
            (title.as_str(), desc.as_str(), air.as_str(), secs),
            ("Hello Friend", "About Hello Friend", "2015-05-27", 2700)
        );
        assert!(still.is_some());
        // the season record is written as well, with a poster reference
        let (stitle, sposter): (String, Option<String>) = sqlx::query_as("SELECT title, poster_cache_key FROM seasons WHERE media_item_id = ? AND season_number = 1").bind(f.media).fetch_one(f.db.pool()).await.unwrap();
        assert_eq!(stitle, "Season 1");
        assert!(sposter.is_some());
    }

    #[tokio::test]
    async fn partial_refreshes_touch_only_what_was_asked_for() {
        let f = fixture("series").await;
        f.local_episode(1, 1, false).await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let first = bundle("tmdb", vec![ep(1, 1, Some("Old title"))], true);
        let mut no_art = first.clone();
        no_art.episodes[0].still = None;
        f.apply(&input(&m, Some(&no_art), RefreshFields::all()))
            .await;
        let before = f.row().await;

        // artwork only: a new poster URL and a new still, text untouched
        let mut changed = meta(Provider::Tmdb, "62560", "Renamed upstream");
        changed.overview = Some("Changed text".into());
        changed.poster = Some(img("https://img.example/NEW.jpg"));
        let newer = bundle("tmdb", vec![ep(1, 1, Some("New title"))], true);
        f.apply(&input(
            &changed,
            Some(&newer),
            RefreshFields {
                details: false,
                artwork: true,
                episodes: false,
            },
        ))
        .await;
        let after = f.row().await;
        assert_eq!(
            (after.title.as_str(), after.description.as_deref()),
            ("Mr. Robot", Some("A description."))
        );
        assert_ne!(
            after.poster_cache_key, before.poster_cache_key,
            "artwork follows the new URL"
        );
        let (title, still): (String, Option<String>) = sqlx::query_as("SELECT title, still_cache_key FROM episodes WHERE media_item_id = ? AND episode_number = 1").bind(f.media).fetch_one(f.db.pool()).await.unwrap();
        assert_eq!(title, "Old title");
        assert!(
            still.is_some(),
            "the still was added without touching the title"
        );

        // episodes only: the title changes, the poster does not
        let poster_now = f.row().await.poster_cache_key;
        let mut again = changed.clone();
        again.poster = Some(img("https://img.example/EVEN-NEWER.jpg"));
        f.apply(&input(
            &again,
            Some(&newer),
            RefreshFields {
                details: false,
                artwork: false,
                episodes: true,
            },
        ))
        .await;
        assert_eq!(f.row().await.poster_cache_key, poster_now);
        assert_eq!(f.episodes().await[0].2.as_deref(), Some("New title"));
    }

    #[tokio::test]
    async fn episodes_the_provider_stops_listing_lose_their_data_but_files_and_history_stay() {
        let f = fixture("series").await;
        f.local_episode(1, 2, true).await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let all = bundle(
            "tmdb",
            vec![
                ep(1, 1, Some("One")),
                ep(1, 2, Some("Two")),
                ep(1, 3, Some("Three")),
            ],
            true,
        );
        f.apply(&input(&m, Some(&all), RefreshFields::all())).await;

        // an incomplete listing (a season failed to load) must not remove anything
        let partial = bundle("tmdb", vec![ep(1, 1, Some("One"))], false);
        f.apply(&input(&m, Some(&partial), RefreshFields::all()))
            .await;
        assert_eq!(f.episodes().await.len(), 3);

        // a complete one removes what disappeared - except the episode that has a file
        let shrunk = bundle("tmdb", vec![ep(1, 1, Some("One"))], true);
        let report = f
            .apply(&input(&m, Some(&shrunk), RefreshFields::all()))
            .await;
        assert_eq!(report.episodes_cleared, 2);
        assert_eq!(
            f.episodes().await,
            vec![
                (1, 1, Some("One".into()), Some("tmdb".into())),
                (1, 2, None, None)
            ]
        );
    }

    #[tokio::test]
    async fn data_from_another_source_is_replaced_not_mixed() {
        let f = fixture("anime").await;
        f.local_episode(1, 1, false).await;
        f.local_episode(1, 2, false).await;
        let m = meta(Provider::Anilist, "16498", "Shingeki no Kyojin");
        let fallback = bundle(
            "tmdb-fallback",
            vec![
                ep(1, 1, Some("To You, in 2000 Years")),
                ep(1, 2, Some("That Day")),
            ],
            true,
        );
        let mut with_fallback = input(&m, Some(&fallback), RefreshFields::all());
        with_fallback.fallback = Some(FallbackInfo {
            provider: Provider::Tmdb,
            external_id: "1429".into(),
            title: "Attack on Titan".into(),
        });
        f.apply(&with_fallback).await;
        assert_eq!(f.episodes().await[0].3.as_deref(), Some("tmdb-fallback"));
        assert_eq!(f.row().await.extra().fallback.unwrap().external_id, "1429");

        // the user switches the fallback off: an (empty) AniList bundle replaces it
        let none = EpisodeBundle {
            source: "anilist",
            image_provider: Provider::Anilist,
            seasons: vec![],
            episodes: vec![],
            complete: false,
            filled: None,
        };
        f.apply(&input(&m, Some(&none), RefreshFields::all())).await;
        assert_eq!(
            f.episodes().await,
            vec![(1, 1, None, None), (1, 2, None, None)]
        );
        assert!(f.row().await.extra().fallback.is_none());
    }

    #[tokio::test]
    async fn related_titles_store_artwork_keys_and_open_questions_are_closed() {
        let f = fixture("anime").await;
        // an ambiguous item with stored candidates
        sqlx::query("UPDATE media_items SET metadata_state = 'ambiguous', extra = ? WHERE id = ?")
            .bind(r#"{"candidates":[{"provider":"anilist","externalId":"1","title":"X","score":0.5}]}"#)
            .bind(f.media)
            .execute(f.db.pool())
            .await
            .unwrap();
        let mut m = meta(Provider::Anilist, "16498", "Shingeki no Kyojin");
        m.extra.related = vec![crate::models::RelatedMedia {
            provider: Provider::Anilist,
            external_id: "20958".into(),
            title: "Season 2".into(),
            relation: "Sequel".into(),
            format: Some("TV".into()),
            year: Some(2017),
            poster: Some("https://img.example/s2.jpg".into()),
            library_id: None,
        }];
        f.apply(&input(&m, None, RefreshFields::all())).await;
        let row = f.row().await;
        assert!(row.extra().candidates.is_empty());
        let rel = &row.extra().related[0];
        let key = rel.poster.clone().unwrap();
        assert!(
            crate::metadata::artwork::is_valid_key(&key),
            "a cache key, not a URL: {key}"
        );
        assert!(
            !row.extra.contains("https://img.example"),
            "no remote URL is stored in the item"
        );
        let (kind,): (String,) =
            sqlx::query_as("SELECT kind FROM artwork_cache WHERE cache_key = ?")
                .bind(&key)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!(
            kind, "candidate",
            "fetched only when somebody looks at the details page"
        );
    }

    #[tokio::test]
    async fn resetting_forgets_the_provider_but_never_the_user() {
        let f = fixture("series").await;
        let local = f.local_episode(1, 1, true).await;
        let m = meta(Provider::Tmdb, "62560", "Mr. Robot");
        let b = bundle(
            "tmdb",
            vec![ep(1, 1, Some("One")), ep(1, 2, Some("Two"))],
            true,
        );
        f.apply(&input(&m, Some(&b), RefreshFields::all())).await;
        sqlx::query("INSERT INTO favorites(media_item_id, added_at) VALUES (?, 1)")
            .bind(f.media)
            .execute(f.db.pool())
            .await
            .unwrap();

        let mut tx = f.db.begin().await.unwrap();
        media::reset_provider_data(&mut tx, f.media).await.unwrap();
        tx.commit().await.unwrap();

        let row = f.row().await;
        assert_eq!(
            (row.title.as_str(), row.state()),
            ("Mr Robot", MetadataState::Pending),
            "back to the folder's own title"
        );
        assert!(
            row.metadata_provider.is_none()
                && row.description.is_none()
                && row.poster_cache_key.is_none()
        );
        assert_eq!(
            (
                row.extra.as_str(),
                row.genres.as_str(),
                row.external_ids.as_str()
            ),
            ("{}", "[]", "{}")
        );
        assert_eq!(f.episodes().await, vec![(1, 1, None, None)]);
        let fav: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM favorites")
            .fetch_one(f.db.pool())
            .await
            .unwrap();
        let prog: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM watch_progress WHERE episode_id = ?")
                .bind(local)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!((fav.0, prog.0), (1, 1));
        assert_eq!((row.local_episode_count, row.watched_local_count), (1, 1));
    }

    #[tokio::test]
    async fn the_local_season_hint_reflects_where_the_files_are() {
        let f = fixture("anime").await;
        let mut conn = f.db.pool().acquire().await.unwrap();
        assert_eq!(
            local_season_hint(&mut conn, f.media).await.unwrap(),
            SeasonHint::Empty
        );
        drop(conn);
        f.local_episode(2, 1, false).await;
        f.local_episode(2, 2, false).await;
        let mut conn = f.db.pool().acquire().await.unwrap();
        assert_eq!(
            local_season_hint(&mut conn, f.media).await.unwrap(),
            SeasonHint::Single(2)
        );
        drop(conn);
        f.local_episode(1, 1, false).await;
        let mut conn = f.db.pool().acquire().await.unwrap();
        assert_eq!(
            local_season_hint(&mut conn, f.media).await.unwrap(),
            SeasonHint::Mixed
        );
    }

    #[tokio::test]
    async fn a_record_without_a_title_is_refused_and_changes_nothing() {
        let f = fixture("series").await;
        let m = meta(Provider::Tmdb, "1", "   ");
        let mut tx = f.db.begin().await.unwrap();
        let err = apply(&mut tx, f.media, &input(&m, None, RefreshFields::all()))
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::InvalidInput(_)));
        tx.rollback().await.unwrap();
        assert_eq!(f.row().await.state(), MetadataState::Pending);
    }
}
