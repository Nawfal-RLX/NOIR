//! TMDB (The Movie Database) API v3 client.
//!
//! Used for movies and series and, optionally, as the episode-level fallback for
//! anime. The client only talks HTTP and translates responses into the
//! provider-neutral types of [`super::models`]; caching, matching and writing to
//! the library happen one layer up.
//!
//! Authentication follows the user's credential: a v3 *API key* is sent as the
//! `api_key` query parameter, a v4 *read access token* as a bearer token. The
//! credential is looked up per request, so changing it in Settings takes effect
//! immediately - and it never appears in a log line or an error message.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use reqwest::header::ACCEPT;
use reqwest::RequestBuilder;
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::http::HttpCore;
use super::models::{
    clean_image_url, Candidate, EpisodeMetadata, ImageConfig, ImageRef, MediaMetadata,
    SeasonDetails, SeasonInfo,
};
use crate::config::secrets::{CredentialKind, TmdbCredential};
use crate::errors::{NoirError, Result};
use crate::models::{MediaExtra, Provider};
use crate::util::sanitize_text;

pub const DEFAULT_API_BASE: &str = "https://api.themoviedb.org/3";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TmdbKind {
    Movie,
    Tv,
}

impl TmdbKind {
    fn path(self) -> &'static str {
        match self {
            TmdbKind::Movie => "movie",
            TmdbKind::Tv => "tv",
        }
    }
    pub fn as_str(self) -> &'static str {
        self.path()
    }
}

#[derive(Debug, Clone)]
pub struct TmdbOptions {
    /// BCP-47 language, e.g. `en-US`.
    pub language: String,
    pub include_adult: bool,
}

type CredentialFn = dyn Fn() -> Option<TmdbCredential> + Send + Sync;

pub struct TmdbClient {
    http: Arc<HttpCore>,
    base: String,
    credential: Arc<CredentialFn>,
    images: RwLock<ImageConfig>,
}

// ---------------------------------------------------------------------------
// Wire formats (only the fields NOIR reads)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

#[derive(Deserialize, Default)]
struct WireListItem {
    id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<u32>,
    #[serde(default)]
    popularity: Option<f64>,
    #[serde(default)]
    adult: Option<bool>,
}

#[derive(Deserialize)]
struct WireGenre {
    name: String,
}

#[derive(Deserialize)]
struct WireNamed {
    name: String,
}

#[derive(Deserialize, Default)]
struct WireExternalIds {
    #[serde(default)]
    imdb_id: Option<String>,
    #[serde(default)]
    tvdb_id: Option<i64>,
    #[serde(default)]
    wikidata_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct WireAltTitles {
    /// movies
    #[serde(default)]
    titles: Vec<WireAltTitle>,
    /// series
    #[serde(default)]
    results: Vec<WireAltTitle>,
}

#[derive(Deserialize)]
struct WireAltTitle {
    title: String,
}

#[derive(Deserialize)]
struct WireSeason {
    #[serde(default)]
    id: Option<i64>,
    season_number: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    air_date: Option<String>,
    #[serde(default)]
    episode_count: Option<u32>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
}

#[derive(Deserialize)]
struct WireDetails {
    id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    tagline: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
    #[serde(default)]
    episode_run_time: Vec<u32>,
    #[serde(default)]
    genres: Vec<WireGenre>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<u32>,
    #[serde(default)]
    popularity: Option<f64>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    original_language: Option<String>,
    #[serde(default)]
    number_of_seasons: Option<u32>,
    #[serde(default)]
    number_of_episodes: Option<u32>,
    #[serde(default)]
    seasons: Vec<WireSeason>,
    #[serde(default)]
    networks: Vec<WireNamed>,
    #[serde(default)]
    production_companies: Vec<WireNamed>,
    #[serde(default)]
    imdb_id: Option<String>,
    #[serde(default)]
    external_ids: Option<WireExternalIds>,
    #[serde(default)]
    alternative_titles: Option<WireAltTitles>,
}

#[derive(Deserialize)]
struct WireEpisode {
    episode_number: i32,
    season_number: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    air_date: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
    #[serde(default)]
    still_path: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<u32>,
}

#[derive(Deserialize)]
struct WireSeasonDetails {
    #[serde(default)]
    id: Option<i64>,
    season_number: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    air_date: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<u32>,
    #[serde(default)]
    episodes: Vec<WireEpisode>,
}

#[derive(Deserialize)]
struct WireConfiguration {
    images: WireImages,
}

#[derive(Deserialize)]
struct WireImages {
    #[serde(default)]
    secure_base_url: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    poster_sizes: Vec<String>,
    #[serde(default)]
    backdrop_sizes: Vec<String>,
    #[serde(default)]
    still_sizes: Vec<String>,
}

// ---------------------------------------------------------------------------

fn year_of(date: Option<&str>) -> Option<i32> {
    date.filter(|d| d.len() >= 4)
        .and_then(|d| d[..4].parse::<i32>().ok())
        .filter(|y| (1850..=2200).contains(y))
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn clean_overview(s: Option<String>) -> Option<String> {
    non_empty(s)
        .map(|s| sanitize_text(&s))
        .filter(|s| !s.is_empty())
}

/// TMDB reports `0.0` for titles nobody voted on; that is "no rating", not a rating of zero.
fn rating(avg: Option<f64>, votes: Option<u32>) -> Option<f64> {
    match (avg, votes) {
        (Some(a), Some(v)) if v > 0 => Some((a * 10.0).round() / 10.0),
        _ => None,
    }
}

/// A season's score. TMDB sends `0.0` for a season nobody rated: that is "no rating", not a zero. It does
/// not document a vote count for seasons; when one is present and zero the score is not trusted either.
fn season_rating(avg: Option<f64>, votes: Option<u32>) -> Option<f64> {
    match avg {
        Some(a) if a > 0.0 && votes != Some(0) => Some((a * 10.0).round() / 10.0),
        _ => None,
    }
}

impl TmdbClient {
    pub fn new(
        http: Arc<HttpCore>,
        base: impl Into<String>,
        credential: Arc<CredentialFn>,
    ) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            credential,
            images: RwLock::new(ImageConfig::default()),
        }
    }

    pub fn http(&self) -> &Arc<HttpCore> {
        &self.http
    }

    pub fn has_credential(&self) -> bool {
        (self.credential)().is_some()
    }

    pub fn image_config(&self) -> ImageConfig {
        self.images.read().unwrap().clone()
    }

    pub fn set_image_config(&self, cfg: ImageConfig) {
        *self.images.write().unwrap() = cfg;
    }

    fn image(
        &self,
        path: Option<&str>,
        sizes: fn(&ImageConfig) -> &Vec<String>,
        want_width: u32,
    ) -> Option<ImageRef> {
        let path = path.filter(|p| !p.is_empty())?;
        let cfg = self.image_config();
        let size = ImageConfig::pick(sizes(&cfg), want_width);
        Some(ImageRef {
            url: clean_image_url(&cfg.url(&size, path))?,
            variant: size,
        })
    }

    fn poster(&self, path: Option<&str>) -> Option<ImageRef> {
        self.image(path, |c| &c.poster_sizes, 400)
    }

    fn backdrop(&self, path: Option<&str>) -> Option<ImageRef> {
        self.image(path, |c| &c.backdrop_sizes, 1200)
    }

    fn still(&self, path: Option<&str>) -> Option<ImageRef> {
        self.image(path, |c| &c.still_sizes, 300)
    }

    fn authorize(rb: RequestBuilder, cred: &TmdbCredential) -> RequestBuilder {
        let rb = rb.header(ACCEPT, "application/json");
        match cred.kind {
            CredentialKind::AccessToken => rb.bearer_auth(&cred.value),
            CredentialKind::ApiKey => rb.query(&[("api_key", cred.value.as_str())]),
        }
    }

    /// `Ok(None)` when TMDB answers 404.
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<T>> {
        let cred = (self.credential)().ok_or_else(|| NoirError::MissingCredentials {
            provider: self.http.provider().to_string(),
        })?;
        let url = format!("{}{}", self.base, path);
        let resp = self
            .http
            .execute(|c| Self::authorize(c.get(&url).query(query), &cred))
            .await?;
        if resp.is_not_found() {
            return Ok(None);
        }
        Ok(Some(resp.json(self.http.provider())?))
    }

    fn candidate(&self, kind: TmdbKind, w: WireListItem) -> Candidate {
        let (title, original, date) = match kind {
            TmdbKind::Movie => (w.title, w.original_title, w.release_date),
            TmdbKind::Tv => (w.name, w.original_name, w.first_air_date),
        };
        let title = non_empty(title)
            .or_else(|| non_empty(original.clone()))
            .unwrap_or_default();
        Candidate {
            provider: Provider::Tmdb,
            external_id: w.id.to_string(),
            original_title: non_empty(original).filter(|o| *o != title),
            title,
            alt_titles: Vec::new(),
            year: year_of(date.as_deref()),
            overview: clean_overview(w.overview),
            poster: self.poster(w.poster_path.as_deref()),
            rating: rating(w.vote_average, w.vote_count),
            popularity: w.popularity,
            format: Some(kind.as_str().to_string()),
            episode_count: None,
            adult: w.adult.unwrap_or(false),
        }
    }

    pub async fn search(
        &self,
        kind: TmdbKind,
        query: &str,
        year: Option<u16>,
        opts: &TmdbOptions,
    ) -> Result<Vec<Candidate>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let mut q = vec![
            ("query", query.to_string()),
            ("language", opts.language.clone()),
            ("include_adult", opts.include_adult.to_string()),
            ("page", "1".to_string()),
        ];
        if let Some(y) = year {
            q.push((
                match kind {
                    TmdbKind::Movie => "year",
                    TmdbKind::Tv => "first_air_date_year",
                },
                y.to_string(),
            ));
        }
        let page: Page<WireListItem> = self
            .get(&format!("/search/{}", kind.path()), &q)
            .await?
            .unwrap_or(Page { results: vec![] });
        Ok(page
            .results
            .into_iter()
            .map(|w| self.candidate(kind, w))
            .filter(|c| opts.include_adult || !c.adult)
            .collect())
    }

    pub async fn trending(&self, kind: TmdbKind, opts: &TmdbOptions) -> Result<Vec<Candidate>> {
        let q = [("language", opts.language.clone())];
        let page: Page<WireListItem> = self
            .get(&format!("/trending/{}/week", kind.path()), &q)
            .await?
            .unwrap_or(Page { results: vec![] });
        Ok(page
            .results
            .into_iter()
            .map(|w| self.candidate(kind, w))
            .filter(|c| opts.include_adult || !c.adult)
            .collect())
    }

    pub async fn details(
        &self,
        kind: TmdbKind,
        id: &str,
        opts: &TmdbOptions,
    ) -> Result<MediaMetadata> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            return Err(NoirError::invalid(format!("'{id}' is not a TMDB id")));
        }
        let q = [
            ("language", opts.language.clone()),
            (
                "append_to_response",
                "external_ids,alternative_titles".to_string(),
            ),
        ];
        let w: WireDetails = self
            .get(&format!("/{}/{id}", kind.path()), &q)
            .await?
            .ok_or_else(|| NoirError::not_found(format!("TMDB {} {id}", kind.path())))?;
        Ok(self.map_details(kind, w))
    }

    fn map_details(&self, kind: TmdbKind, w: WireDetails) -> MediaMetadata {
        let (title, original, date) = match kind {
            TmdbKind::Movie => (
                w.title.clone(),
                w.original_title.clone(),
                w.release_date.clone(),
            ),
            TmdbKind::Tv => (
                w.name.clone(),
                w.original_name.clone(),
                w.first_air_date.clone(),
            ),
        };
        let title = non_empty(title)
            .or_else(|| non_empty(original.clone()))
            .unwrap_or_default();
        let original_title = non_empty(original).filter(|o| *o != title);

        let mut alt: Vec<String> = Vec::new();
        if let Some(a) = &w.alternative_titles {
            for t in a.titles.iter().chain(a.results.iter()) {
                let t = t.title.trim();
                if !t.is_empty() && t != title && !alt.iter().any(|x| x == t) && alt.len() < 30 {
                    alt.push(t.to_string());
                }
            }
        }

        let mut external_ids = BTreeMap::new();
        external_ids.insert("tmdb".to_string(), w.id.to_string());
        let ext = w.external_ids.unwrap_or_default();
        if let Some(imdb) = non_empty(ext.imdb_id).or_else(|| non_empty(w.imdb_id.clone())) {
            external_ids.insert("imdb".to_string(), imdb);
        }
        if let Some(tvdb) = ext.tvdb_id {
            external_ids.insert("tvdb".to_string(), tvdb.to_string());
        }
        if let Some(wd) = non_empty(ext.wikidata_id) {
            external_ids.insert("wikidata".to_string(), wd);
        }

        let studios: Vec<String> = match kind {
            TmdbKind::Tv => w.networks.iter().map(|n| n.name.clone()).collect(),
            TmdbKind::Movie => w
                .production_companies
                .iter()
                .map(|n| n.name.clone())
                .collect(),
        };
        let seasons: Vec<SeasonInfo> = w
            .seasons
            .iter()
            .map(|s| SeasonInfo {
                number: s.season_number,
                name: non_empty(s.name.clone()),
                overview: clean_overview(s.overview.clone()),
                air_date: non_empty(s.air_date.clone()),
                episode_count: s.episode_count,
                poster: self.poster(s.poster_path.as_deref()),
                external_id: s.id.map(|i| i.to_string()),
                provider: Some(Provider::Tmdb),
                rating: season_rating(s.vote_average, None),
                year: year_of(s.air_date.as_deref()),
                ..SeasonInfo::default()
            })
            .collect();

        let extra = MediaExtra {
            format: Some(match kind {
                TmdbKind::Movie => "Movie".to_string(),
                TmdbKind::Tv => "TV".to_string(),
            }),
            status: non_empty(w.status.clone()),
            tagline: non_empty(w.tagline.clone()),
            original_language: non_empty(w.original_language.clone()),
            episode_duration_minutes: w.episode_run_time.iter().copied().find(|m| *m > 0),
            studios,
            ..MediaExtra::default()
        };

        MediaMetadata {
            provider: Provider::Tmdb,
            external_id: w.id.to_string(),
            title,
            original_title,
            alt_titles: alt,
            year: year_of(date.as_deref()),
            overview: clean_overview(w.overview.clone()),
            rating: rating(w.vote_average, w.vote_count),
            vote_count: w.vote_count.filter(|v| *v > 0),
            popularity: w.popularity,
            genres: w.genres.iter().map(|g| g.name.clone()).collect(),
            runtime_minutes: match kind {
                TmdbKind::Movie => w.runtime.filter(|r| *r > 0),
                TmdbKind::Tv => None,
            },
            season_count: w.number_of_seasons,
            episode_count: w.number_of_episodes,
            poster: self.poster(w.poster_path.as_deref()),
            backdrop: self.backdrop(w.backdrop_path.as_deref()),
            extra,
            external_ids,
            seasons,
            episodes: Vec::new(),
            is_sequel: false,
            series_links: None,
            start_date: None,
        }
    }

    pub async fn season(
        &self,
        tv_id: &str,
        season: i32,
        opts: &TmdbOptions,
    ) -> Result<SeasonDetails> {
        if tv_id.is_empty()
            || !tv_id.chars().all(|c| c.is_ascii_digit())
            || !(0..=200).contains(&season)
        {
            return Err(NoirError::invalid("invalid TMDB series or season number"));
        }
        let q = [("language", opts.language.clone())];
        let w: WireSeasonDetails = self
            .get(&format!("/tv/{tv_id}/season/{season}"), &q)
            .await?
            .ok_or_else(|| NoirError::not_found(format!("TMDB series {tv_id} season {season}")))?;
        let episodes: Vec<EpisodeMetadata> = w
            .episodes
            .into_iter()
            .map(|e| EpisodeMetadata {
                season: e.season_number,
                number: e.episode_number,
                title: non_empty(e.name),
                overview: clean_overview(e.overview),
                air_date: non_empty(e.air_date),
                runtime_minutes: e.runtime.filter(|r| *r > 0),
                still: self.still(e.still_path.as_deref()),
                rating: rating(e.vote_average, e.vote_count),
                vote_count: e.vote_count.filter(|v| *v > 0),
            })
            .collect();
        let air_date = non_empty(w.air_date);
        Ok(SeasonDetails {
            info: SeasonInfo {
                number: w.season_number,
                name: non_empty(w.name),
                overview: clean_overview(w.overview),
                year: year_of(air_date.as_deref()),
                air_date,
                episode_count: Some(episodes.len() as u32),
                poster: self.poster(w.poster_path.as_deref()),
                external_id: w.id.map(|i| i.to_string()),
                provider: Some(Provider::Tmdb),
                rating: season_rating(w.vote_average, w.vote_count),
                vote_count: w.vote_count.filter(|v| *v > 0),
                ..SeasonInfo::default()
            },
            episodes,
        })
    }

    /// Fetches the image configuration. The new value becomes the client's active one.
    pub async fn configuration(&self) -> Result<ImageConfig> {
        let w: WireConfiguration = self
            .get("/configuration", &[])
            .await?
            .ok_or_else(|| NoirError::not_found("TMDB configuration"))?;
        let defaults = ImageConfig::default();
        let pick = |v: Vec<String>, d: Vec<String>| if v.is_empty() { d } else { v };
        let cfg = ImageConfig {
            base_url: w
                .images
                .secure_base_url
                .or(w.images.base_url)
                .filter(|u| u.starts_with("http"))
                .unwrap_or(defaults.base_url),
            poster_sizes: pick(w.images.poster_sizes, defaults.poster_sizes),
            backdrop_sizes: pick(w.images.backdrop_sizes, defaults.backdrop_sizes),
            still_sizes: pick(w.images.still_sizes, defaults.still_sizes),
        };
        self.set_image_config(cfg.clone());
        Ok(cfg)
    }

    /// Verifies the credential with TMDB (`/authentication`).
    pub async fn check_credentials(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct Auth {
            #[serde(default)]
            success: bool,
        }
        let a: Auth = self
            .get("/authentication", &[])
            .await?
            .ok_or_else(|| NoirError::not_found("TMDB authentication"))?;
        if a.success {
            Ok(())
        } else {
            Err(NoirError::InvalidCredentials {
                provider: self.http.provider().to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::secrets::CredentialSource;
    use crate::metadata::http::HttpConfig;
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    fn http() -> Arc<HttpCore> {
        Arc::new(
            HttpCore::new(HttpConfig {
                requests_per_second: 0.0,
                base_backoff: Duration::from_millis(2),
                max_backoff: Duration::from_millis(10),
                ..HttpConfig::tmdb()
            })
            .unwrap(),
        )
    }

    fn client(server: &MockServer, cred: Option<TmdbCredential>) -> TmdbClient {
        TmdbClient::new(http(), server.uri(), Arc::new(move || cred.clone()))
    }

    fn api_key() -> Option<TmdbCredential> {
        Some(TmdbCredential {
            value: KEY.into(),
            kind: CredentialKind::ApiKey,
            source: CredentialSource::Stored,
        })
    }

    fn opts() -> TmdbOptions {
        TmdbOptions {
            language: "en-US".into(),
            include_adult: false,
        }
    }

    #[tokio::test]
    async fn searches_series_and_maps_the_fields() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/tv"))
            .and(query_param("api_key", KEY))
            .and(query_param("query", "Mr Robot"))
            .and(query_param("language", "en-US"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "page": 1,
                "results": [
                    {"id": 62560, "name": "Mr. Robot", "original_name": "Mr. Robot", "overview": "A contemporary and culturally resonant drama.",
                     "first_air_date": "2015-05-27", "poster_path": "/q0Sm.jpg", "vote_average": 8.3, "vote_count": 10234, "popularity": 71.2, "adult": false},
                    {"id": 99, "name": "Unrated Thing", "original_name": "Ungewertet", "first_air_date": "", "vote_average": 0.0, "vote_count": 0}
                ],
                "total_results": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        let found = client(&server, api_key())
            .search(TmdbKind::Tv, "Mr Robot", None, &opts())
            .await
            .unwrap();
        assert_eq!(found.len(), 2);
        let first = &found[0];
        assert_eq!(
            (first.external_id.as_str(), first.title.as_str(), first.year),
            ("62560", "Mr. Robot", Some(2015))
        );
        assert_eq!(
            first.original_title, None,
            "an identical original title is not repeated"
        );
        assert_eq!(first.rating, Some(8.3));
        let poster = first.poster.as_ref().unwrap();
        assert_eq!(poster.url, "https://image.tmdb.org/t/p/w500/q0Sm.jpg");
        assert_eq!(poster.variant, "w500");
        assert_eq!(first.format.as_deref(), Some("tv"));
        // no votes => no rating (not "0.0"); empty date => no year; different original title kept
        let second = &found[1];
        assert_eq!((second.rating, second.year), (None, None));
        assert_eq!(second.original_title.as_deref(), Some("Ungewertet"));
        assert!(second.poster.is_none());
    }

    #[tokio::test]
    async fn the_year_filter_uses_the_right_parameter_per_kind() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/movie"))
            .and(query_param("year", "1999"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/search/tv"))
            .and(query_param("first_air_date_year", "2015"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .expect(1)
            .mount(&server)
            .await;
        let c = client(&server, api_key());
        c.search(TmdbKind::Movie, "The Matrix", Some(1999), &opts())
            .await
            .unwrap();
        c.search(TmdbKind::Tv, "Mr Robot", Some(2015), &opts())
            .await
            .unwrap();
        // an empty query never reaches the network
        assert!(c
            .search(TmdbKind::Tv, "   ", None, &opts())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn adult_results_are_dropped_unless_the_user_opted_in() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/movie"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
                {"id": 1, "title": "Fine", "release_date": "2001-01-01", "adult": false},
                {"id": 2, "title": "Explicit", "release_date": "2002-01-01", "adult": true}
            ]})))
            .mount(&server)
            .await;
        let c = client(&server, api_key());
        assert_eq!(
            c.search(TmdbKind::Movie, "x", None, &opts())
                .await
                .unwrap()
                .len(),
            1
        );
        let mut o = opts();
        o.include_adult = true;
        assert_eq!(
            c.search(TmdbKind::Movie, "x", None, &o)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn a_read_access_token_is_sent_as_a_bearer_header_never_in_the_url() {
        let server = MockServer::start().await;
        let token = format!("{}.{}.{}", "a".repeat(30), "b".repeat(100), "c".repeat(40));
        Mock::given(method("GET"))
            .and(path("/search/movie"))
            .and(header("authorization", format!("Bearer {token}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .expect(1)
            .mount(&server)
            .await;
        let c = client(
            &server,
            Some(TmdbCredential {
                value: token.clone(),
                kind: CredentialKind::AccessToken,
                source: CredentialSource::Environment,
            }),
        );
        c.search(TmdbKind::Movie, "x", None, &opts()).await.unwrap();
        let reqs = server.received_requests().await.unwrap();
        assert!(!reqs[0].url.query().unwrap_or("").contains(&token));
        assert!(!reqs[0].url.query().unwrap_or("").contains("api_key"));
    }

    #[tokio::test]
    async fn a_missing_credential_fails_before_any_request() {
        let server = MockServer::start().await;
        let c = client(&server, None);
        let err = c
            .search(TmdbKind::Movie, "x", None, &opts())
            .await
            .unwrap_err();
        assert!(
            matches!(err, NoirError::MissingCredentials { .. }),
            "{err:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
        assert!(!c.has_credential());
    }

    #[tokio::test]
    async fn invalid_credentials_are_reported_as_such() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({"status_code": 7, "status_message": "Invalid API key: You must be granted a valid key.", "success": false})))
            .mount(&server).await;
        let err = client(&server, api_key())
            .check_credentials()
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::InvalidCredentials { .. }));
        assert!(!format!("{err}").contains(KEY));
    }

    #[tokio::test]
    async fn movie_details_include_runtime_alternative_titles_and_ids() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/movie/603")).and(query_param("append_to_response", "external_ids,alternative_titles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 603, "title": "The Matrix", "original_title": "The Matrix", "overview": "Set in the 22nd century, <b>The Matrix</b> tells the story of a computer hacker.",
                "tagline": "Welcome to the Real World.", "status": "Released", "release_date": "1999-03-30", "runtime": 136,
                "genres": [{"id": 28, "name": "Action"}, {"id": 878, "name": "Science Fiction"}],
                "vote_average": 8.2, "vote_count": 25000, "popularity": 55.5, "poster_path": "/p.jpg", "backdrop_path": "/b.jpg",
                "original_language": "en", "imdb_id": "tt0133093",
                "production_companies": [{"id": 79, "name": "Village Roadshow Pictures"}],
                "external_ids": {"imdb_id": "tt0133093", "wikidata_id": "Q83495"},
                "alternative_titles": {"titles": [{"iso_3166_1": "DE", "title": "Matrix", "type": ""}, {"iso_3166_1": "US", "title": "The Matrix", "type": ""}, {"iso_3166_1": "FR", "title": "Matrix", "type": ""}]}
            })))
            .mount(&server).await;
        let m = client(&server, api_key())
            .details(TmdbKind::Movie, "603", &opts())
            .await
            .unwrap();
        assert_eq!(
            (m.title.as_str(), m.year, m.runtime_minutes),
            ("The Matrix", Some(1999), Some(136))
        );
        assert_eq!(
            m.overview.as_deref(),
            Some("Set in the 22nd century, The Matrix tells the story of a computer hacker.")
        );
        assert_eq!(m.genres, vec!["Action", "Science Fiction"]);
        assert_eq!(
            m.alt_titles,
            vec!["Matrix"],
            "duplicates and the main title are removed"
        );
        assert_eq!(
            m.external_ids.get("imdb").map(String::as_str),
            Some("tt0133093")
        );
        assert_eq!(m.external_ids.get("tmdb").map(String::as_str), Some("603"));
        assert_eq!(
            m.backdrop.as_ref().unwrap().url,
            "https://image.tmdb.org/t/p/w1280/b.jpg"
        );
        assert_eq!(
            m.extra.tagline.as_deref(),
            Some("Welcome to the Real World.")
        );
        assert_eq!(m.extra.studios, vec!["Village Roadshow Pictures"]);
        assert_eq!((m.season_count, m.episode_count), (None, None));
        assert_eq!(m.rating, Some(8.2));
    }

    #[tokio::test]
    async fn series_details_keep_provider_counts_and_the_season_list_separate_from_local_data() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/tv/62560"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 62560, "name": "Mr. Robot", "original_name": "Mr. Robot", "first_air_date": "2015-05-27", "status": "Ended",
                "episode_run_time": [], "number_of_seasons": 4, "number_of_episodes": 45,
                "genres": [{"id": 18, "name": "Drama"}], "networks": [{"id": 30, "name": "USA Network"}],
                "seasons": [
                    {"id": 1, "season_number": 0, "name": "Specials", "episode_count": 3},
                    {"id": 2, "season_number": 1, "name": "Season 1", "episode_count": 10, "air_date": "2015-05-27", "poster_path": "/s1.jpg", "overview": "x"},
                    {"id": 3, "season_number": 2, "name": "Season 2", "episode_count": 12}
                ],
                "external_ids": {"imdb_id": "tt4158110", "tvdb_id": 289590},
                "alternative_titles": {"results": [{"iso_3166_1": "JP", "title": "ミスター・ロボット", "type": ""}]}
            })))
            .mount(&server).await;
        let m = client(&server, api_key())
            .details(TmdbKind::Tv, "62560", &opts())
            .await
            .unwrap();
        assert_eq!((m.season_count, m.episode_count), (Some(4), Some(45)));
        assert_eq!(m.seasons.len(), 3);
        assert_eq!(
            m.seasons[1].poster.as_ref().unwrap().url,
            "https://image.tmdb.org/t/p/w500/s1.jpg"
        );
        assert_eq!(m.seasons[0].number, 0, "specials are kept as season 0");
        assert_eq!(m.extra.studios, vec!["USA Network"]);
        assert_eq!(m.extra.episode_duration_minutes, None);
        assert_eq!(
            m.external_ids.get("tvdb").map(String::as_str),
            Some("289590")
        );
        assert_eq!(m.alt_titles, vec!["ミスター・ロボット"]);
        assert_eq!(m.runtime_minutes, None);
    }

    #[tokio::test]
    async fn season_details_list_episodes_with_stills_and_never_invent_missing_fields() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/tv/62560/season/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 77, "season_number": 1, "name": "Season 1", "air_date": "2015-05-27", "poster_path": "/s1.jpg",
                "episodes": [
                    {"episode_number": 1, "season_number": 1, "name": "eps1.0_hellofriend.mov", "overview": "Elliot, a cyber-security engineer.", "air_date": "2015-05-27", "runtime": 63, "still_path": "/still1.jpg"},
                    {"episode_number": 2, "season_number": 1, "name": "", "overview": "", "air_date": null, "runtime": 0, "still_path": null}
                ]
            })))
            .mount(&server).await;
        let s = client(&server, api_key())
            .season("62560", 1, &opts())
            .await
            .unwrap();
        assert_eq!(s.episodes.len(), 2);
        let e1 = &s.episodes[0];
        assert_eq!((e1.number, e1.runtime_minutes), (1, Some(63)));
        assert_eq!(e1.title.as_deref(), Some("eps1.0_hellofriend.mov"));
        assert_eq!(
            e1.still.as_ref().unwrap().url,
            "https://image.tmdb.org/t/p/w300/still1.jpg"
        );
        let e2 = &s.episodes[1];
        assert_eq!(
            (
                e2.title.clone(),
                e2.overview.clone(),
                e2.air_date.clone(),
                e2.runtime_minutes,
                e2.still.clone()
            ),
            (None, None, None, None, None)
        );
        assert_eq!(s.info.episode_count, Some(2));
    }

    #[tokio::test]
    async fn unknown_ids_are_not_found_and_bad_ids_never_reach_the_network() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/movie/1"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({"status_code": 34})))
            .mount(&server)
            .await;
        let c = client(&server, api_key());
        assert!(matches!(
            c.details(TmdbKind::Movie, "1", &opts()).await.unwrap_err(),
            NoirError::NotFound(_)
        ));
        assert!(matches!(
            c.details(TmdbKind::Movie, "../etc/passwd", &opts())
                .await
                .unwrap_err(),
            NoirError::InvalidInput(_)
        ));
        assert!(matches!(
            c.season("12", 9999, &opts()).await.unwrap_err(),
            NoirError::InvalidInput(_)
        ));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_image_configuration_changes_how_urls_are_built() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"images": {
                "base_url": "http://image.tmdb.org/t/p/", "secure_base_url": "https://img.example/t/p/",
                "poster_sizes": ["w185", "w600", "original"], "backdrop_sizes": ["w780", "original"], "still_sizes": ["w185", "w400", "original"]
            }})))
            .mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/search/movie"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"results": [{"id": 5, "title": "T", "poster_path": "/x.jpg"}]}),
            ))
            .mount(&server)
            .await;
        let c = client(&server, api_key());
        let cfg = c.configuration().await.unwrap();
        assert_eq!(cfg.base_url, "https://img.example/t/p/");
        let found = c.search(TmdbKind::Movie, "T", None, &opts()).await.unwrap();
        assert_eq!(
            found[0].poster.as_ref().unwrap().url,
            "https://img.example/t/p/w600/x.jpg"
        );
    }

    #[tokio::test]
    async fn trending_lists_candidates() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/trending/movie/week"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [{"id": 7, "title": "Hot", "release_date": "2026-01-01", "popularity": 900.0}]})))
            .mount(&server).await;
        let t = client(&server, api_key())
            .trending(TmdbKind::Movie, &opts())
            .await
            .unwrap();
        assert_eq!(t[0].title, "Hot");
    }

    #[tokio::test]
    async fn a_garbled_response_is_a_provider_error_without_leaking_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>captive portal</html>"))
            .mount(&server)
            .await;
        let err = client(&server, api_key())
            .search(TmdbKind::Movie, "x", None, &opts())
            .await
            .unwrap_err();
        match err {
            NoirError::Provider { detail, .. } => assert!(!detail.contains("captive"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }
}
