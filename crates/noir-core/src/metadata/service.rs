//! The metadata service: the one place that knows how a local folder becomes a
//! titled, illustrated library entry.
//!
//! * **Matching** never trusts the first search hit. Candidates are scored on
//!   title (all known titles), year, format and episode structure; a clear winner
//!   is applied, anything doubtful is parked as *ambiguous* with its candidates
//!   (posters, years, descriptions) for the user to choose from, and an unknown
//!   title is *not found*. A choice made by the user is *manual* and never changed
//!   automatically.
//! * **Refreshing** re-fetches, keeps what the provider stopped sending, and never
//!   touches files, watch history or favourites (see [`super::apply`]). A failed
//!   refresh keeps every earlier value and is queued for when the provider is
//!   reachable again.
//! * **Offline** is a normal state: cached data is served, nothing blocks, work
//!   that needs the network is retried later.
//! * Credentials come from the environment or Settings, are read per request and
//!   never appear in logs, errors or the database.
//!
//! Provider behaviour is covered by tests against local mock servers; this
//! environment cannot reach TMDB or AniList themselves.

use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use regex::Regex;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use super::anilist::{self, AniListClient, AniListOptions};
use super::apply::{self, ApplyInput, EpisodeBundle, FilledEpisodes, SeasonHint, SeasonRefresh};
use super::artwork::{ArtKind, ArtworkCache, PrefetchReport};
use super::cache::{Fetched, Fresh, MetaCache};
use super::endpoints::ProviderEndpoints;
use super::fallback;
use super::http::{HttpConfig, HttpCore, Reachability};
use super::matching::{self, Decision, LocalShape, MatchPolicy, MatchQuery, Scored};
use super::models::{
    Candidate, EpisodeMetadata, ImageConfig, MediaMetadata, SearchRequest, SeasonDetails,
    SeasonInfo,
};
use super::seasons::{self, SeasonSet};
use super::tmdb::{TmdbClient, TmdbKind, TmdbOptions};
use crate::config::secrets::{CredentialKind, CredentialStatus, SecretsStore, TmdbCredential};
use crate::config::settings::{AnimeProvider, Settings, SettingsStore};
use crate::database::repo::media::{self, MediaRow};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::models::{
    ArtworkFailureCount, ArtworkReport, CacheStats, CandidateDto, CandidatesResponse, Category,
    DiscoverData, DiscoverItem, FallbackInfo, MediaExtra, MetadataState, Provider, RefreshFields,
    SeasonSource,
};
use crate::util::{now_secs, KeyedLocks};

const SEARCH_TTL: Duration = Duration::from_secs(3600);
const TRENDING_TTL: Duration = Duration::from_secs(3 * 3600);
const CONFIG_TTL: Duration = Duration::from_secs(30 * 86_400);
/// How soon a title with episodes the provider has not described yet is asked again ...
pub const GAP_RECHECK: Duration = Duration::from_secs(86_400);
/// ... during this long after the file appeared (later, gaps are looked at as often as stale data).
pub const GAP_YOUNG: Duration = Duration::from_secs(60 * 86_400);
/// Seasons above this number are not fetched (soap operas, talk shows).
const MAX_SEASONS: i32 = 60;
const SEASON_CONCURRENCY: usize = 4;
const TRENDING_PER_SOURCE: usize = 12;
/// Candidates handed to the manual selection screen.
const MANUAL_SHORTLIST: usize = 12;
const ERROR_TEXT_MAX: usize = 300;
/// Unreferenced artwork rows younger than this are kept.
const ARTWORK_PURGE_AGE_SECS: i64 = 7 * 86_400;
const METADATA_PURGE_AGE: Duration = Duration::from_secs(90 * 86_400);

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Request pacing and timeouts for the three HTTP clients.
#[derive(Debug, Clone)]
pub struct HttpTuning {
    pub tmdb: HttpConfig,
    pub anilist: HttpConfig,
    pub images: HttpConfig,
}

impl HttpTuning {
    pub fn production(image_concurrency: usize) -> Self {
        Self {
            tmdb: HttpConfig::tmdb(),
            anilist: HttpConfig::anilist(),
            images: HttpConfig::images(image_concurrency),
        }
    }
}

pub struct MetadataDeps {
    pub db: Db,
    pub settings: Arc<SettingsStore>,
    pub secrets: Arc<SecretsStore>,
    pub artwork_dir: PathBuf,
    pub endpoints: ProviderEndpoints,
    pub http: HttpTuning,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum MatchOutcome {
    #[serde(rename_all = "camelCase")]
    Matched {
        provider: Provider,
        external_id: String,
        title: String,
        score: f32,
    },
    Ambiguous {
        candidates: u32,
    },
    NotFound,
    NeedsCredentials,
    /// The provider cannot be reached; nothing was changed.
    Offline,
    /// A temporary problem was recorded; the item is tried again later.
    Retry {
        message: String,
    },
    Failed {
        message: String,
    },
    /// Already settled (matched or chosen by the user); nothing to do.
    Skipped,
}

impl MatchOutcome {
    pub fn is_matched(&self) -> bool {
        matches!(self, MatchOutcome::Matched { .. })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshOutcome {
    /// New data was written.
    pub updated: bool,
    /// The item had no settled match, so automatic matching ran instead.
    pub rematch: Option<MatchOutcome>,
    pub episodes_written: u32,
    /// Some seasons could not be loaded; what was loaded has been applied.
    pub partial: bool,
    /// Episode titles come from the optional TMDB fallback.
    pub fallback_used: bool,
}

/// What refreshing, or choosing the entry of, one season did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonRefreshOutcome {
    pub season: i32,
    pub updated: bool,
    pub episodes_written: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider: Provider,
    /// `unknown` | `online` | `offline`
    pub reachability: String,
    pub last_error: Option<String>,
    pub last_success_at: Option<i64>,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connectivity {
    /// `None` until a provider has been contacted.
    pub online: Option<bool>,
    pub providers: Vec<ProviderStatus>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CredentialTest {
    pub ok: bool,
    /// TMDB answered at all (false: offline or blocked).
    pub reachable: bool,
    pub message: String,
    pub kind: Option<CredentialKind>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceReport {
    pub artwork_repaired: u32,
    pub artwork_purged: u32,
    pub artwork_evicted: u32,
    pub metadata_purged: u64,
}

/// A settled choice, as reported back to the UI.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MatchSummary {
    pub media_id: i64,
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub year: Option<i32>,
    pub fallback_used: bool,
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Tmdb(TmdbKind),
    AniList,
}

impl Source {
    fn provider(self) -> Provider {
        match self {
            Source::Tmdb(_) => Provider::Tmdb,
            Source::AniList => Provider::Anilist,
        }
    }
}

fn tmdb_kind(category: Category) -> TmdbKind {
    if category.is_movie() {
        TmdbKind::Movie
    } else {
        TmdbKind::Tv
    }
}

fn default_source(category: Category, st: &Settings) -> Source {
    if category.is_anime() && st.metadata.anime_provider == AnimeProvider::Anilist {
        Source::AniList
    } else {
        Source::Tmdb(tmdb_kind(category))
    }
}

/// The provider of an item: the one it is settled on, else the configured default.
fn source_of(row: &MediaRow, st: &Settings) -> Source {
    let settled = if row.state().is_resolved() {
        row.metadata_provider.as_deref().and_then(Provider::parse)
    } else {
        None
    };
    match settled {
        Some(Provider::Anilist) if row.category.is_anime() => Source::AniList,
        Some(Provider::Tmdb) => Source::Tmdb(tmdb_kind(row.category)),
        _ => default_source(row.category, st),
    }
}

static RE_BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)|\{[^}]*\}").unwrap());
static RE_SEASON_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\s._-]+(?:(?:the\s+)?final\s+season|season\s*\d{1,2}|\d{1,2}(?:st|nd|rd|th)\s+season|s\d{1,2}|part\s*\d{1,2}|cour\s*\d{1,2})\s*$").unwrap()
});
static RE_QUALITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:2160p|1080p|720p|480p|bluray|blu-ray|bdrip|brrip|web-?dl|webrip|hdtv|x26[45]|h\.?26[45]|hevc|remux|dual[ -]audio|multi[ -]subs?)\b").unwrap()
});
static RE_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s{2,}").unwrap());

/// A calmer spelling of a folder title: no brackets, release tags, season tails
/// or subtitle. Used only as an *additional* search spelling.
pub fn simplify_title(title: &str) -> String {
    let t = RE_BRACKETS.replace_all(title, " ");
    let t = RE_QUALITY.replace_all(&t, " ");
    let mut t = RE_SPACES.replace_all(t.trim(), " ").to_string();
    for _ in 0..2 {
        let next = RE_SEASON_TAIL.replace(&t, "").trim().to_string();
        if next == t {
            break;
        }
        t = next;
    }
    // "Show - Subtitle" / "Show: Subtitle" -> "Show" when that leaves a real title
    if let Some(idx) = t.find(" - ").or_else(|| t.find(": ")) {
        let head = t[..idx].trim();
        if head.chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
            t = head.to_string();
        }
    }
    t.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.' | ',' | ':'))
        .to_string()
}

/// The spellings tried, in order: with the year, without it, simplified. Never more
/// than three, never two that normalise to the same thing.
pub fn query_variants(
    folder_title: &str,
    year: Option<u16>,
    use_year: bool,
) -> Vec<(String, Option<u16>)> {
    let base = folder_title.trim().to_string();
    let year = if use_year { year } else { None };
    let mut out: Vec<(String, Option<u16>)> = Vec::new();
    if year.is_some() {
        out.push((base.clone(), year));
    }
    out.push((base.clone(), None));
    let simple = simplify_title(&base);
    if !simple.is_empty() {
        out.push((simple, None));
    }
    let mut seen = HashSet::new();
    out.retain(|(t, y)| seen.insert((crate::util::normalize_title(t), *y)));
    out.truncate(3);
    out
}

fn pretty_format(provider: Provider, raw: &str) -> String {
    match provider {
        Provider::Anilist => anilist::format_label(raw),
        Provider::Tmdb => match raw.to_ascii_lowercase().as_str() {
            "movie" => "Movie".into(),
            "tv" => "TV series".into(),
            other => other.to_string(),
        },
    }
}

fn short_error(e: &NoirError) -> String {
    e.to_string().chars().take(ERROR_TEXT_MAX).collect()
}

fn merge_candidates(pool: &mut Vec<Candidate>, found: Vec<Candidate>) {
    for c in found {
        if !pool
            .iter()
            .any(|p| p.provider == c.provider && p.external_id == c.external_id)
        {
            pool.push(c);
        }
    }
}

fn is_unreachable(e: &NoirError) -> bool {
    matches!(
        e,
        NoirError::Offline { .. } | NoirError::Network { .. } | NoirError::RateLimited { .. }
    )
}

fn is_credential_problem(e: &NoirError) -> bool {
    matches!(
        e,
        NoirError::MissingCredentials { .. } | NoirError::InvalidCredentials { .. }
    )
}

/// A failed refresh that was kept in the queue and will run again once the
/// provider is reachable (or a credential was supplied): not an error to report.
/// What TMDB says about one season, in answer to a request for that season, is more complete (and in the
/// language asked for) than the entry of the series' list: it wins where it has something to say.
fn merge_season_details(list: &mut SeasonInfo, details: &SeasonInfo) {
    list.name = details.name.clone().or_else(|| list.name.take());
    list.overview = details.overview.clone().or_else(|| list.overview.take());
    list.air_date = details.air_date.clone().or_else(|| list.air_date.take());
    list.year = details.year.or(list.year);
    list.poster = details.poster.clone().or_else(|| list.poster.take());
    list.rating = details.rating.or(list.rating);
    list.vote_count = details.vote_count.or(list.vote_count);
    list.external_id = details
        .external_id
        .clone()
        .or_else(|| list.external_id.take());
}

pub fn refresh_was_deferred(e: &NoirError) -> bool {
    is_unreachable(e) || is_credential_problem(e)
}

enum FallbackResult {
    Found(EpisodeBundle, FallbackInfo),
    /// Evaluated: nothing on TMDB fits reliably.
    NotApplicable,
    /// Could not be evaluated (offline, no credential); existing data is left alone.
    Unavailable,
}

/// How hard `fetch_full` looks.
#[derive(Clone, Copy)]
struct FetchMode {
    /// Ignore what is cached.
    force: bool,
    /// Also resolve the title's seasons (AniList's sequels, the person's own choices).
    seasons: bool,
}

struct Fetch {
    meta: MediaMetadata,
    bundle: Option<EpisodeBundle>,
    /// AniList: the sequel entries that are this title's other seasons.
    seasons: Option<SeasonSet>,
    fallback: Option<FallbackInfo>,
    partial: bool,
}

/// How much of what a provider lists a refresh may write down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Everything the provider lists.
    All,
    /// Only episodes the library already has a row for ([`MetadataService::refresh_known_episodes`]).
    KnownEpisodes,
}

// ---------------------------------------------------------------------------
// The service
// ---------------------------------------------------------------------------

struct Inner {
    db: Db,
    settings: Arc<SettingsStore>,
    secrets: Arc<SecretsStore>,
    cache: MetaCache,
    artwork: ArtworkCache,
    tmdb: TmdbClient,
    anilist: AniListClient,
    tmdb_http: Arc<HttpCore>,
    anilist_http: Arc<HttpCore>,
    tmdb_api_base: String,
    image_base_override: Option<String>,
    items: KeyedLocks,
    tmdb_ready: AtomicBool,
}

#[derive(Clone)]
pub struct MetadataService {
    inner: Arc<Inner>,
}

impl MetadataService {
    pub fn new(deps: MetadataDeps) -> Result<Self> {
        let tmdb_http = Arc::new(HttpCore::new(deps.http.tmdb)?);
        let anilist_http = Arc::new(HttpCore::new(deps.http.anilist)?);
        let images_http = Arc::new(HttpCore::new(deps.http.images)?);
        let secrets = deps.secrets.clone();
        let credential: Arc<dyn Fn() -> Option<TmdbCredential> + Send + Sync> =
            Arc::new(move || secrets.tmdb_credential());
        let tmdb = TmdbClient::new(
            tmdb_http.clone(),
            deps.endpoints.tmdb_api.clone(),
            credential,
        );
        if let Some(base) = &deps.endpoints.tmdb_image_base {
            tmdb.set_image_config(ImageConfig {
                base_url: base.clone(),
                ..ImageConfig::default()
            });
        }
        let anilist = AniListClient::new(anilist_http.clone(), deps.endpoints.anilist_api.clone());
        let inner = Inner {
            cache: MetaCache::new(deps.db.clone()),
            artwork: ArtworkCache::new(deps.db.clone(), deps.artwork_dir, images_http),
            db: deps.db,
            settings: deps.settings,
            secrets: deps.secrets,
            tmdb,
            anilist,
            tmdb_http,
            anilist_http,
            tmdb_api_base: deps.endpoints.tmdb_api,
            image_base_override: deps.endpoints.tmdb_image_base,
            items: KeyedLocks::default(),
            tmdb_ready: AtomicBool::new(false),
        };
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    pub fn artwork(&self) -> &ArtworkCache {
        &self.inner.artwork
    }

    pub fn cache(&self) -> &MetaCache {
        &self.inner.cache
    }

    fn db(&self) -> &Db {
        &self.inner.db
    }

    fn settings(&self) -> Settings {
        self.inner.settings.get()
    }

    fn tmdb_opts(st: &Settings) -> TmdbOptions {
        TmdbOptions {
            language: st.metadata.language.clone(),
            include_adult: st.metadata.include_adult,
        }
    }

    fn anilist_opts(st: &Settings) -> AniListOptions {
        AniListOptions {
            title_language: st.metadata.title_language,
            include_adult: st.metadata.include_adult,
        }
    }

    fn ttl(st: &Settings) -> Duration {
        Duration::from_secs(u64::from(st.metadata.cache_ttl_hours.max(1)) * 3600)
    }

    // ---- status ------------------------------------------------------------------

    pub fn credential_status(&self) -> CredentialStatus {
        self.inner.secrets.status()
    }

    pub fn connectivity(&self) -> Connectivity {
        let describe = |provider: Provider, http: &HttpCore, configured: bool| ProviderStatus {
            provider,
            reachability: match http.reachability() {
                Reachability::Unknown => "unknown",
                Reachability::Online => "online",
                Reachability::Offline => "offline",
            }
            .to_string(),
            last_error: http.last_error(),
            last_success_at: http.last_success_at(),
            configured,
        };
        let tmdb = describe(
            Provider::Tmdb,
            &self.inner.tmdb_http,
            self.inner.tmdb.has_credential(),
        );
        let anilist = describe(Provider::Anilist, &self.inner.anilist_http, true);
        let any_online = [&tmdb, &anilist].iter().any(|p| p.reachability == "online");
        let any_offline = [&tmdb, &anilist]
            .iter()
            .any(|p| p.reachability == "offline");
        Connectivity {
            online: if any_online {
                Some(true)
            } else if any_offline {
                Some(false)
            } else {
                None
            },
            providers: vec![tmdb, anilist],
        }
    }

    /// "Retry connection": forget that the providers were unreachable.
    pub fn reset_connectivity(&self) {
        self.inner.tmdb_http.reset_offline();
        self.inner.anilist_http.reset_offline();
        self.inner.artwork.http().reset_offline();
    }

    pub async fn test_tmdb_credential(&self, candidate: Option<String>) -> Result<CredentialTest> {
        let (client, kind) = match candidate
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
        {
            Some(value) => {
                if value.len() < 16
                    || value.len() > 1024
                    || value.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return Ok(CredentialTest {
                        ok: false,
                        reachable: true,
                        message: "That does not look like a TMDB API key or read-access token."
                            .into(),
                        kind: None,
                    });
                }
                let cred = TmdbCredential {
                    kind: TmdbCredential::classify(&value),
                    value,
                    source: crate::config::CredentialSource::Stored,
                };
                let kind = cred.kind;
                let base = self.inner.tmdb_api_base.clone();
                let client = TmdbClient::new(
                    self.inner.tmdb_http.clone(),
                    base,
                    Arc::new(move || Some(cred.clone())),
                );
                (Some(client), Some(kind))
            }
            None => (None, self.inner.secrets.tmdb_credential().map(|c| c.kind)),
        };
        let client_ref = client.as_ref().unwrap_or(&self.inner.tmdb);
        if !client_ref.has_credential() {
            return Ok(CredentialTest {
                ok: false,
                reachable: true,
                message: "No TMDB credential is configured.".into(),
                kind: None,
            });
        }
        match client_ref.check_credentials().await {
            Ok(()) => {
                if client.is_none() {
                    // the stored credential works: pick up TMDB's own image configuration now
                    self.inner.tmdb_ready.store(false, Ordering::Relaxed);
                    self.ensure_tmdb_ready().await;
                }
                Ok(CredentialTest {
                    ok: true,
                    reachable: true,
                    message: "TMDB accepted the credential.".into(),
                    kind,
                })
            }
            Err(NoirError::InvalidCredentials { .. }) => Ok(CredentialTest {
                ok: false,
                reachable: true,
                message: "TMDB rejected this credential. Check that it is a v3 API key or a v4 read-access token.".into(),
                kind,
            }),
            Err(e) if is_unreachable(&e) => Ok(CredentialTest {
                ok: false,
                reachable: false,
                message: format!("TMDB could not be reached ({}). The credential was not checked.", short_error(&e)),
                kind,
            }),
            Err(e) => Ok(CredentialTest {
                ok: false,
                reachable: true,
                message: short_error(&e),
                kind,
            }),
        }
    }

    pub async fn test_anilist(&self) -> Result<()> {
        self.inner.anilist.ping().await
    }

    /// Fetches TMDB's image configuration once (cached for a month). Failures are
    /// silent: the documented defaults work for every known deployment.
    async fn ensure_tmdb_ready(&self) {
        if self.inner.tmdb_ready.load(Ordering::Relaxed) || !self.inner.tmdb.has_credential() {
            return;
        }
        let fetched = self
            .cached(
                Provider::Tmdb,
                "config",
                "images",
                CONFIG_TTL,
                false,
                || self.inner.tmdb.configuration(),
            )
            .await;
        if let Ok(f) = fetched {
            let mut cfg = f.value;
            if let Some(base) = &self.inner.image_base_override {
                cfg.base_url = base.clone();
            }
            self.inner.tmdb.set_image_config(cfg);
            self.inner.tmdb_ready.store(true, Ordering::Relaxed);
        }
    }

    // ---- cached provider access -----------------------------------------------------

    async fn cached<T, Fut>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
        ttl: Duration,
        force: bool,
        fetch: impl FnOnce() -> Fut,
    ) -> Result<Fetched<T>>
    where
        T: Serialize + DeserializeOwned,
        Fut: Future<Output = Result<T>>,
    {
        self.inner
            .cache
            .fetch(provider, kind, key, ttl, force, |_etag| async move {
                Ok(Fresh::Modified {
                    value: fetch().await?,
                    etag: None,
                })
            })
            .await
    }

    /// Like [`Self::cached`], but a *forced* fetch that cannot reach the provider
    /// serves what was cached before (flagged stale) instead of failing: a shelf
    /// the user pulled to refresh should not turn blank because the network is down.
    async fn cached_or_stale<T, Fut>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
        ttl: Duration,
        force: bool,
        fetch: impl FnOnce() -> Fut,
    ) -> Result<Fetched<T>>
    where
        T: Serialize + DeserializeOwned,
        Fut: Future<Output = Result<T>>,
    {
        match self.cached(provider, kind, key, ttl, force, fetch).await {
            Err(e) if force && (is_unreachable(&e) || matches!(e, NoirError::Provider { .. })) => {
                match self.inner.cache.peek::<T>(provider, kind, key).await? {
                    Some(mut old) => {
                        old.stale = true;
                        Ok(old)
                    }
                    None => Err(e),
                }
            }
            other => other,
        }
    }

    fn require_tmdb(&self) -> Result<()> {
        if self.inner.tmdb.has_credential() {
            Ok(())
        } else {
            Err(NoirError::MissingCredentials {
                provider: self.inner.tmdb_http.provider().to_string(),
            })
        }
    }

    async fn search(
        &self,
        source: Source,
        req: &SearchRequest,
        st: &Settings,
        force: bool,
    ) -> Result<Vec<Candidate>> {
        let norm = crate::util::normalize_title(&req.title);
        match source {
            Source::Tmdb(kind) => {
                self.require_tmdb()?;
                self.ensure_tmdb_ready().await;
                let opts = Self::tmdb_opts(st);
                let key = crate::metadata::cache::keys::tmdb_search(
                    kind.as_str(),
                    &norm,
                    &req.year,
                    &opts.language,
                    opts.include_adult,
                );
                let fetched = self
                    .cached(Provider::Tmdb, "search", &key, SEARCH_TTL, force, || {
                        self.inner.tmdb.search(kind, &req.title, req.year, &opts)
                    })
                    .await?;
                Ok(fetched.value)
            }
            Source::AniList => {
                let opts = Self::anilist_opts(st);
                let key = crate::metadata::cache::keys::anilist_search(
                    &norm,
                    req.category.as_str(),
                    req.all_formats,
                    &opts.title_language,
                    opts.include_adult,
                );
                let fetched = self
                    .cached(Provider::Anilist, "search", &key, SEARCH_TTL, force, || {
                        self.inner.anilist.search(req, &opts)
                    })
                    .await?;
                Ok(fetched.value)
            }
        }
    }

    async fn tmdb_details(
        &self,
        kind: TmdbKind,
        id: &str,
        st: &Settings,
        force: bool,
    ) -> Result<Fetched<MediaMetadata>> {
        self.require_tmdb()?;
        self.ensure_tmdb_ready().await;
        let opts = Self::tmdb_opts(st);
        let key = crate::metadata::cache::keys::tmdb_details(kind.as_str(), id, &opts.language);
        self.cached(
            Provider::Tmdb,
            "details",
            &key,
            Self::ttl(st),
            force,
            || self.inner.tmdb.details(kind, id, &opts),
        )
        .await
    }

    async fn tmdb_season(
        &self,
        id: &str,
        season: i32,
        st: &Settings,
        force: bool,
    ) -> Result<Fetched<SeasonDetails>> {
        self.require_tmdb()?;
        let opts = Self::tmdb_opts(st);
        let key = crate::metadata::cache::keys::tmdb_season(id, season, &opts.language);
        self.cached(Provider::Tmdb, "season", &key, Self::ttl(st), force, || {
            self.inner.tmdb.season(id, season, &opts)
        })
        .await
    }

    async fn anilist_details(
        &self,
        id: &str,
        st: &Settings,
        force: bool,
    ) -> Result<Fetched<MediaMetadata>> {
        let opts = Self::anilist_opts(st);
        let key = crate::metadata::cache::keys::anilist_details(
            id,
            &opts.title_language,
            opts.include_adult,
        );
        self.cached(
            Provider::Anilist,
            "details",
            &key,
            Self::ttl(st),
            force,
            || self.inner.anilist.details(id, &opts),
        )
        .await
    }

    /// An AniList entry as the season resolution needs it: with its relations. A record cached by an
    /// older version does not know them, and is fetched once more.
    async fn anilist_entry(&self, id: String, st: &Settings, force: bool) -> Result<MediaMetadata> {
        let mut fetched = self.anilist_details(&id, st, force).await?;
        if fetched.value.series_links.is_none() && !force {
            fetched = self.anilist_details(&id, st, true).await?;
        }
        Ok(fetched.value)
    }

    /// The entries the person chose for seasons of this title.
    async fn manual_seasons(&self, media_id: i64) -> Result<Vec<(i32, String)>> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT season_number, external_id FROM seasons
              WHERE media_item_id = ? AND source = 'anilist' AND source_type = 'manual'
                AND external_id IS NOT NULL
              ORDER BY season_number",
        )
        .bind(media_id)
        .fetch_all(self.db().pool())
        .await?;
        Ok(rows.into_iter().map(|(n, id)| (n as i32, id)).collect())
    }

    /// The other seasons of an AniList title: its TV sequel entries (see [`seasons`]) and the entries the
    /// person chose by hand. `None` when there is nothing to say about seasons, or when nothing could be
    /// found out: the seasons the item has then stay exactly as they are.
    ///
    /// When the whole series is known, the title's season and episode totals describe the whole series
    /// (the sum of its entries), not only its first entry.
    async fn anilist_seasons(
        &self,
        row: &MediaRow,
        meta: &mut MediaMetadata,
        st: &Settings,
        force: bool,
    ) -> Option<SeasonSet> {
        if meta.series_links.is_none() {
            // cached by an older version, which did not keep the relations: ask once more
            if let Ok(f) = self
                .anilist_details(&meta.external_id.clone(), st, true)
                .await
            {
                *meta = f.value;
            }
        }
        let manual = match self.manual_seasons(row.id).await {
            Ok(m) => m,
            Err(e) => {
                warn!(media = row.id, error = %e, "the chosen seasons could not be read");
                return None;
            }
        };
        let local = {
            let mut conn = self.db().pool().acquire().await.ok()?;
            apply::local_season_extents(&mut conn, row.id).await.ok()?
        };
        let chain = seasons::resolve_chain(meta, |id| self.anilist_entry(id, st, force)).await;
        let mut chosen = Vec::with_capacity(manual.len());
        for (number, id) in manual {
            let entry = match self.anilist_entry(id.clone(), st, force).await {
                Ok(entry) => Some(entry),
                Err(e) => {
                    debug!(season = number, entry = %id, "the chosen entry could not be loaded: {e}");
                    None
                }
            };
            chosen.push((number, entry));
        }
        let (set, skipped) = seasons::assemble(&chain, &chosen, &local)?;
        for s in &skipped {
            debug!(media = row.id, "no season entry: {s:?}");
        }
        if set.complete && skipped.is_empty() && chain.end == seasons::ChainEnd::Complete {
            let counts: Option<Vec<u32>> = set.seasons.iter().map(|s| s.episode_count).collect();
            if let (true, Some(counts)) = (set.seasons.len() >= 2, counts) {
                meta.episode_count = Some(counts.iter().sum());
                meta.season_count = Some(counts.len() as u32);
            }
        }
        Some(set)
    }

    // ---- fetching everything about one title ------------------------------------------

    async fn fetch_full(
        &self,
        row: &MediaRow,
        source: Source,
        id: &str,
        fields: &RefreshFields,
        st: &Settings,
        mode: FetchMode,
    ) -> Result<Fetch> {
        let FetchMode {
            force,
            seasons: with_seasons,
        } = mode;
        match source {
            Source::Tmdb(kind) => {
                let details = self.tmdb_details(kind, id, st, force).await?;
                let meta = details.value;
                let mut partial = false;
                let mut bundle = None;
                if (fields.episodes || fields.artwork) && kind == TmdbKind::Tv {
                    let (b, incomplete) = self.tmdb_bundle(&meta, id, st, force).await;
                    partial = incomplete;
                    bundle = Some(b);
                }
                Ok(Fetch {
                    meta,
                    bundle,
                    seasons: None,
                    fallback: None,
                    partial,
                })
            }
            Source::AniList => {
                let details = self.anilist_details(id, st, force).await?;
                let mut meta = details.value;
                let is_movie = row.category == Category::AnimeMovie
                    || meta
                        .extra
                        .format
                        .as_deref()
                        .is_some_and(|f| f.eq_ignore_ascii_case("movie"));
                let mut bundle = None;
                let mut fallback = None;
                if (fields.episodes || fields.artwork) && !is_movie {
                    let hint = {
                        let mut conn = self.db().pool().acquire().await?;
                        apply::local_season_hint(&mut conn, row.id).await?
                    };
                    let local_season = match hint {
                        SeasonHint::Single(s) => Some(s),
                        SeasonHint::Empty => Some(1),
                        SeasonHint::Mixed => None,
                    };
                    let mut anilist_eps: Vec<EpisodeMetadata> = Vec::new();
                    if let Some(season) = local_season {
                        anilist_eps = meta
                            .episodes
                            .iter()
                            .cloned()
                            .map(|mut e| {
                                e.season = season;
                                e
                            })
                            .collect();
                    }
                    // the numbers AniList really names (an entry without a title says nothing)
                    let covered: HashSet<i32> = anilist_eps
                        .iter()
                        .filter(|e| e.title.is_some())
                        .map(|e| e.number)
                        .collect();
                    let anilist_bundle =
                        |episodes: Vec<EpisodeMetadata>, filled: Option<FilledEpisodes>| {
                            EpisodeBundle {
                                source: "anilist",
                                image_provider: Provider::Anilist,
                                seasons: Vec::new(),
                                episodes,
                                // AniList's list is never claimed to be exhaustive
                                complete: false,
                                filled,
                            }
                        };
                    let may_fill = st.metadata.anime_episode_fallback && local_season.is_some();
                    if !covered.is_empty() {
                        // AniList's list comes from the streaming sites and is often partial: five
                        // episodes of twelve. What is on disk and not in that list is asked of the
                        // TMDB fallback, when the viewer switched it on, instead of being left
                        // without a title or a picture.
                        let mut filled = None;
                        let season = local_season.unwrap_or(1);
                        let uncovered = if may_fill {
                            let mut conn = self.db().pool().acquire().await?;
                            apply::local_episode_numbers(&mut conn, row.id, season)
                                .await?
                                .iter()
                                .any(|n| !covered.contains(n))
                        } else {
                            false
                        };
                        if uncovered {
                            match self.try_fallback(&meta, season, st, force).await {
                                FallbackResult::Found(b, info) => {
                                    filled = Some(FilledEpisodes {
                                        source: b.source,
                                        image_provider: b.image_provider,
                                        episodes: b
                                            .episodes
                                            .into_iter()
                                            .filter(|e| !covered.contains(&e.number))
                                            .collect(),
                                    });
                                    fallback = Some(info);
                                }
                                FallbackResult::NotApplicable => {}
                                // TMDB cannot be reached right now: what it supplied before stays
                                FallbackResult::Unavailable => {
                                    filled = Some(FilledEpisodes {
                                        source: "tmdb-fallback",
                                        image_provider: Provider::Tmdb,
                                        episodes: Vec::new(),
                                    });
                                    fallback = row.extra().fallback;
                                }
                            }
                        }
                        bundle = Some(anilist_bundle(anilist_eps, filled));
                    } else if may_fill {
                        match self
                            .try_fallback(&meta, local_season.unwrap_or(1), st, force)
                            .await
                        {
                            FallbackResult::Found(b, info) => {
                                bundle = Some(b);
                                fallback = Some(info);
                            }
                            FallbackResult::NotApplicable => {
                                bundle = Some(anilist_bundle(Vec::new(), None))
                            }
                            FallbackResult::Unavailable => {}
                        }
                    } else {
                        // clears TMDB fallback data left over from when the option was on
                        bundle = Some(anilist_bundle(Vec::new(), None));
                    }
                }
                // The other seasons of the title are its sequel entries (and the entries the person chose
                // by hand). Looked at last: nothing above depends on them, and what the resolution
                // learns about the whole series (how many episodes in all) belongs to the title.
                let mut seasons = None;
                if with_seasons && (fields.episodes || fields.artwork) && !is_movie {
                    seasons = self.anilist_seasons(row, &mut meta, st, force).await;
                }
                Ok(Fetch {
                    meta,
                    bundle,
                    seasons,
                    fallback,
                    partial: false,
                })
            }
        }
    }

    /// Every season of a TMDB series. Failures are isolated per season; the bundle
    /// says whether it is complete.
    async fn tmdb_bundle(
        &self,
        meta: &MediaMetadata,
        id: &str,
        st: &Settings,
        force: bool,
    ) -> (EpisodeBundle, bool) {
        let numbers: Vec<i32> = meta
            .seasons
            .iter()
            .filter(|s| (0..=MAX_SEASONS).contains(&s.number) && s.episode_count != Some(0))
            .map(|s| s.number)
            .collect();
        let results: Vec<(i32, Result<Fetched<SeasonDetails>>)> = stream::iter(numbers)
            .map(|n| async move { (n, self.tmdb_season(id, n, st, force).await) })
            .buffer_unordered(SEASON_CONCURRENCY)
            .collect()
            .await;
        let mut incomplete = false;
        let mut episodes: Vec<EpisodeMetadata> = Vec::new();
        let mut seasons = meta.seasons.clone();
        for (n, result) in results {
            match result {
                Ok(f) => {
                    if let Some(s) = seasons.iter_mut().find(|s| s.number == n) {
                        s.episode_count = Some(f.value.episodes.len() as u32)
                            .filter(|c| *c > 0)
                            .or(s.episode_count);
                        merge_season_details(s, &f.value.info);
                    }
                    episodes.extend(f.value.episodes);
                }
                Err(e) => {
                    debug!(season = n, "season could not be loaded: {e}");
                    incomplete = true;
                }
            }
        }
        episodes.sort_by_key(|e| (e.season, e.number));
        (
            EpisodeBundle {
                source: "tmdb",
                image_provider: Provider::Tmdb,
                seasons,
                episodes,
                complete: !incomplete,
                filled: None,
            },
            incomplete,
        )
    }

    async fn try_fallback(
        &self,
        anilist: &MediaMetadata,
        local_season: i32,
        st: &Settings,
        force: bool,
    ) -> FallbackResult {
        if !self.inner.tmdb.has_credential() {
            return FallbackResult::Unavailable;
        }
        let source = Source::Tmdb(TmdbKind::Tv);
        let mut titles: Vec<String> = vec![anilist.title.clone()];
        for t in anilist
            .extra
            .title_english
            .iter()
            .chain(anilist.extra.title_romaji.iter())
            .chain(anilist.original_title.iter())
        {
            if !titles.contains(t) {
                titles.push(t.clone());
            }
        }
        let mut pool: Vec<Candidate> = Vec::new();
        let mut picked = None;
        for title in titles.into_iter().take(2) {
            let req = SearchRequest {
                title,
                year: None,
                category: Category::Series,
                all_formats: false,
            };
            match self.search(source, &req, st, force).await {
                Ok(found) => merge_candidates(&mut pool, found),
                Err(_) => return FallbackResult::Unavailable,
            }
            picked = fallback::pick_series(anilist, pool.clone());
            if picked.is_some() {
                break;
            }
        }
        let Some(series) = picked else {
            return FallbackResult::NotApplicable;
        };
        let tv = match self
            .tmdb_details(TmdbKind::Tv, &series.external_id, st, force)
            .await
        {
            Ok(f) => f.value,
            Err(_) => return FallbackResult::Unavailable,
        };
        let Some(season_number) = fallback::pick_season(anilist, &tv) else {
            return FallbackResult::NotApplicable;
        };
        let season = match self
            .tmdb_season(&series.external_id, season_number, st, force)
            .await
        {
            Ok(f) => f.value,
            Err(_) => return FallbackResult::Unavailable,
        };
        match fallback::into_bundle(&season, anilist.episode_count, local_season) {
            Some(bundle) => FallbackResult::Found(
                bundle,
                FallbackInfo {
                    provider: Provider::Tmdb,
                    external_id: series.external_id,
                    title: tv.title,
                },
            ),
            None => FallbackResult::NotApplicable,
        }
    }

    // ---- writing ---------------------------------------------------------------------------

    async fn commit(
        &self,
        row: &MediaRow,
        fetched: &Fetch,
        state: MetadataState,
        fields: RefreshFields,
    ) -> Result<apply::ApplyReport> {
        let mut tx = self.db().begin().await?;
        let report = apply::apply(
            &mut tx,
            row.id,
            &ApplyInput {
                meta: &fetched.meta,
                state,
                fields,
                episodes: fetched.bundle.as_ref(),
                seasons: fetched.seasons.as_ref(),
                fallback: fetched.fallback.clone(),
                now: now_secs(),
            },
        )
        .await?;
        sqlx::query("DELETE FROM refresh_queue WHERE media_item_id = ?")
            .bind(row.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(report)
    }

    async fn set_error(
        &self,
        id: i64,
        state: Option<MetadataState>,
        message: &str,
        bump_attempts: bool,
    ) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "UPDATE media_items SET
                metadata_state = COALESCE(?1, metadata_state), metadata_error = ?2,
                metadata_attempts = metadata_attempts + ?3, last_metadata_attempt = ?4, updated_at = ?4
              WHERE id = ?5",
        )
        .bind(state.map(MetadataState::as_str))
        .bind(message)
        .bind(i64::from(bump_attempts))
        .bind(now)
        .bind(id)
        .execute(self.db().pool())
        .await?;
        Ok(())
    }

    /// Records a failed attempt and tells the caller what it means.
    async fn fail_match(&self, row: &MediaRow, err: NoirError) -> Result<MatchOutcome> {
        let settled = row.state().is_resolved();
        let message = short_error(&err);
        if is_credential_problem(&err) {
            let state = (!settled).then_some(MetadataState::NeedsCredentials);
            self.set_error(row.id, state, &message, false).await?;
            return Ok(MatchOutcome::NeedsCredentials);
        }
        match err {
            // Nothing is written: being offline is not a property of the item.
            NoirError::Offline { .. } => Ok(MatchOutcome::Offline),
            NoirError::Network { .. } | NoirError::RateLimited { .. } => {
                self.set_error(row.id, None, &message, true).await?;
                Ok(MatchOutcome::Retry { message })
            }
            _ => {
                let state = (!settled).then_some(MetadataState::Error);
                self.set_error(row.id, state, &message, true).await?;
                Ok(MatchOutcome::Failed { message })
            }
        }
    }

    async fn local_shape(&self, media_id: i64) -> Result<LocalShape> {
        let (max_season, max_episode, count): (Option<i64>, Option<i64>, i64) = sqlx::query_as(
            "SELECT MAX(COALESCE(parsed_season, 1)),
                    MAX(CASE WHEN COALESCE(parsed_season, 1) = 1 THEN parsed_episode END),
                    COUNT(*)
               FROM file_entries WHERE media_item_id = ? AND role = 'episode' AND status = 'present'",
        )
        .bind(media_id)
        .fetch_one(self.db().pool())
        .await?;
        Ok(LocalShape {
            max_season: max_season.filter(|s| *s > 0).map(|s| s as u32),
            max_episode: max_episode.filter(|e| *e > 0).map(|e| e as u32),
            file_count: count.max(0) as u32,
        })
    }

    async fn load(&self, media_id: i64) -> Result<MediaRow> {
        media::get(self.db().pool(), media_id)
            .await?
            .ok_or_else(|| NoirError::not_found(format!("library item {media_id}")))
    }

    // ---- automatic matching ------------------------------------------------------------------

    /// Finds the provider record for a folder. `rematch` also re-evaluates an item
    /// that was matched automatically (never one the user chose).
    pub async fn auto_match(&self, media_id: i64, rematch: bool) -> Result<MatchOutcome> {
        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let row = self.load(media_id).await?;
        let state = row.state();
        if state == MetadataState::Manual || (state == MetadataState::Matched && !rematch) {
            return Ok(MatchOutcome::Skipped);
        }
        let st = self.settings();
        let source = source_of(&row, &st);
        if let Source::Tmdb(_) = source {
            if let Err(e) = self.require_tmdb() {
                return self.fail_match(&row, e).await;
            }
        }

        let shape = self.local_shape(media_id).await?;
        let year = row.folder_year.and_then(|y| u16::try_from(y).ok());
        let variants = query_variants(&row.folder_title, year, matches!(source, Source::Tmdb(_)));
        let alt: Vec<String> = variants
            .iter()
            .skip(1)
            .map(|(t, _)| t.clone())
            .filter(|t| *t != variants[0].0)
            .collect();
        let query = MatchQuery {
            title: &variants[0].0,
            alt_titles: &alt,
            year,
            category: row.category,
            shape,
        };
        let policy = MatchPolicy::default();

        let mut pool: Vec<Candidate> = Vec::new();
        let mut ranking = matching::rank(&query, Vec::new(), &policy);
        for (title, variant_year) in &variants {
            let req = SearchRequest {
                title: title.clone(),
                year: *variant_year,
                category: row.category,
                all_formats: false,
            };
            match self.search(source, &req, &st, false).await {
                Ok(found) => merge_candidates(&mut pool, found),
                Err(e) => return self.fail_match(&row, e).await,
            }
            ranking = matching::rank(&query, pool.clone(), &policy);
            if matches!(ranking.decision, Decision::Resolved(_)) {
                break;
            }
        }

        match ranking.decision {
            Decision::Resolved(i) => {
                let winner = &ranking.scored[i];
                let (candidate, score) = (winner.candidate.clone(), winner.score);
                let fetched = match self
                    .fetch_full(
                        &row,
                        source,
                        &candidate.external_id,
                        &RefreshFields::all(),
                        &st,
                        FetchMode {
                            force: false,
                            seasons: true,
                        },
                    )
                    .await
                {
                    Ok(f) => f,
                    Err(e) => return self.fail_match(&row, e).await,
                };
                self.commit(&row, &fetched, MetadataState::Matched, RefreshFields::all())
                    .await?;
                info!(media = media_id, provider = candidate.provider.as_str(), id = %candidate.external_id, "matched");
                Ok(MatchOutcome::Matched {
                    provider: candidate.provider,
                    external_id: candidate.external_id,
                    title: fetched.meta.title,
                    score,
                })
            }
            Decision::Ambiguous => {
                let shortlist: Vec<&Scored> = ranking.shortlist(&policy);
                let count = shortlist.len() as u32;
                self.park_candidates(&row, &shortlist).await?;
                Ok(MatchOutcome::Ambiguous { candidates: count })
            }
            Decision::NotFound => {
                if !state.is_resolved() {
                    self.set_state(media_id, MetadataState::NotFound).await?;
                }
                Ok(MatchOutcome::NotFound)
            }
        }
    }

    async fn set_state(&self, id: i64, state: MetadataState) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "UPDATE media_items SET metadata_state = ?, metadata_error = NULL, metadata_attempts = 0,
                    last_metadata_attempt = ?, updated_at = ? WHERE id = ?",
        )
        .bind(state.as_str())
        .bind(now)
        .bind(now)
        .bind(id)
        .execute(self.db().pool())
        .await?;
        Ok(())
    }

    fn candidate_dto(poster: Option<String>, scored: &Scored) -> CandidateDto {
        let c = &scored.candidate;
        CandidateDto {
            provider: c.provider,
            external_id: c.external_id.clone(),
            title: c.title.clone(),
            original_title: c.original_title.clone(),
            year: c.year,
            overview: c.overview.clone(),
            poster,
            rating: c.rating,
            format: c.format.as_deref().map(|f| pretty_format(c.provider, f)),
            episode_count: c.episode_count,
            score: scored.score,
        }
    }

    /// Stores the candidates of an undecided item (with their posters referenced
    /// for on-demand download) and flags it for the user to review.
    async fn park_candidates(&self, row: &MediaRow, shortlist: &[&Scored]) -> Result<()> {
        let mut tx = self.db().begin().await?;
        let mut dtos = Vec::with_capacity(shortlist.len());
        for s in shortlist {
            let poster = match &s.candidate.poster {
                Some(img) => {
                    ArtworkCache::register(&mut tx, s.candidate.provider, ArtKind::Candidate, img)
                        .await
                        .ok()
                }
                None => None,
            };
            dtos.push(Self::candidate_dto(poster, s));
        }
        let mut extra: MediaExtra = row.extra();
        extra.candidates = dtos;
        let now = now_secs();
        sqlx::query(
            "UPDATE media_items SET metadata_state = 'ambiguous', extra = ?, metadata_error = NULL,
                    metadata_attempts = 0, last_metadata_attempt = ?, updated_at = ? WHERE id = ?",
        )
        .bind(serde_json::to_string(&extra)?)
        .bind(now)
        .bind(now)
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    // ---- manual matching -----------------------------------------------------------------------

    /// A manual search for the selection screen: any query, either provider, every
    /// format. Problems (offline, no credential) are reported in the response, not
    /// as errors, so the screen can explain them.
    pub async fn candidates(
        &self,
        media_id: i64,
        query: Option<String>,
        provider: Option<Provider>,
    ) -> Result<CandidatesResponse> {
        let row = self.load(media_id).await?;
        let st = self.settings();
        let source = match provider {
            Some(Provider::Anilist) if row.category.is_anime() => Source::AniList,
            Some(Provider::Anilist) => {
                return Err(NoirError::invalid("AniList only covers anime"));
            }
            Some(Provider::Tmdb) => Source::Tmdb(tmdb_kind(row.category)),
            None => source_of(&row, &st),
        };
        let typed = query
            .map(|q| q.trim().to_string())
            .filter(|q| !q.is_empty());
        let text = typed.clone().unwrap_or_else(|| row.folder_title.clone());
        let mut response = CandidatesResponse {
            provider: source.provider(),
            query: text.clone(),
            candidates: Vec::new(),
            needs_credentials: false,
            offline: false,
            message: None,
        };
        let year = if typed.is_some() {
            None
        } else {
            row.folder_year.and_then(|y| u16::try_from(y).ok())
        };
        let req = SearchRequest {
            title: text.clone(),
            year: if matches!(source, Source::Tmdb(_)) {
                year
            } else {
                None
            },
            category: row.category,
            all_formats: true,
        };
        let found = match self.search(source, &req, &st, typed.is_some()).await {
            Ok(v) => v,
            Err(e) if is_credential_problem(&e) => {
                response.needs_credentials = true;
                response.message = Some(
                    "TMDB needs a valid API key or read-access token. Add one in Settings.".into(),
                );
                return Ok(response);
            }
            Err(e) if is_unreachable(&e) => {
                response.offline = true;
                response.message = Some(format!(
                    "{} cannot be reached right now.",
                    source.provider().as_str().to_uppercase()
                ));
                return Ok(response);
            }
            Err(e) => {
                response.message = Some(short_error(&e));
                return Ok(response);
            }
        };

        let shape = self.local_shape(media_id).await?;
        let query = MatchQuery {
            title: &text,
            alt_titles: &[],
            year,
            category: row.category,
            shape,
        };
        let policy = MatchPolicy {
            max_shown: MANUAL_SHORTLIST,
            ..MatchPolicy::default()
        };
        let ranking = matching::rank(&query, found, &policy);
        let mut conn = self.db().pool().acquire().await?;
        for s in ranking.scored.iter().take(MANUAL_SHORTLIST) {
            let poster = match &s.candidate.poster {
                Some(img) => {
                    ArtworkCache::register(&mut conn, s.candidate.provider, ArtKind::Candidate, img)
                        .await
                        .ok()
                }
                None => None,
            };
            response.candidates.push(Self::candidate_dto(poster, s));
        }
        if response.candidates.is_empty() {
            response.message = Some("Nothing matched that search.".into());
        }
        Ok(response)
    }

    /// The user's choice: attach `external_id` to the folder. Settled for good
    /// (`manual`), with fresh data and every field.
    pub async fn set_match(
        &self,
        media_id: i64,
        provider: Provider,
        external_id: &str,
    ) -> Result<MatchSummary> {
        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let row = self.load(media_id).await?;
        let st = self.settings();
        let source = match provider {
            Provider::Anilist if row.category.is_anime() => Source::AniList,
            Provider::Anilist => return Err(NoirError::invalid("AniList only covers anime")),
            Provider::Tmdb => Source::Tmdb(tmdb_kind(row.category)),
        };
        let external_id = external_id.trim();
        let fetched = self
            .fetch_full(
                &row,
                source,
                external_id,
                &RefreshFields::all(),
                &st,
                FetchMode {
                    force: true,
                    seasons: true,
                },
            )
            .await?;
        let used_fallback = fetched.fallback.is_some();
        self.commit(&row, &fetched, MetadataState::Manual, RefreshFields::all())
            .await?;
        info!(
            media = media_id,
            provider = provider.as_str(),
            id = external_id,
            "matched manually"
        );
        Ok(MatchSummary {
            media_id,
            provider,
            external_id: fetched.meta.external_id.clone(),
            title: fetched.meta.title.clone(),
            year: fetched.meta.year,
            fallback_used: used_fallback,
        })
    }

    /// Forgets the match (and everything the provider supplied) so the folder can
    /// be matched again. Files, history and favourites are untouched.
    pub async fn reset_match(&self, media_id: i64) -> Result<()> {
        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let mut tx = self.db().begin().await?;
        media::reset_provider_data(&mut tx, media_id).await?;
        sqlx::query("DELETE FROM refresh_queue WHERE media_item_id = ?")
            .bind(media_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    // ---- one season --------------------------------------------------------------------------

    /// Asks the provider again about one season of a title, and writes down that season's record, its
    /// pictures and (TMDB) its episodes. The title's own record, the other seasons, files and watch
    /// history are not touched. A provider that cannot be reached is an error; the season keeps what
    /// it had.
    pub async fn season_refresh(&self, media_id: i64, season: i32) -> Result<SeasonRefreshOutcome> {
        if !(0..=MAX_SEASONS).contains(&season) {
            return Err(NoirError::invalid("that is not a season number"));
        }
        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let row = self.load(media_id).await?;
        if row.category.is_movie() {
            return Err(NoirError::invalid("a movie has no seasons"));
        }
        if !row.state().is_resolved() {
            return Err(NoirError::invalid(
                "this title is not matched yet: match it first, then its seasons can be refreshed",
            ));
        }
        let st = self.settings();
        let known: Option<(Option<String>, Option<String>, String)> = sqlx::query_as(
            "SELECT external_id, source, source_type FROM seasons
              WHERE media_item_id = ? AND season_number = ?",
        )
        .bind(media_id)
        .bind(i64::from(season))
        .fetch_optional(self.db().pool())
        .await?;
        let (info, episodes, source, images): (
            SeasonInfo,
            Vec<EpisodeMetadata>,
            &'static str,
            Provider,
        ) = match (&known, source_of(&row, &st)) {
            // an entry of AniList is this season (found through the sequels, or chosen by hand)
            (Some((Some(entry_id), Some(src), kind)), _) if src == "anilist" => {
                let entry = self.anilist_entry(entry_id.clone(), &st, true).await?;
                (
                    seasons::season_from_entry(&entry, season, SeasonSource::parse(kind)),
                    Vec::new(),
                    "anilist",
                    Provider::Anilist,
                )
            }
            (_, Source::Tmdb(TmdbKind::Tv)) => {
                let Some(show) = row.external_metadata_id.clone() else {
                    return Err(NoirError::other(
                        "the item is matched but has no provider id",
                    ));
                };
                let f = self.tmdb_season(&show, season, &st, true).await?;
                (f.value.info, f.value.episodes, "tmdb", Provider::Tmdb)
            }
            (None, Source::AniList) if season == 1 => {
                // the title's own entry is its first season; a title with a single season has
                // no season record to refresh (refresh the title instead)
                return Err(NoirError::invalid(
                    "this title has a single season: refresh the title instead",
                ));
            }
            _ => {
                return Err(NoirError::invalid(format!(
                        "season {season} has no entry at the provider to refresh: choose one with \"Match this season\""
                    )));
            }
        };
        let mut tx = self.db().begin().await?;
        let report = apply::apply_season(
            &mut tx,
            media_id,
            &SeasonRefresh {
                season: &info,
                source,
                images,
                episodes: &episodes,
                now: now_secs(),
            },
        )
        .await?;
        tx.commit().await?;
        info!(media = media_id, season, "season refreshed");
        Ok(SeasonRefreshOutcome {
            season,
            updated: report.seasons_written > 0,
            episodes_written: report.episodes_written,
        })
    }

    /// A manual search for the entry that is one season of an anime (AniList, every format).
    pub async fn season_candidates(
        &self,
        media_id: i64,
        season: i32,
        query: Option<String>,
    ) -> Result<CandidatesResponse> {
        if !(0..=MAX_SEASONS).contains(&season) {
            return Err(NoirError::invalid("that is not a season number"));
        }
        let row = self.load(media_id).await?;
        if !row.category.is_anime() || row.category.is_movie() {
            return Err(NoirError::invalid(
                "only anime seasons can be matched to an entry",
            ));
        }
        let query = query
            .map(|q| q.trim().to_string())
            .filter(|q| !q.is_empty())
            .unwrap_or_else(|| row.title.clone());
        self.candidates(media_id, Some(query), Some(Provider::Anilist))
            .await
    }

    /// The person's choice: this AniList entry is `season` of the title. It is written down as a manual
    /// association, which automatic resolution never replaces, and the entry's data becomes the
    /// season's (the previous entry's data does not survive). Other seasons are not touched.
    pub async fn season_match_set(
        &self,
        media_id: i64,
        season: i32,
        external_id: &str,
    ) -> Result<SeasonRefreshOutcome> {
        if !(0..=MAX_SEASONS).contains(&season) {
            return Err(NoirError::invalid("that is not a season number"));
        }
        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let row = self.load(media_id).await?;
        if !row.category.is_anime() || row.category.is_movie() {
            return Err(NoirError::invalid(
                "only anime seasons can be matched to an entry",
            ));
        }
        let st = self.settings();
        let entry = self
            .anilist_entry(external_id.trim().to_string(), &st, true)
            .await?;
        let info = seasons::season_from_entry(&entry, season, SeasonSource::Manual);
        let mut tx = self.db().begin().await?;
        let report = apply::apply_season(
            &mut tx,
            media_id,
            &SeasonRefresh {
                season: &info,
                source: "anilist",
                images: Provider::Anilist,
                episodes: &[],
                now: now_secs(),
            },
        )
        .await?;
        tx.commit().await?;
        info!(
            media = media_id,
            season,
            entry = external_id,
            "season matched by hand"
        );
        Ok(SeasonRefreshOutcome {
            season,
            updated: report.seasons_written > 0,
            episodes_written: 0,
        })
    }

    /// Takes a hand-made association back: the season is looked up automatically again (from what is
    /// cached, or from the provider when it can be reached) and shows the series' values until then.
    pub async fn season_match_clear(&self, media_id: i64, season: i32) -> Result<()> {
        {
            let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
            sqlx::query(
                "DELETE FROM seasons
                  WHERE media_item_id = ? AND season_number = ? AND source_type = 'manual'",
            )
            .bind(media_id)
            .bind(i64::from(season))
            .execute(self.db().pool())
            .await?;
        }
        let fields = RefreshFields {
            details: false,
            artwork: true,
            episodes: true,
        };
        if let Err(e) = self
            .refresh_scoped(media_id, fields, false, Scope::All)
            .await
        {
            debug!(
                media = media_id,
                season, "the season could not be looked up again just now: {e}"
            );
        }
        Ok(())
    }

    // ---- refreshing ----------------------------------------------------------------------------

    /// Re-fetches what the provider knows. Items without a settled match are
    /// matched instead. `force` bypasses the cache's freshness. A failure keeps
    /// every earlier value and queues the work for later.
    pub async fn refresh(
        &self,
        media_id: i64,
        fields: RefreshFields,
        force: bool,
    ) -> Result<RefreshOutcome> {
        self.refresh_scoped(media_id, fields, force, Scope::All)
            .await
    }

    /// Looks again, for the episodes the library already has a row for, at what the provider says
    /// about them (title, summary, picture). This is the background check for gaps (see
    /// [`Self::with_episode_gaps`]).
    ///
    /// Nothing else is touched. The title's own details keep their text and the date they were
    /// renewed, and no row is added for an episode the library does not have: an episode whose row
    /// does not exist yet is recognised as a *new* one when its file arrives, and a row made ahead
    /// of the file by a check nobody asked for would take that away.
    pub async fn refresh_known_episodes(&self, media_id: i64) -> Result<RefreshOutcome> {
        let fields = RefreshFields {
            details: false,
            artwork: true,
            episodes: true,
        };
        self.refresh_scoped(media_id, fields, true, Scope::KnownEpisodes)
            .await
    }

    /// What a provider's listing is allowed to write for the episodes it names.
    async fn keep_known_episodes(&self, media_id: i64, fetched: &mut Fetch) -> Result<()> {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT season_number, episode_number FROM episodes WHERE media_item_id = ?",
        )
        .bind(media_id)
        .fetch_all(self.db().pool())
        .await?;
        let known: HashSet<(i32, i32)> = rows
            .into_iter()
            .map(|(season, number)| (season as i32, number as i32))
            .collect();
        if let Some(bundle) = fetched.bundle.as_mut() {
            bundle
                .episodes
                .retain(|e| known.contains(&(e.season, e.number)));
            if let Some(filled) = bundle.filled.as_mut() {
                filled
                    .episodes
                    .retain(|e| known.contains(&(e.season, e.number)));
            }
            // a part of the listing says nothing about the episodes it leaves out
            bundle.complete = false;
        }
        Ok(())
    }

    async fn refresh_scoped(
        &self,
        media_id: i64,
        fields: RefreshFields,
        force: bool,
        scope: Scope,
    ) -> Result<RefreshOutcome> {
        if !fields.any() {
            return Ok(RefreshOutcome::default());
        }
        let row = self.load(media_id).await?;
        if !row.state().is_resolved() {
            let rematch = self.auto_match(media_id, false).await?;
            return Ok(RefreshOutcome {
                updated: rematch.is_matched(),
                rematch: Some(rematch),
                ..RefreshOutcome::default()
            });
        }

        let _guard = self.inner.items.lock(&format!("media:{media_id}")).await;
        let row = self.load(media_id).await?;
        let st = self.settings();
        let source = source_of(&row, &st);
        let Some(external_id) = row.external_metadata_id.clone() else {
            return Err(NoirError::other(
                "the item is matched but has no provider id",
            ));
        };
        let mut fetched = match self
            .fetch_full(
                &row,
                source,
                &external_id,
                &fields,
                &st,
                FetchMode {
                    force,
                    seasons: scope == Scope::All,
                },
            )
            .await
        {
            Ok(f) => f,
            Err(e) => {
                if is_unreachable(&e) || is_credential_problem(&e) {
                    self.enqueue_refresh(media_id, &fields).await?;
                }
                if !matches!(e, NoirError::Offline { .. }) {
                    self.set_error(media_id, None, &short_error(&e), false)
                        .await?;
                }
                return Err(e);
            }
        };
        if scope == Scope::KnownEpisodes {
            self.keep_known_episodes(media_id, &mut fetched).await?;
        }
        let fallback_used = fetched.fallback.is_some();
        let partial = fetched.partial;
        let state = row.state();
        let report = self.commit(&row, &fetched, state, fields).await?;
        if force && (fields.artwork || fields.episodes) {
            // asking for a refresh is also asking for the pictures that would not come to be
            // tried again, whatever the schedule of their own back-off says
            match self.inner.artwork.retry_failed_for_media(media_id).await {
                Ok(0) => {}
                Ok(pictures) => info!(
                    media = media_id,
                    pictures, "pictures that had failed are fetched again"
                ),
                Err(e) => warn!(media = media_id, error = %e, "could not reset failed pictures"),
            }
        }
        Ok(RefreshOutcome {
            updated: true,
            rematch: None,
            episodes_written: report.episodes_written,
            partial,
            fallback_used,
        })
    }

    /// Asks for a refresh to happen in the background: it runs as soon as the
    /// provider is reachable and survives restarts.
    pub async fn queue_refresh(&self, media_id: i64, fields: RefreshFields) -> Result<()> {
        if fields.any() {
            self.enqueue_refresh(media_id, &fields).await?;
        }
        Ok(())
    }

    async fn enqueue_refresh(&self, media_id: i64, fields: &RefreshFields) -> Result<()> {
        let existing: Option<(String,)> =
            sqlx::query_as("SELECT fields FROM refresh_queue WHERE media_item_id = ?")
                .bind(media_id)
                .fetch_optional(self.db().pool())
                .await?;
        let mut names: Vec<String> = existing
            .map(|(f,)| crate::util::parse_json_string_array(&f))
            .unwrap_or_default();
        for (flag, name) in [
            (fields.details, "details"),
            (fields.artwork, "artwork"),
            (fields.episodes, "episodes"),
        ] {
            if flag && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        sqlx::query(
            "INSERT INTO refresh_queue(media_item_id, fields, requested_at) VALUES (?, ?, ?)
             ON CONFLICT(media_item_id) DO UPDATE SET fields = excluded.fields",
        )
        .bind(media_id)
        .bind(crate::util::json_string_array(&names))
        .bind(now_secs())
        .execute(self.db().pool())
        .await?;
        Ok(())
    }

    /// Titles that gained episodes get the details of those episodes (titles,
    /// descriptions, stills) from the provider in the background, as soon as it can
    /// be reached. Returns how many were queued.
    pub async fn queue_episode_details(
        &self,
        media_ids: impl IntoIterator<Item = i64>,
    ) -> Result<u32> {
        let fields = RefreshFields {
            details: false,
            artwork: true,
            episodes: true,
        };
        let mut queued = 0;
        for id in media_ids {
            self.enqueue_refresh(id, &fields).await?;
            queued += 1;
        }
        Ok(queued)
    }

    /// Drops a queued refresh that is not worth retrying (it failed for a reason
    /// another attempt would not fix; the item shows the error and the user can ask again).
    pub async fn forget_queued_refresh(&self, media_id: i64) -> Result<()> {
        sqlx::query("DELETE FROM refresh_queue WHERE media_item_id = ?")
            .bind(media_id)
            .execute(self.db().pool())
            .await?;
        Ok(())
    }

    /// Settled titles whose provider data is older than the cache lifetime, the
    /// oldest first.
    pub async fn stale_for_refresh(&self, limit: u32) -> Result<Vec<i64>> {
        let ttl = Self::ttl(&self.settings()).as_secs() as i64;
        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT id FROM media_items
              WHERE metadata_state IN ('matched', 'manual') AND missing_on_disk = 0
                AND COALESCE(last_metadata_refresh, 0) <= ?1 - ?2
              ORDER BY COALESCE(last_metadata_refresh, 0), id
              LIMIT ?3",
        )
        .bind(now_secs())
        .bind(ttl)
        .bind(i64::from(limit))
        .fetch_all(self.db().pool())
        .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Settled series and anime with files on disk for episodes the provider has said nothing about
    /// (no title or no still), the one looked at longest ago first.
    ///
    /// Providers list episodes late and never say so: a show that airs weekly, a streaming site
    /// that has entered five episodes of twelve. Such a gap is looked at again - daily for the first
    /// [`GAP_YOUNG`] after the file appeared, then as often as stale data is renewed - whether or not
    /// the viewer switched the periodic refresh on, and costs one provider round per title.
    ///
    /// "Looked at" is the later of the last renewal of the title's details and the last time the
    /// provider was asked at all, so an answer that changes nothing (the provider has no stills for
    /// this show, ever) is not asked for again at once. A movie is never in the list: its one file
    /// is stored as a single unnamed "episode", and there is nothing for a provider to describe.
    pub async fn with_episode_gaps(&self, limit: u32) -> Result<Vec<i64>> {
        let now = now_secs();
        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT m.id
               FROM media_items m
               JOIN episodes e ON e.media_item_id = m.id
                              AND (e.title IS NULL OR e.still_cache_key IS NULL)
               JOIN file_entries f ON f.episode_id = e.id AND f.role = 'episode' AND f.status = 'present'
              WHERE m.metadata_state IN ('matched', 'manual') AND m.missing_on_disk = 0
                AND m.category IN ('series', 'anime')
              GROUP BY m.id
             HAVING MAX(COALESCE(m.last_metadata_refresh, 0), COALESCE(m.last_metadata_attempt, 0)) <=
                    ?1 - CASE WHEN MAX(f.first_seen_at) >= ?1 - ?2 THEN ?3 ELSE ?4 END
              ORDER BY MAX(COALESCE(m.last_metadata_refresh, 0), COALESCE(m.last_metadata_attempt, 0)), m.id
              LIMIT ?5",
        )
        .bind(now)
        .bind(GAP_YOUNG.as_secs() as i64)
        .bind(GAP_RECHECK.as_secs() as i64)
        .bind(Self::ttl(&self.settings()).as_secs() as i64)
        .bind(i64::from(limit))
        .fetch_all(self.db().pool())
        .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Refreshes that could not run earlier (offline, no credential), oldest first.
    pub async fn queued_refreshes(&self, limit: u32) -> Result<Vec<(i64, RefreshFields)>> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT media_item_id, fields FROM refresh_queue ORDER BY requested_at LIMIT ?",
        )
        .bind(i64::from(limit))
        .fetch_all(self.db().pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, fields)| {
                let names = crate::util::parse_json_string_array(&fields);
                let has = |n: &str| names.iter().any(|x| x == n);
                (
                    id,
                    RefreshFields {
                        details: has("details"),
                        artwork: has("artwork"),
                        episodes: has("episodes"),
                    },
                )
            })
            .collect())
    }

    pub async fn queued_refresh_count(&self) -> Result<u32> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM refresh_queue")
            .fetch_one(self.db().pool())
            .await?;
        Ok(n as u32)
    }

    // ---- what needs doing --------------------------------------------------------------------------

    /// Items whose automatic matching is due: never tried, retried after a backoff
    /// (1 min, 5 min, 30 min, 2 h, 6 h), failed ones after the same backoff, and
    /// unknown titles once a week (a database may learn about them later).
    pub async fn due_for_matching(&self, limit: u32) -> Result<Vec<i64>> {
        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT id FROM media_items
              WHERE missing_on_disk = 0 AND (
                    (metadata_state IN ('pending', 'error') AND (last_metadata_attempt IS NULL OR last_metadata_attempt <= ?1 -
                        CASE MIN(metadata_attempts, 5) WHEN 0 THEN 0 WHEN 1 THEN 60 WHEN 2 THEN 300
                                                       WHEN 3 THEN 1800 WHEN 4 THEN 7200 ELSE 21600 END))
                 OR (metadata_state = 'not_found' AND last_metadata_attempt IS NOT NULL AND last_metadata_attempt <= ?1 - 604800))
              ORDER BY created_at DESC, id
              LIMIT ?2",
        )
        .bind(now_secs())
        .bind(i64::from(limit))
        .fetch_all(self.db().pool())
        .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    pub async fn pending_count(&self) -> Result<u32> {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items WHERE metadata_state = 'pending' AND missing_on_disk = 0")
            .fetch_one(self.db().pool())
            .await?;
        Ok(n as u32)
    }

    /// After a credential was saved: items that waited for one are tried again.
    pub async fn requeue_needs_credentials(&self) -> Result<u32> {
        let res = sqlx::query(
            "UPDATE media_items SET metadata_state = 'pending', metadata_attempts = 0, last_metadata_attempt = NULL,
                    metadata_error = NULL WHERE metadata_state = 'needs_credentials'",
        )
        .execute(self.db().pool())
        .await?;
        Ok(res.rows_affected() as u32)
    }

    // ---- discover ---------------------------------------------------------------------------------------

    /// External trending titles. Never blocks the Home screen: whatever cannot be
    /// fetched is served from the cache (flagged `stale`) or left out.
    pub async fn discover(&self, force: bool) -> Result<DiscoverData> {
        let st = self.settings();
        let mut items: Vec<DiscoverItem> = Vec::new();
        let mut stale = false;
        let mut fetched_at: Option<i64> = None;
        let mut failures: Vec<String> = Vec::new();
        let mut attempted = 0;

        let mut note = |f: &Fetched<Vec<Candidate>>, kind: &str, items: &mut Vec<DiscoverItem>| {
            stale |= f.stale;
            fetched_at = Some(fetched_at.map_or(f.fetched_at, |t| t.min(f.fetched_at)));
            for c in f.value.iter().take(TRENDING_PER_SOURCE) {
                items.push(DiscoverItem {
                    provider: c.provider,
                    external_id: c.external_id.clone(),
                    title: c.title.clone(),
                    year: c.year,
                    overview: c.overview.clone(),
                    poster: None,
                    rating: c.rating,
                    kind: kind.to_string(),
                    in_library: false,
                });
            }
        };
        // keep the candidates' posters next to the items so they can be referenced below
        let mut posters: Vec<Option<super::models::ImageRef>> = Vec::new();

        if self.inner.tmdb.has_credential() {
            self.ensure_tmdb_ready().await;
            let opts = Self::tmdb_opts(&st);
            for (kind, label) in [(TmdbKind::Movie, "movie"), (TmdbKind::Tv, "series")] {
                attempted += 1;
                let key = format!("{}:{}:{}", kind.as_str(), opts.language, opts.include_adult);
                match self
                    .cached_or_stale(
                        Provider::Tmdb,
                        "trending",
                        &key,
                        TRENDING_TTL,
                        force,
                        || self.inner.tmdb.trending(kind, &opts),
                    )
                    .await
                {
                    Ok(f) => {
                        posters.extend(
                            f.value
                                .iter()
                                .take(TRENDING_PER_SOURCE)
                                .map(|c| c.poster.clone()),
                        );
                        note(&f, label, &mut items);
                    }
                    Err(e) => failures.push(short_error(&e)),
                }
            }
        }
        {
            attempted += 1;
            let opts = Self::anilist_opts(&st);
            let key = format!("{:?}:{}", opts.title_language, opts.include_adult);
            match self
                .cached_or_stale(
                    Provider::Anilist,
                    "trending",
                    &key,
                    TRENDING_TTL,
                    force,
                    || self.inner.anilist.trending(&opts),
                )
                .await
            {
                Ok(f) => {
                    posters.extend(
                        f.value
                            .iter()
                            .take(TRENDING_PER_SOURCE)
                            .map(|c| c.poster.clone()),
                    );
                    note(&f, "anime", &mut items);
                }
                Err(e) => failures.push(short_error(&e)),
            }
        }

        // posters (fetched on demand) and "already in the library"
        let mut conn = self.db().pool().acquire().await?;
        for (item, img) in items.iter_mut().zip(posters.iter()) {
            if let Some(img) = img {
                item.poster =
                    ArtworkCache::register(&mut conn, item.provider, ArtKind::Candidate, img)
                        .await
                        .ok();
            }
            let (n,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM media_items WHERE metadata_provider = ? AND external_metadata_id = ?",
            )
            .bind(item.provider.as_str())
            .bind(&item.external_id)
            .fetch_one(&mut *conn)
            .await?;
            item.in_library = n > 0;
        }

        let unavailable_reason = if items.is_empty() {
            Some(if failures.len() == attempted && attempted > 0 {
                "Trending titles need an internet connection.".to_string()
            } else if !self.inner.tmdb.has_credential() {
                "Add a TMDB key in Settings to see trending movies and series.".to_string()
            } else {
                "Nothing is trending right now.".to_string()
            })
        } else {
            None
        };
        Ok(DiscoverData {
            items,
            stale,
            fetched_at,
            unavailable_reason,
        })
    }

    // ---- artwork and caches ---------------------------------------------------------------------------------

    pub async fn prefetch_artwork(
        &self,
        limit: u32,
        cancel: &CancellationToken,
    ) -> Result<PrefetchReport> {
        let concurrency = usize::from(self.settings().performance.image_concurrency.max(1));
        self.inner
            .artwork
            .prefetch_pending(limit, concurrency, cancel)
            .await
    }

    pub async fn cache_stats(&self) -> Result<CacheStats> {
        let art = self.inner.artwork.stats().await?;
        let (entries, bytes) = self.inner.cache.stats().await?;
        Ok(CacheStats {
            artwork_files: art.files,
            artwork_bytes: art.bytes,
            artwork_failed: art.failed,
            artwork_failures: art
                .failures
                .into_iter()
                .map(|(kind, count)| ArtworkFailureCount { kind, count })
                .collect(),
            metadata_entries: entries,
            metadata_bytes: bytes,
        })
    }

    /// "Retry failed pictures": every picture that failed is tried again at the next opportunity.
    pub async fn retry_failed_artwork(&self) -> Result<u32> {
        self.inner.artwork.http().reset_offline();
        self.inner.artwork.reset_failed().await
    }

    /// The interface could not draw a picture: the cache is asked what it knows about it (and
    /// repairs it when the file is damaged). The answer is also written to the log.
    pub async fn artwork_report(&self, key: &str) -> Result<ArtworkReport> {
        let d = self.inner.artwork.diagnose(key).await?;
        Ok(ArtworkReport {
            verdict: d.verdict.to_string(),
            detail: d.detail,
        })
    }

    pub async fn clear_artwork_cache(&self) -> Result<crate::metadata::artwork::EvictReport> {
        self.inner.artwork.clear().await
    }

    /// Forgets cached provider responses. Items keep what was already applied;
    /// the next refresh simply asks the providers again.
    pub async fn clear_metadata_cache(&self) -> Result<u64> {
        self.inner.cache.clear().await
    }

    /// Start-up and periodic housekeeping.
    pub async fn maintenance(&self) -> Result<MaintenanceReport> {
        let (repaired, _stray) = self.inner.artwork.repair().await?;
        let purged = self
            .inner
            .artwork
            .purge_unreferenced(ARTWORK_PURGE_AGE_SECS)
            .await?;
        let max_bytes = u64::from(self.settings().performance.artwork_cache_max_mb) * 1024 * 1024;
        let evicted = self.inner.artwork.enforce_limit(max_bytes).await?;
        let metadata_purged = self
            .inner
            .cache
            .purge_older_than(METADATA_PURGE_AGE)
            .await?;
        if repaired + purged + evicted.files > 0 {
            warn!(
                repaired,
                purged,
                evicted = evicted.files,
                "artwork cache maintenance"
            );
        }
        Ok(MaintenanceReport {
            artwork_repaired: repaired,
            artwork_purged: purged,
            artwork_evicted: evicted.files,
            metadata_purged,
        })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
