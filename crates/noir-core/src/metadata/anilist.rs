//! AniList GraphQL client (anime and anime movies).
//!
//! AniList needs no credentials. It is the primary source for the `anime` and
//! `anime-movie` categories: titles in three languages, synonyms, format,
//! status, episode counts, artwork, genres, tags, studios and relations.
//!
//! What AniList does **not** have is dependable per-episode data. The optional
//! `streamingEpisodes` list is third-party (Crunchyroll and friends), numbered
//! only through the free-text title, and often offset for split-cour seasons.
//! It is therefore used only when it is unambiguous and consistent with the
//! entry's own episode count - otherwise no episode data is reported at all and
//! the UI falls back to a plain "Episode 01". Nothing is ever invented.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use reqwest::header::ACCEPT;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

use super::http::HttpCore;
use super::models::{
    clean_image_url, display_title, Candidate, EpisodeMetadata, ImageRef, LinkDirection,
    MediaMetadata, SearchRequest, SeriesLink,
};
use crate::config::settings::TitleLanguage;
use crate::errors::{NoirError, Result};
use crate::models::{Category, MediaExtra, Provider, RelatedMedia};
use crate::util::sanitize_text;

pub const DEFAULT_ENDPOINT: &str = "https://graphql.anilist.co";

const PAGE_SIZE: u32 = 20;
const MAX_TAGS: usize = 12;
const MAX_RELATED: usize = 24;
const MAX_ALT_TITLES: usize = 30;

#[derive(Debug, Clone)]
pub struct AniListOptions {
    pub title_language: TitleLanguage,
    pub include_adult: bool,
}

pub struct AniListClient {
    http: Arc<HttpCore>,
    endpoint: String,
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// Fields shared by search, trending and details.
macro_rules! media_core {
    () => {
        r#"
        id
        idMal
        type
        format
        status
        title { romaji english native }
        synonyms
        description(asHtml: false)
        episodes
        duration
        season
        seasonYear
        startDate { year month day }
        averageScore
        meanScore
        popularity
        genres
        isAdult
        coverImage { extraLarge large medium }
        bannerImage
        "#
    };
}

const SEARCH_QUERY: &str = concat!(
    "query ($search: String, $page: Int, $perPage: Int, $formats: [MediaFormat], $adult: Boolean) {\n",
    "  Page(page: $page, perPage: $perPage) {\n",
    "    media(search: $search, type: ANIME, format_in: $formats, isAdult: $adult, sort: SEARCH_MATCH) {",
    media_core!(),
    "}\n  }\n}"
);

const TRENDING_QUERY: &str = concat!(
    "query ($page: Int, $perPage: Int, $formats: [MediaFormat], $adult: Boolean) {\n",
    "  Page(page: $page, perPage: $perPage) {\n",
    "    media(type: ANIME, format_in: $formats, isAdult: $adult, sort: TRENDING_DESC) {",
    media_core!(),
    "}\n  }\n}"
);

const DETAILS_QUERY: &str = concat!(
    "query ($id: Int!) {\n  Media(id: $id, type: ANIME) {",
    media_core!(),
    r#"
        tags { name rank isMediaSpoiler isGeneralSpoiler }
        studios(isMain: true) { nodes { name } }
        relations {
          edges {
            relationType(version: 2)
            node {
              id
              type
              format
              title { romaji english native }
              seasonYear
              startDate { year }
              coverImage { large medium }
            }
          }
        }
        streamingEpisodes { title thumbnail }
    "#,
    "  }\n}"
);

const PING_QUERY: &str = "query { Media(id: 1, type: ANIME) { id } }";

// ---------------------------------------------------------------------------
// Wire formats (only the fields NOIR reads)
// ---------------------------------------------------------------------------

/// GraphQL lists are nullable and so are their items; a `null` list or item is
/// an empty list / a skipped item, never an error.
fn lossy_vec<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<Option<T>>>::deserialize(d)?
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect())
}

#[derive(Deserialize)]
struct Gql<T> {
    data: Option<T>,
    #[serde(default, deserialize_with = "lossy_vec")]
    errors: Vec<GqlError>,
}

#[derive(Deserialize)]
struct GqlError {
    #[serde(default)]
    message: String,
    #[serde(default)]
    status: Option<u16>,
}

#[derive(Deserialize)]
struct PageData {
    #[serde(rename = "Page")]
    page: Option<PageWire>,
}

#[derive(Deserialize)]
struct PageWire {
    #[serde(default, deserialize_with = "lossy_vec")]
    media: Vec<WireMedia>,
}

#[derive(Deserialize)]
struct MediaData {
    #[serde(rename = "Media")]
    media: Option<WireMedia>,
}

#[derive(Deserialize, Default)]
struct WireTitle {
    #[serde(default)]
    romaji: Option<String>,
    #[serde(default)]
    english: Option<String>,
    #[serde(default)]
    native: Option<String>,
}

#[derive(Deserialize, Default)]
struct WireDate {
    #[serde(default)]
    year: Option<i32>,
    #[serde(default)]
    month: Option<u32>,
    #[serde(default)]
    day: Option<u32>,
}

#[derive(Deserialize, Default)]
struct WireCover {
    #[serde(default, rename = "extraLarge")]
    extra_large: Option<String>,
    #[serde(default)]
    large: Option<String>,
    #[serde(default)]
    medium: Option<String>,
}

#[derive(Deserialize)]
struct WireTag {
    #[serde(default)]
    name: String,
    #[serde(default)]
    rank: Option<i32>,
    #[serde(default, rename = "isMediaSpoiler")]
    is_media_spoiler: Option<bool>,
    #[serde(default, rename = "isGeneralSpoiler")]
    is_general_spoiler: Option<bool>,
}

#[derive(Deserialize)]
struct WireNamed {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize, Default)]
struct WireStudios {
    #[serde(default, deserialize_with = "lossy_vec")]
    nodes: Vec<WireNamed>,
}

#[derive(Deserialize)]
struct WireRelated {
    id: i64,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    title: WireTitle,
    #[serde(default, rename = "seasonYear")]
    season_year: Option<i32>,
    #[serde(default, rename = "startDate")]
    start_date: Option<WireDate>,
    #[serde(default, rename = "coverImage")]
    cover: Option<WireCover>,
}

#[derive(Deserialize)]
struct WireEdge {
    #[serde(default, rename = "relationType")]
    relation_type: Option<String>,
    #[serde(default)]
    node: Option<WireRelated>,
}

#[derive(Deserialize, Default)]
struct WireRelations {
    #[serde(default, deserialize_with = "lossy_vec")]
    edges: Vec<WireEdge>,
}

#[derive(Deserialize)]
struct WireStreaming {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    thumbnail: Option<String>,
}

#[derive(Deserialize)]
struct WireMedia {
    id: i64,
    #[serde(default, rename = "idMal")]
    id_mal: Option<i64>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    title: WireTitle,
    #[serde(default, deserialize_with = "lossy_vec")]
    synonyms: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    episodes: Option<u32>,
    #[serde(default)]
    duration: Option<u32>,
    #[serde(default)]
    season: Option<String>,
    #[serde(default, rename = "seasonYear")]
    season_year: Option<i32>,
    #[serde(default, rename = "startDate")]
    start_date: Option<WireDate>,
    #[serde(default, rename = "averageScore")]
    average_score: Option<f64>,
    #[serde(default, rename = "meanScore")]
    mean_score: Option<f64>,
    #[serde(default)]
    popularity: Option<f64>,
    #[serde(default, deserialize_with = "lossy_vec")]
    genres: Vec<String>,
    #[serde(default, rename = "isAdult")]
    is_adult: Option<bool>,
    #[serde(default, rename = "coverImage")]
    cover: Option<WireCover>,
    #[serde(default, rename = "bannerImage")]
    banner: Option<String>,
    #[serde(default, deserialize_with = "lossy_vec")]
    tags: Vec<WireTag>,
    #[serde(default)]
    studios: Option<WireStudios>,
    #[serde(default)]
    relations: Option<WireRelations>,
    #[serde(default, rename = "streamingEpisodes", deserialize_with = "lossy_vec")]
    streaming: Vec<WireStreaming>,
}

// ---------------------------------------------------------------------------
// Pure mapping helpers
// ---------------------------------------------------------------------------

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn clean_overview(s: &Option<String>) -> Option<String> {
    non_empty(s).map(sanitize_text).filter(|s| !s.is_empty())
}

/// AniList scores run 0-100 and `0`/`null` mean "not enough votes".
fn rating(w: &WireMedia) -> Option<f64> {
    let score = w
        .average_score
        .filter(|s| *s > 0.0)
        .or(w.mean_score.filter(|s| *s > 0.0))?;
    Some((score / 10.0 * 10.0).round() / 10.0)
}

/// The first airing date as `YYYY-MM-DD`, only when AniList knows all three parts (a partial date would
/// read as a wrong day).
fn start_date(w: &WireMedia) -> Option<String> {
    let d = w.start_date.as_ref()?;
    let (y, m, day) = (d.year?, d.month?, d.day?);
    ((1850..=2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&day))
        .then(|| format!("{y:04}-{m:02}-{day:02}"))
}

/// The PREQUEL / SEQUEL / PARENT relations to other anime, deduplicated, in the provider's order.
fn series_links(w: &WireMedia) -> Vec<SeriesLink> {
    let mut seen: HashSet<(u8, i64)> = HashSet::new();
    let mut out = Vec::new();
    for edge in w.relations.iter().flat_map(|r| r.edges.iter()) {
        let (Some(kind), Some(node)) = (edge.relation_type.as_deref(), edge.node.as_ref()) else {
            continue;
        };
        let direction = if kind.eq_ignore_ascii_case("SEQUEL") {
            LinkDirection::Sequel
        } else if kind.eq_ignore_ascii_case("PREQUEL") {
            LinkDirection::Prequel
        } else if kind.eq_ignore_ascii_case("PARENT") {
            LinkDirection::Parent
        } else {
            continue;
        };
        let is_anime = node
            .kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case("ANIME"));
        if !is_anime || !seen.insert((direction as u8, node.id)) {
            continue;
        }
        out.push(SeriesLink {
            direction,
            external_id: node.id.to_string(),
            format: node
                .format
                .as_deref()
                .map(|f| f.trim().to_ascii_uppercase())
                .filter(|f| !f.is_empty()),
        });
    }
    out
}

fn year(w: &WireMedia) -> Option<i32> {
    w.season_year
        .or(w.start_date.as_ref().and_then(|d| d.year))
        .filter(|y| (1850..=2200).contains(y))
}

/// `TV_SHORT` -> `TV Short`; used for display, the raw enum stays on candidates
/// because the matcher compares it.
pub fn format_label(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "TV" => "TV".into(),
        "TV_SHORT" => "TV Short".into(),
        "MOVIE" => "Movie".into(),
        "SPECIAL" => "Special".into(),
        "OVA" => "OVA".into(),
        "ONA" => "ONA".into(),
        "MUSIC" => "Music".into(),
        other => sentence_case(other),
    }
}

pub fn status_label(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "FINISHED" => "Finished".into(),
        "RELEASING" => "Releasing".into(),
        "NOT_YET_RELEASED" => "Not yet released".into(),
        "CANCELLED" => "Cancelled".into(),
        "HIATUS" => "Hiatus".into(),
        other => sentence_case(other),
    }
}

fn sentence_case(raw: &str) -> String {
    let s = raw.replace('_', " ").to_lowercase();
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn relation_label(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "SPIN_OFF" => "Spin-off".into(),
        "PARENT" => "Parent story".into(),
        other => sentence_case(other),
    }
}

fn relation_rank(raw: &str) -> u8 {
    match raw.to_ascii_uppercase().as_str() {
        "PREQUEL" => 0,
        "SEQUEL" => 1,
        "PARENT" => 2,
        "SIDE_STORY" => 3,
        "SPIN_OFF" => 4,
        "SUMMARY" => 5,
        "ALTERNATIVE" => 6,
        "COMPILATION" => 7,
        "CONTAINS" => 8,
        _ => 9,
    }
}

/// Relations that are about *other media* (the manga it was adapted from, a
/// character cameo ...) do not belong on a video library's details page.
fn is_relevant_relation(raw: &str) -> bool {
    !matches!(
        raw.to_ascii_uppercase().as_str(),
        "ADAPTATION" | "SOURCE" | "CHARACTER" | "OTHER"
    )
}

fn season_label(season: Option<&str>, year: Option<i32>) -> Option<String> {
    let season = match season?.to_ascii_uppercase().as_str() {
        "WINTER" => "Winter",
        "SPRING" => "Spring",
        "SUMMER" => "Summer",
        "FALL" => "Fall",
        _ => return None,
    };
    year.map(|y| format!("{season} {y}"))
}

fn image(url: Option<&String>, variant: &str) -> Option<ImageRef> {
    let url = clean_image_url(url?)?;
    Some(ImageRef {
        url,
        variant: variant.to_string(),
    })
}

fn push_unique(list: &mut Vec<String>, seen: &mut HashSet<String>, value: Option<&str>) {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return;
    };
    if list.len() < MAX_ALT_TITLES && seen.insert(v.to_lowercase()) {
        list.push(v.to_string());
    }
}

static RE_EPISODE_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:episode|ep\.?)\s*(\d{1,4})\s*(?:[-–—:.]\s*(.*?))?\s*$").unwrap()
});

/// Builds episode records out of AniList's `streamingEpisodes` - or nothing.
///
/// The list is a by-product of third-party streaming sites and is numbered only
/// through free text ("Episode 5 - Title"). It is used only when it is safe:
/// every item must be numbered, a number must not carry two different titles
/// and - when AniList knows how many episodes the entry has - no number may lie
/// outside `1..=episodes`, which is the signature of split-cour numbering that
/// would attach titles to the wrong files.
fn streaming_episodes(items: &[WireStreaming], total: Option<u32>) -> Vec<EpisodeMetadata> {
    let mut by_number: BTreeMap<i32, (Option<String>, Option<ImageRef>)> = BTreeMap::new();
    let mut conflicted: HashSet<i32> = HashSet::new();

    for item in items {
        let Some(raw) = item.title.as_deref() else {
            continue;
        };
        let Some(caps) = RE_EPISODE_TITLE.captures(raw) else {
            continue;
        };
        let Ok(number) = caps[1].parse::<i32>() else {
            continue;
        };
        let title = caps
            .get(2)
            .map(|m| sanitize_text(m.as_str()))
            .filter(|t| !t.is_empty());
        let still = image(item.thumbnail.as_ref(), "stream");

        if let Some(existing) = by_number.get_mut(&number) {
            if existing.0 != title && existing.0.is_some() && title.is_some() {
                conflicted.insert(number);
            } else {
                if existing.0.is_none() {
                    existing.0 = title;
                }
                if existing.1.is_none() {
                    existing.1 = still;
                }
            }
        } else {
            by_number.insert(number, (title, still));
        }
    }
    for n in &conflicted {
        by_number.remove(n);
    }

    if by_number
        .keys()
        .any(|n| *n < 1 || total.is_some_and(|t| *n as u32 > t))
    {
        return Vec::new();
    }
    by_number
        .into_iter()
        .map(|(number, (title, still))| EpisodeMetadata {
            season: 1,
            number,
            title,
            overview: None,
            air_date: None,
            runtime_minutes: None,
            still,
            rating: None,
            vote_count: None,
        })
        .collect()
}

/// Which AniList formats an automatic search looks at for a category.
fn formats_for(category: Category) -> Option<Vec<&'static str>> {
    match category {
        Category::Anime => Some(vec!["TV", "TV_SHORT", "ONA", "OVA", "SPECIAL"]),
        Category::AnimeMovie => Some(vec!["MOVIE", "OVA", "SPECIAL"]),
        _ => None,
    }
}

impl AniListClient {
    pub fn new(http: Arc<HttpCore>, endpoint: impl Into<String>) -> Self {
        Self {
            http,
            endpoint: endpoint.into(),
        }
    }

    pub fn http(&self) -> &Arc<HttpCore> {
        &self.http
    }

    /// `Ok(None)` when AniList says the item does not exist.
    async fn post<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<Option<T>> {
        let body = json!({ "query": query, "variables": variables });
        let url = self.endpoint.clone();
        let resp = self
            .http
            .execute(|c| c.post(&url).header(ACCEPT, "application/json").json(&body))
            .await?;
        if resp.is_not_found() {
            return Ok(None);
        }
        let parsed: Gql<T> = resp.json(self.http.provider())?;
        match (parsed.data, parsed.errors.first()) {
            (Some(data), _) => Ok(Some(data)),
            (None, Some(e)) if e.status == Some(404) => Ok(None),
            (None, Some(e)) => Err(NoirError::Provider {
                provider: self.http.provider().to_string(),
                detail: if e.message.trim().is_empty() {
                    "the query was rejected".to_string()
                } else {
                    e.message.chars().take(160).collect()
                },
            }),
            (None, None) => Err(NoirError::Provider {
                provider: self.http.provider().to_string(),
                detail: "the response contained no data".to_string(),
            }),
        }
    }

    fn candidate(&self, w: &WireMedia, opts: &AniListOptions) -> Option<Candidate> {
        let title = display_title(
            opts.title_language,
            non_empty(&w.title.english),
            non_empty(&w.title.romaji),
            non_empty(&w.title.native),
        )?;
        let mut seen: HashSet<String> = HashSet::from([title.to_lowercase()]);
        let mut original_title = None;
        if let Some(native) = non_empty(&w.title.native) {
            if seen.insert(native.to_lowercase()) {
                original_title = Some(native.to_string());
            }
        }
        let mut alt_titles = Vec::new();
        push_unique(&mut alt_titles, &mut seen, non_empty(&w.title.romaji));
        push_unique(&mut alt_titles, &mut seen, non_empty(&w.title.english));
        for s in &w.synonyms {
            push_unique(&mut alt_titles, &mut seen, Some(s));
        }
        Some(Candidate {
            provider: Provider::Anilist,
            external_id: w.id.to_string(),
            title,
            original_title,
            alt_titles,
            year: year(w),
            overview: clean_overview(&w.description),
            poster: w.cover.as_ref().and_then(|c| {
                image(
                    c.large
                        .as_ref()
                        .or(c.extra_large.as_ref())
                        .or(c.medium.as_ref()),
                    "large",
                )
            }),
            rating: rating(w),
            popularity: w.popularity,
            format: w.format.clone(),
            episode_count: w.episodes.filter(|e| *e > 0),
            adult: w.is_adult.unwrap_or(false),
        })
    }

    fn page_variables(&self, formats: Option<Vec<&str>>, opts: &AniListOptions) -> Value {
        json!({
            "page": 1,
            "perPage": PAGE_SIZE,
            "formats": formats,
            "adult": if opts.include_adult { Value::Null } else { Value::Bool(false) },
        })
    }

    pub async fn search(
        &self,
        req: &SearchRequest,
        opts: &AniListOptions,
    ) -> Result<Vec<Candidate>> {
        let title = req.title.trim();
        if title.is_empty() {
            return Ok(Vec::new());
        }
        let formats = if req.all_formats {
            None
        } else {
            formats_for(req.category)
        };
        let mut vars = self.page_variables(formats, opts);
        vars["search"] = Value::String(title.to_string());
        let data: Option<PageData> = self.post(SEARCH_QUERY, vars).await?;
        Ok(data
            .and_then(|d| d.page)
            .map(|p| p.media)
            .unwrap_or_default()
            .iter()
            .filter(|m| {
                m.kind
                    .as_deref()
                    .map(|k| k.eq_ignore_ascii_case("ANIME"))
                    .unwrap_or(true)
            })
            .filter_map(|m| self.candidate(m, opts))
            .filter(|c| opts.include_adult || !c.adult)
            .collect())
    }

    pub async fn trending(&self, opts: &AniListOptions) -> Result<Vec<Candidate>> {
        let vars = self.page_variables(Some(vec!["TV", "TV_SHORT", "MOVIE", "ONA", "OVA"]), opts);
        let data: Option<PageData> = self.post(TRENDING_QUERY, vars).await?;
        Ok(data
            .and_then(|d| d.page)
            .map(|p| p.media)
            .unwrap_or_default()
            .iter()
            .filter_map(|m| self.candidate(m, opts))
            .filter(|c| opts.include_adult || !c.adult)
            .collect())
    }

    pub async fn details(&self, id: &str, opts: &AniListOptions) -> Result<MediaMetadata> {
        let numeric: i64 = id
            .parse()
            .ok()
            .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
            .ok_or_else(|| NoirError::invalid(format!("'{id}' is not an AniList id")))?;
        let data: Option<MediaData> = self.post(DETAILS_QUERY, json!({ "id": numeric })).await?;
        let media = data
            .and_then(|d| d.media)
            .ok_or_else(|| NoirError::not_found(format!("AniList anime {numeric}")))?;
        self.map_details(&media, opts)
            .ok_or_else(|| NoirError::Provider {
                provider: self.http.provider().to_string(),
                detail: "the entry has no title".to_string(),
            })
    }

    fn map_details(&self, w: &WireMedia, opts: &AniListOptions) -> Option<MediaMetadata> {
        let base = self.candidate(w, opts)?;
        let is_movie = w
            .format
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case("MOVIE"));

        let mut external_ids = BTreeMap::new();
        external_ids.insert("anilist".to_string(), w.id.to_string());
        if let Some(mal) = w.id_mal.filter(|m| *m > 0) {
            external_ids.insert("mal".to_string(), mal.to_string());
        }

        // tags: best-ranked first, spoilers never shown
        let mut tags: Vec<&WireTag> = w
            .tags
            .iter()
            .filter(|t| {
                !t.name.trim().is_empty()
                    && !t.is_media_spoiler.unwrap_or(false)
                    && !t.is_general_spoiler.unwrap_or(false)
            })
            .collect();
        tags.sort_by_key(|t| std::cmp::Reverse(t.rank.unwrap_or(0)));
        let tags: Vec<String> = tags
            .iter()
            .take(MAX_TAGS)
            .map(|t| t.name.trim().to_string())
            .collect();

        let studios: Vec<String> = w
            .studios
            .as_ref()
            .map(|s| {
                s.nodes
                    .iter()
                    .map(|n| n.name.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let mut related: Vec<(u8, RelatedMedia)> = Vec::new();
        let mut is_sequel = false;
        let mut seen_related: HashSet<i64> = HashSet::new();
        for edge in w.relations.iter().flat_map(|r| r.edges.iter()) {
            let (Some(kind), Some(node)) = (edge.relation_type.as_deref(), edge.node.as_ref())
            else {
                continue;
            };
            if !node
                .kind
                .as_deref()
                .map(|k| k.eq_ignore_ascii_case("ANIME"))
                .unwrap_or(false)
            {
                continue;
            }
            if kind.eq_ignore_ascii_case("PREQUEL") {
                is_sequel = true;
            }
            if !is_relevant_relation(kind) || !seen_related.insert(node.id) {
                continue;
            }
            let Some(title) = display_title(
                opts.title_language,
                non_empty(&node.title.english),
                non_empty(&node.title.romaji),
                non_empty(&node.title.native),
            ) else {
                continue;
            };
            related.push((
                relation_rank(kind),
                RelatedMedia {
                    provider: Provider::Anilist,
                    external_id: node.id.to_string(),
                    title,
                    relation: relation_label(kind),
                    format: node.format.as_deref().map(format_label),
                    year: node
                        .season_year
                        .or(node.start_date.as_ref().and_then(|d| d.year))
                        .filter(|y| (1850..=2200).contains(y)),
                    poster: node
                        .cover
                        .as_ref()
                        .and_then(|c| image(c.large.as_ref().or(c.medium.as_ref()), "large"))
                        .map(|i| i.url),
                    library_id: None,
                },
            ));
        }
        related.sort_by_key(|(rank, _)| *rank);
        let related: Vec<RelatedMedia> = related
            .into_iter()
            .take(MAX_RELATED)
            .map(|(_, r)| r)
            .collect();

        let poster = w.cover.as_ref().and_then(|c| {
            image(
                c.extra_large
                    .as_ref()
                    .or(c.large.as_ref())
                    .or(c.medium.as_ref()),
                "extraLarge",
            )
        });

        let extra = MediaExtra {
            title_english: non_empty(&w.title.english).map(str::to_string),
            title_romaji: non_empty(&w.title.romaji).map(str::to_string),
            title_native: non_empty(&w.title.native).map(str::to_string),
            format: w.format.as_deref().map(format_label),
            status: w.status.as_deref().map(status_label),
            season_label: season_label(w.season.as_deref(), year(w)),
            episode_duration_minutes: if is_movie {
                None
            } else {
                w.duration.filter(|d| *d > 0)
            },
            tags,
            studios,
            related,
            ..MediaExtra::default()
        };

        let episode_count = w.episodes.filter(|e| *e > 0);
        Some(MediaMetadata {
            provider: Provider::Anilist,
            external_id: base.external_id,
            title: base.title,
            original_title: base.original_title,
            alt_titles: base.alt_titles,
            year: base.year,
            overview: base.overview,
            rating: base.rating,
            vote_count: None,
            popularity: w.popularity,
            genres: w
                .genres
                .iter()
                .map(|g| g.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect(),
            runtime_minutes: if is_movie {
                w.duration.filter(|d| *d > 0)
            } else {
                None
            },
            // AniList models every cour as its own entry
            season_count: None,
            episode_count,
            poster,
            backdrop: image(w.banner.as_ref(), "banner"),
            extra,
            external_ids,
            seasons: Vec::new(),
            episodes: if is_movie {
                Vec::new()
            } else {
                streaming_episodes(&w.streaming, episode_count)
            },
            is_sequel,
            series_links: Some(series_links(w)),
            start_date: start_date(w),
        })
    }

    /// Cheap reachability probe for Settings ("Test connection").
    pub async fn ping(&self) -> Result<()> {
        let data: Option<MediaData> = self.post(PING_QUERY, json!({})).await?;
        match data.and_then(|d| d.media) {
            Some(_) => Ok(()),
            None => Err(NoirError::Provider {
                provider: self.http.provider().to_string(),
                detail: "the probe query returned nothing".to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::http::HttpConfig;
    use std::time::Duration;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn http() -> Arc<HttpCore> {
        Arc::new(
            HttpCore::new(HttpConfig {
                requests_per_second: 0.0,
                base_backoff: Duration::from_millis(2),
                max_backoff: Duration::from_millis(10),
                max_retry_after: Duration::from_secs(2),
                ..HttpConfig::anilist()
            })
            .unwrap(),
        )
    }

    fn client(server: &MockServer) -> AniListClient {
        AniListClient::new(http(), format!("{}/graphql", server.uri()))
    }

    fn opts() -> AniListOptions {
        AniListOptions {
            title_language: TitleLanguage::English,
            include_adult: false,
        }
    }

    fn request(title: &str, category: Category, all_formats: bool) -> SearchRequest {
        SearchRequest {
            title: title.into(),
            year: None,
            category,
            all_formats,
        }
    }

    fn page(media: Value) -> Value {
        json!({"data": {"Page": {"media": media}}})
    }

    fn aot() -> Value {
        json!({
            "id": 16498, "idMal": 16498, "type": "ANIME", "format": "TV", "status": "FINISHED",
            "title": {"romaji": "Shingeki no Kyojin", "english": "Attack on Titan", "native": "進撃の巨人"},
            "synonyms": ["AoT", "Attack on Titan", null, "  "],
            "description": "Centuries ago, mankind was slaughtered.<br><br>~!Spoiler text!~(Source: Kodansha)",
            "episodes": 25, "duration": 24, "season": "SPRING", "seasonYear": 2013, "startDate": {"year": 2013},
            "averageScore": 84, "meanScore": 83, "popularity": 700000, "genres": ["Action", null, "Drama"], "isAdult": false,
            "coverImage": {"extraLarge": "https://s4.anilist.co/file/xl.jpg", "large": "https://s4.anilist.co/file/l.jpg", "medium": "https://s4.anilist.co/file/m.jpg"},
            "bannerImage": "https://s4.anilist.co/file/banner.jpg"
        })
    }

    #[tokio::test]
    async fn search_maps_titles_ratings_and_artwork() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(header("content-type", "application/json"))
            .and(body_partial_json(
                json!({"variables": {"search": "Attack on Titan", "adult": false}}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([aot()]))))
            .expect(1)
            .mount(&server)
            .await;
        let found = client(&server)
            .search(&request("Attack on Titan", Category::Anime, false), &opts())
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        let c = &found[0];
        assert_eq!(
            (c.external_id.as_str(), c.title.as_str(), c.year),
            ("16498", "Attack on Titan", Some(2013))
        );
        assert_eq!(c.original_title.as_deref(), Some("進撃の巨人"));
        // the duplicate "Attack on Titan" synonym, the null and the blank one are gone
        assert_eq!(c.alt_titles, vec!["Shingeki no Kyojin", "AoT"]);
        assert_eq!(c.rating, Some(8.4));
        assert_eq!(
            (c.format.as_deref(), c.episode_count, c.adult),
            (Some("TV"), Some(25), false)
        );
        assert_eq!(
            c.poster.as_ref().unwrap().url,
            "https://s4.anilist.co/file/l.jpg"
        );
        let overview = c.overview.as_deref().unwrap();
        assert!(overview.starts_with("Centuries ago, mankind was slaughtered."));
        assert!(!overview.contains("Spoiler"), "{overview}");
        assert!(c.all_titles().any(|t| t == "AoT"));
    }

    #[tokio::test]
    async fn the_title_language_preference_chooses_the_display_title() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([aot()]))))
            .mount(&server)
            .await;
        let c = client(&server);
        for (lang, title, original) in [
            (
                TitleLanguage::Romaji,
                "Shingeki no Kyojin",
                Some("進撃の巨人"),
            ),
            (TitleLanguage::Native, "進撃の巨人", None),
        ] {
            let o = AniListOptions {
                title_language: lang,
                include_adult: false,
            };
            let found = c
                .search(&request("x", Category::Anime, false), &o)
                .await
                .unwrap();
            assert_eq!(found[0].title, title);
            assert_eq!(found[0].original_title.as_deref(), original);
            assert!(
                found[0].all_titles().any(|t| t == "Attack on Titan"),
                "every title stays searchable"
            );
        }
    }

    #[tokio::test]
    async fn automatic_searches_filter_by_format_and_manual_ones_do_not() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(
                json!({"variables": {"formats": ["TV", "TV_SHORT", "ONA", "OVA", "SPECIAL"]}}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([]))))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(
                json!({"variables": {"formats": ["MOVIE", "OVA", "SPECIAL"]}}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([]))))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"formats": null}})))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([]))))
            .expect(1)
            .mount(&server)
            .await;
        let c = client(&server);
        c.search(&request("a", Category::Anime, false), &opts())
            .await
            .unwrap();
        c.search(&request("a", Category::AnimeMovie, false), &opts())
            .await
            .unwrap();
        c.search(&request("a", Category::Anime, true), &opts())
            .await
            .unwrap();
        // nothing to search for: no request at all
        assert!(c
            .search(&request("  ", Category::Anime, false), &opts())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn adult_titles_are_excluded_unless_the_user_opted_in() {
        let server = MockServer::start().await;
        let mut adult = aot();
        adult["id"] = json!(2);
        adult["isAdult"] = json!(true);
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"adult": null}})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(page(json!([aot(), adult.clone()]))),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"adult": false}})))
            // even if the server ignored the filter, adult entries are dropped locally
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([aot(), adult]))))
            .mount(&server)
            .await;
        let c = client(&server);
        let hidden = c
            .search(&request("x", Category::Anime, false), &opts())
            .await
            .unwrap();
        assert_eq!(hidden.len(), 1);
        let shown = c
            .search(
                &request("x", Category::Anime, false),
                &AniListOptions {
                    include_adult: true,
                    ..opts()
                },
            )
            .await
            .unwrap();
        assert_eq!(shown.len(), 2);
    }

    #[tokio::test]
    async fn missing_or_null_fields_never_break_a_result() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([
                {"id": 5, "title": {"romaji": "Only Romaji", "english": null, "native": null}, "synonyms": null, "genres": null,
                 "episodes": null, "averageScore": null, "meanScore": 0, "coverImage": null, "description": null, "seasonYear": null, "startDate": {"year": null}},
                null,
                {"id": 6, "title": {"romaji": null, "english": null, "native": null}}
            ]))))
            .mount(&server)
            .await;
        let found = client(&server)
            .search(&request("x", Category::Anime, false), &opts())
            .await
            .unwrap();
        assert_eq!(
            found.len(),
            1,
            "an entry without any title cannot be shown or matched"
        );
        let c = &found[0];
        assert_eq!(c.title, "Only Romaji");
        assert_eq!((c.year, c.rating, c.episode_count), (None, None, None));
        assert!(
            c.poster.is_none()
                && c.overview.is_none()
                && c.alt_titles.is_empty()
                && c.original_title.is_none()
        );
    }

    #[tokio::test]
    async fn details_map_the_whole_record() {
        let server = MockServer::start().await;
        let mut full = aot();
        full["tags"] = json!([
            {"name": "Gore", "rank": 90, "isMediaSpoiler": false, "isGeneralSpoiler": false},
            {"name": "Twist Ending", "rank": 95, "isMediaSpoiler": true, "isGeneralSpoiler": false},
            {"name": "Military", "rank": 80, "isMediaSpoiler": false, "isGeneralSpoiler": false},
            {"name": "Ancient Rome", "rank": 99, "isMediaSpoiler": false, "isGeneralSpoiler": true},
            {"name": "", "rank": 50}
        ]);
        full["studios"] = json!({"nodes": [{"name": "Wit Studio"}, null]});
        full["relations"] = json!({"edges": [
            {"relationType": "ADAPTATION", "node": {"id": 53390, "type": "MANGA", "format": "MANGA", "title": {"romaji": "Shingeki no Kyojin"}}},
            {"relationType": "SEQUEL", "node": {"id": 20958, "type": "ANIME", "format": "TV", "title": {"romaji": "Shingeki no Kyojin 2", "english": "Attack on Titan Season 2"}, "seasonYear": 2017, "coverImage": {"large": "https://s4.anilist.co/file/s2.jpg"}}},
            {"relationType": "SIDE_STORY", "node": {"id": 99, "type": "ANIME", "format": "OVA", "title": {"romaji": "Ilse no Techou"}, "startDate": {"year": 2014}}},
            {"relationType": "CHARACTER", "node": {"id": 7, "type": "ANIME", "format": "TV", "title": {"romaji": "Cameo"}}},
            {"relationType": "SPIN_OFF", "node": {"id": 100, "type": "ANIME", "format": "TV_SHORT", "title": {"romaji": "Kyojin Chuugakkou"}}},
            {"relationType": "SEQUEL", "node": {"id": 20958, "type": "ANIME", "format": "TV", "title": {"romaji": "dup"}}},
            null
        ]});
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"id": 16498}})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": full}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let m = client(&server).details("16498", &opts()).await.unwrap();
        assert_eq!(
            (m.title.as_str(), m.year, m.episode_count, m.runtime_minutes),
            ("Attack on Titan", Some(2013), Some(25), None)
        );
        assert_eq!(m.extra.episode_duration_minutes, Some(24));
        assert_eq!(m.extra.format.as_deref(), Some("TV"));
        assert_eq!(m.extra.status.as_deref(), Some("Finished"));
        assert_eq!(m.extra.season_label.as_deref(), Some("Spring 2013"));
        assert_eq!(m.extra.title_romaji.as_deref(), Some("Shingeki no Kyojin"));
        assert_eq!(m.extra.title_native.as_deref(), Some("進撃の巨人"));
        assert_eq!(m.extra.studios, vec!["Wit Studio"]);
        assert_eq!(
            m.extra.tags,
            vec!["Gore", "Military"],
            "spoiler tags are hidden, best rank first"
        );
        assert_eq!(m.genres, vec!["Action", "Drama"]);
        assert_eq!(
            m.external_ids.get("anilist").map(String::as_str),
            Some("16498")
        );
        assert_eq!(m.external_ids.get("mal").map(String::as_str), Some("16498"));
        assert_eq!(
            m.poster.as_ref().unwrap().url,
            "https://s4.anilist.co/file/xl.jpg"
        );
        assert_eq!(
            m.backdrop.as_ref().unwrap().url,
            "https://s4.anilist.co/file/banner.jpg"
        );
        assert_eq!(m.rating, Some(8.4));
        assert!(
            m.seasons.is_empty() && m.season_count.is_none(),
            "AniList has one entry per cour"
        );
        assert!(!m.is_sequel);

        let rel: Vec<_> = m
            .extra
            .related
            .iter()
            .map(|r| {
                (
                    r.external_id.as_str(),
                    r.relation.as_str(),
                    r.title.as_str(),
                )
            })
            .collect();
        assert_eq!(
            rel,
            vec![
                ("20958", "Sequel", "Attack on Titan Season 2"),
                ("99", "Side story", "Ilse no Techou"),
                ("100", "Spin-off", "Kyojin Chuugakkou"),
            ],
            "manga adaptations, character cameos and duplicates are dropped; important relations come first"
        );
        assert_eq!(m.extra.related[0].year, Some(2017));
        assert_eq!(
            m.extra.related[0].poster.as_deref(),
            Some("https://s4.anilist.co/file/s2.jpg")
        );
        assert_eq!(m.extra.related[1].year, Some(2014));
        assert_eq!(m.extra.related[2].format.as_deref(), Some("TV Short"));
    }

    #[tokio::test]
    async fn a_prequel_marks_the_entry_as_a_sequel() {
        let server = MockServer::start().await;
        let mut sequel = aot();
        sequel["relations"] = json!({"edges": [{"relationType": "PREQUEL", "node": {"id": 1, "type": "ANIME", "format": "TV", "title": {"romaji": "First"}}}]});
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": sequel}})),
            )
            .mount(&server)
            .await;
        let m = client(&server).details("20958", &opts()).await.unwrap();
        assert!(m.is_sequel);
        assert_eq!(m.extra.related[0].relation, "Prequel");
    }

    #[tokio::test]
    async fn movies_report_a_runtime_and_no_episode_data() {
        let server = MockServer::start().await;
        let movie = json!({
            "id": 21519, "idMal": 32281, "type": "ANIME", "format": "MOVIE", "status": "FINISHED",
            "title": {"romaji": "Kimi no Na wa.", "english": "Your Name.", "native": "君の名は。"},
            "episodes": 1, "duration": 107, "seasonYear": 2016, "averageScore": 86,
            "streamingEpisodes": [{"title": "Episode 1 - Your Name.", "thumbnail": "https://t.example/1.jpg"}]
        });
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": movie}})),
            )
            .mount(&server)
            .await;
        let m = client(&server).details("21519", &opts()).await.unwrap();
        assert_eq!(
            (
                m.runtime_minutes,
                m.extra.episode_duration_minutes,
                m.episode_count
            ),
            (Some(107), None, Some(1))
        );
        assert!(m.episodes.is_empty());
        assert_eq!(m.extra.format.as_deref(), Some("Movie"));
    }

    fn streaming(items: &[(&str, Option<&str>)]) -> Vec<WireStreaming> {
        items
            .iter()
            .map(|(t, th)| WireStreaming {
                title: Some((*t).to_string()),
                thumbnail: th.map(str::to_string),
            })
            .collect()
    }

    #[test]
    fn streaming_titles_become_episodes_when_they_are_consistent() {
        let items = streaming(&[
            ("Episode 2 - The Second", Some("https://t.example/2.jpg")),
            (
                "Episode 1 - To You, in 2000 Years",
                Some("https://t.example/1.jpg"),
            ),
            ("Episode 3", None),
            ("EP. 4: Four", Some("javascript:alert(1)")),
            ("Behind the scenes", None),
            (
                "Episode 1 - To You, in 2000 Years",
                Some("https://other.example/1.jpg"),
            ),
        ]);
        let eps = streaming_episodes(&items, Some(4));
        let view: Vec<_> = eps.iter().map(|e| (e.number, e.title.as_deref())).collect();
        assert_eq!(
            view,
            vec![
                (1, Some("To You, in 2000 Years")),
                (2, Some("The Second")),
                (3, None),
                (4, Some("Four"))
            ]
        );
        assert_eq!(
            eps[0].still.as_ref().unwrap().url,
            "https://t.example/1.jpg",
            "the first thumbnail wins"
        );
        assert!(eps[3].still.is_none(), "an unsafe thumbnail URL is dropped");
        assert!(eps
            .iter()
            .all(|e| e.season == 1 && e.overview.is_none() && e.air_date.is_none()));
    }

    #[test]
    fn conflicting_titles_for_one_number_are_dropped() {
        let items = streaming(&[
            ("Episode 1 - One", None),
            ("Episode 1 - Uno", None),
            ("Episode 2 - Two", None),
        ]);
        let eps = streaming_episodes(&items, Some(12));
        assert_eq!(eps.iter().map(|e| e.number).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn offset_numbering_is_distrusted_entirely() {
        // a split-cour season whose streaming episodes continue at 13 would label the wrong files
        let items = streaming(&[
            ("Episode 13 - Thirteen", None),
            ("Episode 14 - Fourteen", None),
        ]);
        assert!(streaming_episodes(&items, Some(12)).is_empty());
        // number zero is not an episode either
        assert!(streaming_episodes(&streaming(&[("Episode 0 - Prologue", None)]), None).is_empty());
        // while airing (no total yet) there is nothing to contradict
        assert_eq!(streaming_episodes(&items, None).len(), 2);
    }

    #[tokio::test]
    async fn unknown_ids_are_not_found_in_both_ways_anilist_reports_them() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"id": 1}})))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"data": {"Media": null}, "errors": [{"message": "Not Found.", "status": 404}]})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"id": 2}})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": null}})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"id": 3}})))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"data": null, "errors": [{"message": "Not Found.", "status": 404}]}),
            ))
            .mount(&server)
            .await;
        let c = client(&server);
        for id in ["1", "2", "3"] {
            assert!(
                matches!(
                    c.details(id, &opts()).await.unwrap_err(),
                    NoirError::NotFound(_)
                ),
                "{id}"
            );
        }
        for bad in ["", "abc", "0", "-4", "1; drop", "99999999999"] {
            assert!(
                matches!(
                    c.details(bad, &opts()).await.unwrap_err(),
                    NoirError::InvalidInput(_)
                ),
                "{bad:?}"
            );
        }
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            3,
            "invalid ids never reach the network"
        );
    }

    #[tokio::test]
    async fn graphql_errors_are_reported_briefly() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": null, "errors": [{"message": "Variable \"$id\" got invalid value", "status": 400}]})))
            .mount(&server)
            .await;
        match client(&server).details("5", &opts()).await.unwrap_err() {
            NoirError::Provider { provider, detail } => {
                assert_eq!(provider, "AniList");
                assert!(detail.contains("invalid value"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn rate_limits_are_waited_out_and_retried() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "0")
                    .set_body_json(
                        json!({"errors": [{"message": "Too Many Requests.", "status": 429}]}),
                    ),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([aot()]))))
            .mount(&server)
            .await;
        let found = client(&server)
            .search(&request("x", Category::Anime, false), &opts())
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn trending_excludes_adult_entries_and_music() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"variables": {"formats": ["TV", "TV_SHORT", "MOVIE", "ONA", "OVA"], "adult": false}})))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([aot()]))))
            .expect(1)
            .mount(&server)
            .await;
        let t = client(&server).trending(&opts()).await.unwrap();
        assert_eq!(t[0].title, "Attack on Titan");
        let sent = &server.received_requests().await.unwrap()[0];
        let body: Value = serde_json::from_slice(&sent.body).unwrap();
        assert!(body["query"].as_str().unwrap().contains("TRENDING_DESC"));
    }

    #[tokio::test]
    async fn ping_succeeds_only_when_anilist_answers_properly() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": {"id": 1}}})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>captive portal</html>"))
            .mount(&server)
            .await;
        let c = client(&server);
        c.ping().await.unwrap();
        let err = c.ping().await.unwrap_err();
        assert!(matches!(err, NoirError::Provider { .. }), "{err:?}");
        assert!(!format!("{err}").contains("captive"));
    }

    #[test]
    fn labels_are_readable() {
        assert_eq!(format_label("TV_SHORT"), "TV Short");
        assert_eq!(format_label("movie"), "Movie");
        assert_eq!(format_label("SOMETHING_NEW"), "Something new");
        assert_eq!(status_label("NOT_YET_RELEASED"), "Not yet released");
        assert_eq!(relation_label("SIDE_STORY"), "Side story");
        assert_eq!(relation_label("PARENT"), "Parent story");
        assert_eq!(
            season_label(Some("FALL"), Some(2023)).as_deref(),
            Some("Fall 2023")
        );
        assert_eq!(season_label(Some("FALL"), None), None);
        assert_eq!(season_label(Some("MONSOON"), Some(2023)), None);
    }

    #[test]
    fn the_queries_ask_for_what_the_mapper_reads() {
        for q in [SEARCH_QUERY, TRENDING_QUERY, DETAILS_QUERY] {
            for needle in [
                "title { romaji english native }",
                "coverImage",
                "episodes",
                "isAdult",
                "description(asHtml: false)",
            ] {
                assert!(q.contains(needle), "{needle}");
            }
            assert_eq!(
                q.matches('{').count(),
                q.matches('}').count(),
                "balanced braces:\n{q}"
            );
        }
        assert!(
            DETAILS_QUERY.contains("relationType(version: 2)")
                && DETAILS_QUERY.contains("streamingEpisodes")
        );
        assert!(
            !SEARCH_QUERY.contains("relations"),
            "list queries stay light"
        );
    }
}
