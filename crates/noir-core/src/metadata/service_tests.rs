//! Tests of the metadata service. TMDB and AniList are played by a local mock
//! server, so nothing here touches the internet - which also means that the
//! providers' *real* wire behaviour is only as good as the recorded shapes in
//! these fixtures (see the client tests and docs/KNOWN-LIMITATIONS.md).

use std::sync::atomic::AtomicU8;

use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::database::counters;

const KEY: &str = "0123456789abcdef0123456789abcdef";
const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n................................................................";

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Matches a request whose body contains `0` (the GraphQL query text).
struct BodyContains(&'static str);

impl Match for BodyContains {
    fn matches(&self, request: &Request) -> bool {
        String::from_utf8_lossy(&request.body).contains(self.0)
    }
}

fn fast(mut cfg: HttpConfig) -> HttpConfig {
    cfg.requests_per_second = 0.0;
    cfg.base_backoff = Duration::from_millis(1);
    cfg.max_backoff = Duration::from_millis(4);
    cfg.max_retry_after = Duration::from_secs(1);
    cfg.timeout = Duration::from_secs(5);
    cfg.connect_timeout = Duration::from_secs(2);
    cfg
}

/// Endpoints on a port nothing listens on: connections are refused at once.
fn dead_endpoints() -> ProviderEndpoints {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    ProviderEndpoints {
        tmdb_api: format!("http://127.0.0.1:{port}/3"),
        tmdb_image_base: None,
        anilist_api: format!("http://127.0.0.1:{port}/graphql"),
    }
}

struct Harness {
    svc: MetadataService,
    db: Db,
    server: MockServer,
    settings: Arc<SettingsStore>,
    secrets: Arc<SecretsStore>,
    /// Later mocks that must win over earlier ones get a smaller number.
    priority: AtomicU8,
    _dir: tempfile::TempDir,
}

impl Harness {
    async fn new() -> Self {
        Self::build(true, None).await
    }

    async fn without_credential() -> Self {
        Self::build(false, None).await
    }

    async fn unreachable() -> Self {
        Self::build(true, Some(dead_endpoints())).await
    }

    async fn build(credential: bool, endpoints: Option<ProviderEndpoints>) -> Self {
        let server = MockServer::start().await;
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(SettingsStore::load(&db).await.unwrap());
        let secrets = Arc::new(SecretsStore::load(dir.path().join("secrets.json")));
        // the developer's own environment must never leak into a test
        secrets.set_env_override(Some(None));
        if credential {
            secrets.set_tmdb_credential(Some(KEY.to_string())).unwrap();
        }
        let endpoints = endpoints.unwrap_or_else(|| ProviderEndpoints {
            tmdb_api: server.uri(),
            tmdb_image_base: Some(format!("{}/img", server.uri())),
            anilist_api: format!("{}/graphql", server.uri()),
        });
        let svc = MetadataService::new(MetadataDeps {
            db: db.clone(),
            settings: settings.clone(),
            secrets: secrets.clone(),
            artwork_dir: dir.path().join("art"),
            endpoints,
            http: HttpTuning {
                tmdb: fast(HttpConfig::tmdb()),
                anilist: fast(HttpConfig::anilist()),
                images: fast(HttpConfig::images(2)),
            },
        })
        .unwrap();
        sqlx::query("INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)")
            .execute(db.pool())
            .await
            .unwrap();
        Mock::given(method("GET"))
            .and(path("/configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"images": {
                "base_url": "http://image.tmdb.org/t/p/", "secure_base_url": "https://img.example/t/p/",
                "poster_sizes": ["w185", "w500", "original"], "backdrop_sizes": ["w780", "w1280", "original"],
                "still_sizes": ["w185", "w300", "original"]
            }})))
            .mount(&server)
            .await;
        Self {
            svc,
            db,
            server,
            settings,
            secrets,
            priority: AtomicU8::new(5),
            _dir: dir,
        }
    }

    // ---- database helpers ---------------------------------------------------

    async fn media(&self, folder_title: &str, year: Option<i64>, category: Category) -> i64 {
        let now = now_secs();
        let folder_name = format!("{folder_title},{}", category.as_str());
        sqlx::query(
            "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, folder_year, title, normalized_title, created_at, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?4, ?6, ?7, ?7)",
        )
        .bind(format!("/lib/{folder_name}"))
        .bind(&folder_name)
        .bind(category.as_str())
        .bind(folder_title)
        .bind(year)
        .bind(crate::util::normalize_title(folder_title))
        .bind(now)
        .execute(self.db.pool())
        .await
        .unwrap()
        .last_insert_rowid()
    }

    /// A local episode with a present file; optionally watched.
    async fn episode(&self, media: i64, season: i64, number: i64, watched: bool) -> i64 {
        let id = sqlx::query(
            "INSERT INTO episodes(media_item_id, season_number, episode_number, created_at, updated_at) VALUES (?, ?, ?, 1, 1)",
        )
        .bind(media)
        .bind(season)
        .bind(number)
        .execute(self.db.pool())
        .await
        .unwrap()
        .last_insert_rowid();
        sqlx::query(
            "INSERT INTO file_entries(media_item_id, path, rel_path, file_name, size, mtime_ms, episode_id, parsed_season, parsed_episode, first_seen_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?3, 100, 1, ?4, ?5, ?6, 1, 1)",
        )
        .bind(media)
        .bind(format!("/lib/{media}/S{season:02}E{number:02}.mkv"))
        .bind(format!("S{season:02}E{number:02}.mkv"))
        .bind(id)
        .bind(season)
        .bind(number)
        .execute(self.db.pool())
        .await
        .unwrap();
        if watched {
            sqlx::query(
                "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, updated_at) VALUES (?, ?, 100, 1, 1)",
            )
            .bind(id)
            .bind(media)
            .execute(self.db.pool())
            .await
            .unwrap();
        }
        let mut conn = self.db.pool().acquire().await.unwrap();
        counters::recompute_media(&mut conn, media).await.unwrap();
        id
    }

    async fn row(&self, id: i64) -> MediaRow {
        media::get(self.db.pool(), id).await.unwrap().unwrap()
    }

    /// `(season, episode, title, metadata_source)` of every episode row.
    async fn episodes(&self, media: i64) -> Vec<(i64, i64, Option<String>, Option<String>)> {
        sqlx::query_as(
            "SELECT season_number, episode_number, title, metadata_source FROM episodes WHERE media_item_id = ? ORDER BY 1, 2",
        )
        .bind(media)
        .fetch_all(self.db.pool())
        .await
        .unwrap()
    }

    async fn set_matched(&self, id: i64, provider: Provider, external_id: &str) {
        sqlx::query("UPDATE media_items SET metadata_state = 'matched', metadata_provider = ?, external_metadata_id = ? WHERE id = ?")
            .bind(provider.as_str())
            .bind(external_id)
            .bind(id)
            .execute(self.db.pool())
            .await
            .unwrap();
    }

    async fn set_attempts(&self, id: i64, state: &str, attempts: i64, last_attempt: Option<i64>) {
        sqlx::query("UPDATE media_items SET metadata_state = ?, metadata_attempts = ?, last_metadata_attempt = ? WHERE id = ?")
            .bind(state)
            .bind(attempts)
            .bind(last_attempt)
            .bind(id)
            .execute(self.db.pool())
            .await
            .unwrap();
    }

    async fn watched_flags(&self, media: i64) -> Vec<(i64, bool)> {
        sqlx::query_as(
            "SELECT e.episode_number, wp.watched FROM watch_progress wp JOIN episodes e ON e.id = wp.episode_id
              WHERE wp.media_item_id = ? ORDER BY 1",
        )
        .bind(media)
        .fetch_all(self.db.pool())
        .await
        .unwrap()
    }

    // ---- what the providers were asked ----------------------------------------------

    async fn requests(&self, p: &str) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.url.path() == p)
            .collect()
    }

    async fn paths(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.url.path().to_string())
            .collect()
    }

    /// Requests that were not about TMDB's image configuration.
    async fn provider_requests(&self) -> Vec<String> {
        self.paths()
            .await
            .into_iter()
            .filter(|p| p != "/configuration")
            .collect()
    }

    // ---- mocks -------------------------------------------------------------------------

    fn next_priority(&self) -> u8 {
        let current = self.priority.load(Ordering::Relaxed);
        let next = current.saturating_sub(1).max(1);
        self.priority.store(next, Ordering::Relaxed);
        next
    }

    async fn get(&self, p: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    /// Replaces whatever was mocked for `p` before.
    async fn replace_get(&self, p: &str, status: u16, body: Value) {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .with_priority(self.next_priority())
            .mount(&self.server)
            .await;
    }

    async fn image(&self, p: &str) {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(PNG)
                    .insert_header("content-type", "image/png"),
            )
            .mount(&self.server)
            .await;
    }

    async fn anilist_search(&self, results: Vec<Value>) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(BodyContains("SEARCH_MATCH"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": {"Page": {"media": results}}})),
            )
            .mount(&self.server)
            .await;
    }

    async fn anilist_details(&self, id: i64, media: Value) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(BodyContains("streamingEpisodes"))
            .and(body_partial_json(json!({"variables": {"id": id}})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": media}})),
            )
            .mount(&self.server)
            .await;
    }

    async fn anilist_trending(&self, status: u16, results: Vec<Value>) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(BodyContains("TRENDING_DESC"))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_json(json!({"data": {"Page": {"media": results}}})),
            )
            .with_priority(self.next_priority())
            .mount(&self.server)
            .await;
    }
}

// ---- fixtures ------------------------------------------------------------------------------

fn movie_result(id: i64, title: &str, date: &str) -> Value {
    json!({"id": id, "title": title, "original_title": title, "overview": format!("About {title}."),
           "release_date": date, "poster_path": format!("/p{id}.jpg"), "vote_average": 8.0, "vote_count": 1000,
           "popularity": 50.0, "adult": false})
}

fn tv_result(id: i64, name: &str, date: &str) -> Value {
    json!({"id": id, "name": name, "original_name": name, "overview": format!("About {name}."),
           "first_air_date": date, "poster_path": format!("/p{id}.jpg"), "vote_average": 8.0, "vote_count": 1000,
           "popularity": 50.0, "adult": false})
}

fn movie_details(id: i64, title: &str, date: &str) -> Value {
    json!({"id": id, "title": title, "original_title": title, "overview": format!("The story of {title}."),
           "tagline": "A tagline.", "status": "Released", "release_date": date, "runtime": 136,
           "genres": [{"id": 28, "name": "Action"}], "vote_average": 8.2, "vote_count": 25000, "popularity": 55.5,
           "poster_path": format!("/p{id}.jpg"), "backdrop_path": format!("/b{id}.jpg"),
           "production_companies": [{"id": 1, "name": "A Studio"}], "external_ids": {"imdb_id": "tt0000001"}})
}

fn tv_details(id: i64, name: &str, date: &str, seasons: &[(i32, u32)]) -> Value {
    let total: u32 = seasons.iter().map(|(_, c)| *c).sum();
    json!({"id": id, "name": name, "original_name": name, "overview": format!("The story of {name}."),
           "first_air_date": date, "status": "Ended", "number_of_seasons": seasons.len(), "number_of_episodes": total,
           "genres": [{"id": 18, "name": "Drama"}], "networks": [{"id": 30, "name": "A Network"}],
           "vote_average": 8.3, "vote_count": 10000, "popularity": 71.2,
           "poster_path": format!("/p{id}.jpg"), "backdrop_path": format!("/b{id}.jpg"),
           "seasons": seasons.iter().map(|(n, c)| json!({
               "id": 1000 + n, "season_number": n, "name": format!("Season {n}"), "episode_count": c,
               "air_date": date, "poster_path": format!("/s{id}-{n}.jpg")})).collect::<Vec<_>>(),
           "external_ids": {"imdb_id": "tt4158110"}})
}

fn season_body(n: i32, titles: &[String]) -> Value {
    json!({"id": 5000 + n, "season_number": n, "name": format!("Season {n}"), "air_date": "2015-05-27",
           "episodes": titles.iter().enumerate().map(|(i, t)| json!({
               "episode_number": i + 1, "season_number": n, "name": t, "overview": format!("About {t}"),
               "air_date": "2015-05-27", "runtime": 45, "still_path": format!("/e{n}-{}.jpg", i + 1)})).collect::<Vec<_>>()})
}

fn names(prefix: &str, count: usize) -> Vec<String> {
    (1..=count).map(|n| format!("{prefix} {n}")).collect()
}

fn anilist_media(
    id: i64,
    english: &str,
    romaji: &str,
    year: i32,
    episodes: Option<u32>,
    format: &str,
) -> Value {
    json!({
        "id": id, "idMal": id, "type": "ANIME", "format": format, "status": "FINISHED",
        "title": {"romaji": romaji, "english": english, "native": null},
        "synonyms": [], "description": format!("About {english}."), "episodes": episodes, "duration": 24,
        "season": "SPRING", "seasonYear": year, "startDate": {"year": year},
        "averageScore": 84, "meanScore": 83, "popularity": 1000, "genres": ["Action"], "isAdult": false,
        "coverImage": {"extraLarge": format!("https://s4.anilist.co/file/xl{id}.jpg"),
                       "large": format!("https://s4.anilist.co/file/l{id}.jpg"),
                       "medium": format!("https://s4.anilist.co/file/m{id}.jpg")},
        "bannerImage": format!("https://s4.anilist.co/file/banner{id}.jpg")
    })
}

fn aot(streaming: Option<Value>) -> Value {
    let mut m = anilist_media(
        16498,
        "Attack on Titan",
        "Shingeki no Kyojin",
        2013,
        Some(25),
        "TV",
    );
    if let Some(s) = streaming {
        m["streamingEpisodes"] = s;
    }
    m
}

fn matched_tmdb_id(out: &MatchOutcome) -> Option<&str> {
    match out {
        MatchOutcome::Matched {
            provider: Provider::Tmdb,
            external_id,
            ..
        } => Some(external_id.as_str()),
        _ => None,
    }
}

/// A TMDB movie that matches "The Matrix" (1999) with two look-alikes.
async fn mount_matrix(h: &Harness) {
    h.get(
        "/search/movie",
        json!({"results": [
            movie_result(604, "The Matrix Reloaded", "2003-05-15"),
            movie_result(603, "The Matrix", "1999-03-30"),
            movie_result(605, "The Matrix Revolutions", "2003-11-05")]}),
    )
    .await;
    h.get("/movie/603", movie_details(603, "The Matrix", "1999-03-30"))
        .await;
}

/// "Mr Robot": 3 + 2 episodes on TMDB.
async fn mount_mr_robot(h: &Harness) {
    h.get(
        "/search/tv",
        json!({"results": [tv_result(62560, "Mr. Robot", "2015-05-27")]}),
    )
    .await;
    h.get(
        "/tv/62560",
        tv_details(62560, "Mr. Robot", "2015-05-27", &[(1, 3), (2, 2)]),
    )
    .await;
    h.get(
        "/tv/62560/season/1",
        season_body(
            1,
            &[
                "Hello Friend".into(),
                "Ones and Zer0es".into(),
                "D3bug".into(),
            ],
        ),
    )
    .await;
    h.get(
        "/tv/62560/season/2",
        season_body(2, &["Unm4sk Part 1".into(), "Unm4sk Part 2".into()]),
    )
    .await;
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

#[test]
fn titles_are_simplified_into_a_calmer_second_spelling() {
    for (raw, simple) in [
        ("Attack on Titan Season 2", "Attack on Titan"),
        ("Attack on Titan: The Final Season", "Attack on Titan"),
        ("My Hero Academia 2nd Season", "My Hero Academia"),
        ("Mob Psycho 100 Season 3", "Mob Psycho 100"),
        ("Dr. Stone S2", "Dr. Stone"),
        ("Show Name [1080p] (2013)", "Show Name"),
        (
            "Kono Subarashii Sekai ni Shukufuku wo! - Legend of Crimson",
            "Kono Subarashii Sekai ni Shukufuku wo!",
        ),
        // nothing to simplify
        ("Re:Zero", "Re:Zero"),
        ("86", "86"),
        ("Steins;Gate 0", "Steins;Gate 0"),
        ("The Matrix", "The Matrix"),
        // a subtitle split that would leave next to nothing is not made
        ("A - B", "A - B"),
    ] {
        assert_eq!(simplify_title(raw), simple, "{raw}");
    }
}

#[test]
fn search_spellings_are_few_distinct_and_ordered_from_exact_to_loose() {
    assert_eq!(
        query_variants("Attack on Titan Season 2", Some(2017), true),
        vec![
            ("Attack on Titan Season 2".to_string(), Some(2017)),
            ("Attack on Titan Season 2".to_string(), None),
            ("Attack on Titan".to_string(), None),
        ]
    );
    // AniList is not searched by year
    assert_eq!(
        query_variants("Attack on Titan Season 2", Some(2017), false),
        vec![
            ("Attack on Titan Season 2".to_string(), None),
            ("Attack on Titan".to_string(), None)
        ]
    );
    // a title that is already calm is not repeated
    assert_eq!(
        query_variants("Inception", Some(2010), true),
        vec![
            ("Inception".to_string(), Some(2010)),
            ("Inception".to_string(), None)
        ]
    );
    assert_eq!(
        query_variants("Inception", None, true),
        vec![("Inception".to_string(), None)]
    );
}

#[test]
fn outcomes_serialise_for_the_frontend() {
    let matched = MatchOutcome::Matched {
        provider: Provider::Tmdb,
        external_id: "603".into(),
        title: "The Matrix".into(),
        score: 0.97,
    };
    let v = serde_json::to_value(&matched).unwrap();
    assert_eq!(v["outcome"], "matched");
    assert_eq!(
        (
            v["provider"].as_str(),
            v["externalId"].as_str(),
            v["title"].as_str()
        ),
        (Some("tmdb"), Some("603"), Some("The Matrix"))
    );
    assert_eq!(
        serde_json::to_value(MatchOutcome::NotFound).unwrap(),
        json!({"outcome": "notFound"})
    );
    assert_eq!(
        serde_json::to_value(MatchOutcome::NeedsCredentials).unwrap(),
        json!({"outcome": "needsCredentials"})
    );
    assert_eq!(
        serde_json::to_value(MatchOutcome::Ambiguous { candidates: 3 }).unwrap(),
        json!({"outcome": "ambiguous", "candidates": 3})
    );
    assert!(matched.is_matched() && !MatchOutcome::Offline.is_matched());
}

// ---------------------------------------------------------------------------
// Automatic matching
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_movie_is_matched_by_title_and_year_and_its_details_are_applied() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert_eq!(matched_tmdb_id(&out), Some("603"), "{out:?}");

    let row = h.row(id).await;
    assert_eq!(row.state(), MetadataState::Matched);
    assert_eq!(
        (
            row.metadata_provider.as_deref(),
            row.external_metadata_id.as_deref()
        ),
        (Some("tmdb"), Some("603"))
    );
    assert_eq!(
        (
            row.title.as_str(),
            row.release_year,
            row.rating,
            row.runtime_minutes
        ),
        ("The Matrix", Some(1999), Some(8.2), Some(136))
    );
    assert_eq!(row.description.as_deref(), Some("The story of The Matrix."));
    assert!(row.poster_cache_key.is_some() && row.backdrop_cache_key.is_some());
    assert_eq!(row.metadata_attempts, 0);
    assert!(row.metadata_error.is_none());

    // the best spelling (with the year) was enough: one search, filtered by year
    let searches = h.requests("/search/movie").await;
    assert_eq!(searches.len(), 1);
    assert!(searches[0]
        .url
        .query_pairs()
        .any(|(k, v)| k == "year" && v == "1999"));
    // the credential travels as a query parameter only to TMDB's API, never to image hosts
    assert!(h.requests("/movie/603").await.len() == 1);
}

#[tokio::test]
async fn a_series_is_matched_and_provider_episodes_stay_apart_from_local_ones() {
    let h = Harness::new().await;
    mount_mr_robot(&h).await;
    let id = h.media("Mr Robot", Some(2015), Category::Series).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert_eq!(matched_tmdb_id(&out), Some("62560"), "{out:?}");

    let row = h.row(id).await;
    // the provider says 5 episodes exist; locally there are 2, one of them watched
    assert_eq!(row.metadata_episode_count, Some(5));
    assert_eq!((row.local_episode_count, row.watched_local_count), (2, 1));
    assert_eq!(row.season_count, Some(2));

    let eps = h.episodes(id).await;
    let view: Vec<_> = eps
        .iter()
        .map(|(s, e, t, src)| (*s, *e, t.as_deref(), src.as_deref()))
        .collect();
    assert_eq!(
        view,
        vec![
            (1, 1, Some("Hello Friend"), Some("tmdb")),
            (1, 2, Some("Ones and Zer0es"), Some("tmdb")),
            (1, 3, Some("D3bug"), Some("tmdb")),
            (2, 1, Some("Unm4sk Part 1"), Some("tmdb")),
            (2, 2, Some("Unm4sk Part 2"), Some("tmdb")),
        ]
    );
    assert_eq!(
        h.watched_flags(id).await,
        vec![(1, true)],
        "watch history is untouched"
    );
    let seasons: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM seasons WHERE media_item_id = ?")
        .bind(id)
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(seasons.0, 2);
}

#[tokio::test]
async fn identical_titles_are_never_guessed_the_user_chooses() {
    let h = Harness::new().await;
    h.get(
        "/search/movie",
        json!({"results": [movie_result(841, "Dune", "1984-12-14"), movie_result(438631, "Dune", "2021-09-15")]}),
    )
    .await;
    h.get("/movie/438631", movie_details(438631, "Dune", "2021-09-15"))
        .await;
    let id = h.media("Dune", None, Category::Movie).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert_eq!(out, MatchOutcome::Ambiguous { candidates: 2 });

    let row = h.row(id).await;
    assert_eq!(row.state(), MetadataState::Ambiguous);
    assert_eq!(
        (
            row.title.as_str(),
            row.external_metadata_id.clone(),
            row.poster_cache_key.clone()
        ),
        ("Dune", None, None)
    );
    let parked = row.extra().candidates;
    assert_eq!(parked.len(), 2);
    assert!(
        parked.iter().all(|c| c
            .poster
            .as_deref()
            .is_some_and(crate::metadata::artwork::is_valid_key)),
        "posters are cache keys, never URLs"
    );
    assert!(parked
        .iter()
        .all(|c| c.year.is_some() && c.overview.is_some()));
    // nothing was fetched for either of them
    assert!(
        h.requests("/movie/841").await.is_empty() && h.requests("/movie/438631").await.is_empty()
    );

    // the manual search offers the same two, with their posters
    let manual = h.svc.candidates(id, None, None).await.unwrap();
    assert_eq!(
        (manual.provider, manual.offline, manual.needs_credentials),
        (Provider::Tmdb, false, false)
    );
    assert_eq!(
        manual
            .candidates
            .iter()
            .map(|c| c.external_id.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        ["438631", "841"].into()
    );
    assert!(manual
        .candidates
        .iter()
        .all(|c| c.poster.is_some() && c.score > 0.0));

    // the choice is persisted and final
    let summary = h.svc.set_match(id, Provider::Tmdb, "438631").await.unwrap();
    assert_eq!(
        (summary.external_id.as_str(), summary.year),
        ("438631", Some(2021))
    );
    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.external_metadata_id.as_deref()),
        (MetadataState::Manual, Some("438631"))
    );
}

#[tokio::test]
async fn unknown_titles_are_not_found_and_tried_again_only_after_a_week() {
    let h = Harness::new().await;
    h.get("/search/movie", json!({"results": []})).await;
    let id = h
        .media("A Film Nobody Made", Some(2020), Category::Movie)
        .await;

    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::NotFound
    );
    assert_eq!(h.row(id).await.state(), MetadataState::NotFound);
    // exact spelling with the year, then without it - and nothing else to try
    assert_eq!(h.requests("/search/movie").await.len(), 2);
    assert!(h.svc.due_for_matching(10).await.unwrap().is_empty());
    h.set_attempts(id, "not_found", 0, Some(now_secs() - 8 * 86_400))
        .await;
    assert_eq!(h.svc.due_for_matching(10).await.unwrap(), vec![id]);
}

#[tokio::test]
async fn a_missing_credential_is_reported_without_a_single_request_and_resumes_when_added() {
    let h = Harness::without_credential().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert!(!h.svc.credential_status().configured);

    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::NeedsCredentials
    );
    let row = h.row(id).await;
    assert_eq!(row.state(), MetadataState::NeedsCredentials);
    assert!(row.metadata_error.is_some());
    assert!(
        h.paths().await.is_empty(),
        "no request without a credential"
    );
    assert!(
        h.svc.due_for_matching(10).await.unwrap().is_empty(),
        "waiting for a key is not retried in a loop"
    );

    // the user adds a key in Settings
    h.secrets
        .set_tmdb_credential(Some(KEY.to_string()))
        .unwrap();
    assert!(h.svc.credential_status().configured);
    assert_eq!(h.svc.requeue_needs_credentials().await.unwrap(), 1);
    assert_eq!(h.row(id).await.state(), MetadataState::Pending);
    assert_eq!(h.svc.due_for_matching(10).await.unwrap(), vec![id]);
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
}

#[tokio::test]
async fn a_rejected_credential_is_not_a_property_of_the_item() {
    let h = Harness::new().await;
    h.replace_get(
        "/search/movie",
        401,
        json!({"status_code": 7, "status_message": "Invalid API key"}),
    )
    .await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::NeedsCredentials
    );
    let row = h.row(id).await;
    assert_eq!(row.state(), MetadataState::NeedsCredentials);
    assert!(
        !row.metadata_error.unwrap_or_default().contains(KEY),
        "the key never reaches stored errors"
    );
}

#[tokio::test]
async fn anime_is_matched_through_anilist_without_any_tmdb_credential() {
    let h = Harness::without_credential().await;
    h.anilist_search(vec![aot(None)]).await;
    h.anilist_details(
        16498,
        aot(Some(json!([
            {"title": "Episode 1 - To You, in 2000 Years", "thumbnail": "https://t.example/1.jpg"},
            {"title": "Episode 2 - That Day", "thumbnail": null}
        ]))),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, false).await;
    h.episode(id, 1, 2, false).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(
        matches!(&out, MatchOutcome::Matched { provider: Provider::Anilist, external_id, .. } if external_id == "16498"),
        "{out:?}"
    );
    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.title.as_str(), row.metadata_episode_count),
        (MetadataState::Matched, "Attack on Titan", Some(25))
    );
    assert_eq!(
        row.local_episode_count, 2,
        "AniList's 25 does not change what is on disk"
    );
    let eps = h.episodes(id).await;
    let view: Vec<_> = eps
        .iter()
        .map(|(s, e, t, src)| (*s, *e, t.as_deref(), src.as_deref()))
        .collect();
    assert_eq!(
        view,
        vec![
            (1, 1, Some("To You, in 2000 Years"), Some("anilist")),
            (1, 2, Some("That Day"), Some("anilist")),
        ],
        "only episodes AniList really listed are written - no invented 25 rows"
    );
    assert!(
        h.provider_requests().await.iter().all(|p| p == "/graphql"),
        "TMDB was not contacted"
    );
}

#[tokio::test]
async fn an_anime_movie_is_matched_on_anilist_without_episode_data() {
    let h = Harness::without_credential().await;
    let movie = anilist_media(
        21519,
        "Your Name.",
        "Kimi no Na wa.",
        2016,
        Some(1),
        "MOVIE",
    );
    h.anilist_search(vec![movie.clone()]).await;
    h.anilist_details(21519, movie).await;
    let id = h.media("Your Name", Some(2016), Category::AnimeMovie).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(out.is_matched(), "{out:?}");
    let row = h.row(id).await;
    assert_eq!(
        (row.title.as_str(), row.release_year),
        ("Your Name.", Some(2016))
    );
    assert!(h.episodes(id).await.is_empty());
}

#[tokio::test]
async fn a_provider_error_is_recorded_and_retried_with_a_growing_delay() {
    let h = Harness::new().await;
    h.replace_get("/search/movie", 503, json!({})).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(matches!(out, MatchOutcome::Failed { .. }), "{out:?}");
    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.metadata_attempts),
        (MetadataState::Error, 1)
    );
    assert!(row.metadata_error.is_some());
    assert!(
        h.svc.due_for_matching(10).await.unwrap().is_empty(),
        "the first retry waits a minute"
    );

    h.set_attempts(id, "error", 1, Some(now_secs() - 61)).await;
    assert_eq!(h.svc.due_for_matching(10).await.unwrap(), vec![id]);
}

#[tokio::test]
async fn an_unreachable_provider_changes_nothing_and_a_refresh_is_remembered() {
    let h = Harness::unreachable().await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert_eq!(
        h.svc.connectivity().online,
        None,
        "nothing has been tried yet"
    );

    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::Offline
    );
    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.metadata_attempts, row.title.as_str()),
        (MetadataState::Pending, 0, "The Matrix")
    );
    let status = h.svc.connectivity();
    assert_eq!(status.online, Some(false));
    assert_eq!(status.providers[0].provider, Provider::Tmdb);
    assert_eq!(status.providers[0].reachability, "offline");
    assert!(status.providers[0].last_error.is_some());
    // while the provider is known to be down, nothing is attempted
    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::Offline
    );

    // an item that is already matched keeps its data; the refresh waits
    h.set_matched(id, Provider::Tmdb, "603").await;
    let details = RefreshFields {
        details: true,
        ..RefreshFields::default()
    };
    let err = h.svc.refresh(id, details, true).await.unwrap_err();
    assert!(matches!(err, NoirError::Offline { .. }), "{err:?}");
    assert_eq!(h.row(id).await.state(), MetadataState::Matched);
    assert_eq!(h.svc.queued_refresh_count().await.unwrap(), 1);
    assert_eq!(
        h.svc.queued_refreshes(10).await.unwrap(),
        vec![(id, details)]
    );

    // asking for more merges into the same entry
    let artwork = RefreshFields {
        artwork: true,
        ..RefreshFields::default()
    };
    h.svc.refresh(id, artwork, true).await.unwrap_err();
    assert_eq!(
        h.svc.queued_refreshes(10).await.unwrap(),
        vec![(
            id,
            RefreshFields {
                details: true,
                artwork: true,
                episodes: false
            }
        )]
    );

    // the listing is empty offline, and "Retry connection" re-arms the providers
    h.svc.reset_connectivity();
}

#[tokio::test]
async fn candidates_explain_why_there_are_none() {
    // no credential
    let h = Harness::without_credential().await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    let r = h.svc.candidates(id, None, None).await.unwrap();
    assert!(r.needs_credentials && r.candidates.is_empty() && r.message.is_some());
    assert!(h.paths().await.is_empty());

    // offline
    let h = Harness::unreachable().await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    let r = h.svc.candidates(id, None, None).await.unwrap();
    assert!(r.offline && r.candidates.is_empty() && !r.needs_credentials);

    // AniList only knows anime
    let h = Harness::new().await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    let err = h
        .svc
        .candidates(id, None, Some(Provider::Anilist))
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::InvalidInput(_)), "{err:?}");

    // nothing matched the typed words
    h.get("/search/movie", json!({"results": []})).await;
    let r = h
        .svc
        .candidates(id, Some("zzzz".into()), None)
        .await
        .unwrap();
    assert_eq!((r.query.as_str(), r.candidates.len()), ("zzzz", 0));
    assert_eq!(r.message.as_deref(), Some("Nothing matched that search."));
}

#[tokio::test]
async fn a_typed_search_ignores_the_folder_year_and_always_asks_the_provider() {
    let h = Harness::new().await;
    h.get(
        "/search/movie",
        json!({"results": [movie_result(603, "The Matrix", "1999-03-30")]}),
    )
    .await;
    let id = h
        .media("Some Folder Name", Some(1999), Category::Movie)
        .await;

    for _ in 0..2 {
        let r = h
            .svc
            .candidates(id, Some("the matrix".into()), None)
            .await
            .unwrap();
        assert_eq!(r.candidates.len(), 1);
        assert_eq!(r.candidates[0].format.as_deref(), Some("Movie"));
    }
    let searches = h.requests("/search/movie").await;
    assert_eq!(
        searches.len(),
        2,
        "typed searches are never answered from the cache"
    );
    assert!(searches
        .iter()
        .all(|r| !r.url.query_pairs().any(|(k, _)| k == "year")));

    // the automatic spelling (folder name + year) is cached after the first look
    for _ in 0..2 {
        h.svc.candidates(id, None, None).await.unwrap();
    }
    assert_eq!(h.requests("/search/movie").await.len(), 3);
}

#[tokio::test]
async fn candidates_can_be_searched_on_either_provider_for_anime() {
    let h = Harness::new().await;
    h.anilist_search(vec![aot(None)]).await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07")]}),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;

    let ani = h.svc.candidates(id, None, None).await.unwrap();
    assert_eq!(
        (
            ani.provider,
            ani.candidates[0].external_id.as_str(),
            ani.candidates[0].format.as_deref()
        ),
        (Provider::Anilist, "16498", Some("TV"))
    );
    let tmdb = h
        .svc
        .candidates(id, None, Some(Provider::Tmdb))
        .await
        .unwrap();
    assert_eq!(
        (tmdb.provider, tmdb.candidates[0].external_id.as_str()),
        (Provider::Tmdb, "1429")
    );
}

// ---------------------------------------------------------------------------
// Manual choices
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_manual_choice_wins_over_automatic_matching_and_keeps_the_users_history() {
    let h = Harness::new().await;
    h.anilist_search(vec![aot(None)]).await;
    h.anilist_details(
        16498,
        aot(Some(
            json!([{"title": "Episode 1 - From AniList", "thumbnail": null}]),
        )),
    )
    .await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 2)]),
    )
    .await;
    h.get(
        "/tv/1429/season/1",
        season_body(1, &["From TMDB One".into(), "From TMDB Two".into()]),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;

    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let anilist_poster = h.row(id).await.poster_cache_key;
    assert_eq!(h.episodes(id).await[0].3.as_deref(), Some("anilist"));

    // the user prefers TMDB for this show
    let summary = h.svc.set_match(id, Provider::Tmdb, "1429").await.unwrap();
    assert_eq!(
        (
            summary.provider,
            summary.external_id.as_str(),
            summary.fallback_used
        ),
        (Provider::Tmdb, "1429", false)
    );
    let row = h.row(id).await;
    assert_eq!(
        (
            row.state(),
            row.metadata_provider.as_deref(),
            row.external_metadata_id.as_deref()
        ),
        (MetadataState::Manual, Some("tmdb"), Some("1429"))
    );
    assert_ne!(
        row.poster_cache_key, anilist_poster,
        "artwork of the old source is replaced"
    );
    let eps = h.episodes(id).await;
    let view: Vec<_> = eps
        .iter()
        .map(|(s, e, t, src)| (*s, *e, t.as_deref(), src.as_deref()))
        .collect();
    assert_eq!(
        view,
        vec![
            (1, 1, Some("From TMDB One"), Some("tmdb")),
            (1, 2, Some("From TMDB Two"), Some("tmdb"))
        ]
    );
    // files, watch history and counts were never touched by switching the source
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
    assert_eq!((row.local_episode_count, row.watched_local_count), (2, 1));

    // automatic matching never overrides the choice - not even when asked to re-evaluate
    assert_eq!(
        h.svc.auto_match(id, true).await.unwrap(),
        MatchOutcome::Skipped
    );
    // and refreshing keeps using the chosen source
    let r = h.svc.refresh(id, RefreshFields::all(), true).await.unwrap();
    assert!(r.updated);
    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.metadata_provider.as_deref()),
        (MetadataState::Manual, Some("tmdb"))
    );
}

#[tokio::test]
async fn invalid_manual_choices_change_nothing() {
    let h = Harness::new().await;
    h.replace_get("/movie/999999", 404, json!({"status_code": 34}))
        .await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    let err = h
        .svc
        .set_match(id, Provider::Tmdb, "999999")
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::NotFound(_)), "{err:?}");
    let err = h
        .svc
        .set_match(id, Provider::Tmdb, "../etc/passwd")
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::InvalidInput(_)), "{err:?}");
    let err = h
        .svc
        .set_match(id, Provider::Anilist, "16498")
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::InvalidInput(_)), "{err:?}");
    let err = h
        .svc
        .set_match(9999, Provider::Tmdb, "603")
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::NotFound(_)), "{err:?}");

    let row = h.row(id).await;
    assert_eq!(
        (row.state(), row.external_metadata_id, row.title.as_str()),
        (MetadataState::Pending, None, "The Matrix")
    );
}

#[tokio::test]
async fn resetting_a_match_forgets_the_provider_data_but_never_the_users_data() {
    let h = Harness::new().await;
    mount_mr_robot(&h).await;
    let id = h.media("Mr Robot", Some(2015), Category::Series).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert_eq!(h.episodes(id).await.len(), 5);

    h.svc.reset_match(id).await.unwrap();
    let row = h.row(id).await;
    assert_eq!(
        (
            row.state(),
            row.metadata_provider,
            row.external_metadata_id,
            row.title.as_str()
        ),
        (MetadataState::Pending, None, None, "Mr Robot")
    );
    assert!(row.poster_cache_key.is_none() && row.description.is_none() && row.rating.is_none());
    let eps = h.episodes(id).await;
    assert_eq!(
        eps.iter()
            .map(|e| (e.0, e.1, e.2.clone()))
            .collect::<Vec<_>>(),
        vec![(1, 1, None), (1, 2, None)],
        "only the local episodes remain"
    );
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
    assert_eq!((row.local_episode_count, row.watched_local_count), (2, 1));

    // and the folder can be matched again from scratch
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
}

#[tokio::test]
async fn settled_items_are_skipped_and_automatic_ones_can_be_re_evaluated() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let searches = h.requests("/search/movie").await.len();
    assert_eq!(
        h.svc.auto_match(id, false).await.unwrap(),
        MatchOutcome::Skipped
    );
    assert_eq!(
        h.requests("/search/movie").await.len(),
        searches,
        "skipping costs no request"
    );
    assert!(
        h.svc.auto_match(id, true).await.unwrap().is_matched(),
        "an automatic match may be re-evaluated on request"
    );
}

#[tokio::test]
async fn two_simultaneous_matches_of_one_item_do_the_work_once() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    let (a, b) = tokio::join!(h.svc.auto_match(id, false), h.svc.auto_match(id, false));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(
        (a.is_matched() && b == MatchOutcome::Skipped)
            || (b.is_matched() && a == MatchOutcome::Skipped),
        "{a:?} / {b:?}"
    );
    assert_eq!(h.requests("/search/movie").await.len(), 1);
    assert_eq!(h.requests("/movie/603").await.len(), 1);
}

// ---------------------------------------------------------------------------
// Refreshing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn refresh_updates_only_the_selected_fields() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let before = h.row(id).await;

    let mut changed = movie_details(603, "The Matrix", "1999-03-30");
    changed["vote_average"] = json!(9.1);
    changed["overview"] = json!("A brand new description.");
    changed["poster_path"] = json!("/new-poster.jpg");
    h.replace_get("/movie/603", 200, changed).await;

    // details only: text and rating change, artwork references do not
    let out = h
        .svc
        .refresh(
            id,
            RefreshFields {
                details: true,
                ..RefreshFields::default()
            },
            true,
        )
        .await
        .unwrap();
    assert!(out.updated && out.rematch.is_none());
    let row = h.row(id).await;
    assert_eq!(
        (row.rating, row.description.as_deref()),
        (Some(9.1), Some("A brand new description."))
    );
    assert_eq!(row.poster_cache_key, before.poster_cache_key);

    // artwork only: the poster reference moves, the text is left alone
    h.replace_get("/movie/603", 200, {
        let mut c = movie_details(603, "The Matrix", "1999-03-30");
        c["vote_average"] = json!(1.0);
        c["poster_path"] = json!("/new-poster.jpg");
        c
    })
    .await;
    h.svc
        .refresh(
            id,
            RefreshFields {
                artwork: true,
                ..RefreshFields::default()
            },
            true,
        )
        .await
        .unwrap();
    let row = h.row(id).await;
    assert_ne!(row.poster_cache_key, before.poster_cache_key);
    assert_eq!(row.rating, Some(9.1), "details were not selected");
    assert_eq!(row.state(), MetadataState::Matched);
}

#[tokio::test]
async fn an_episodes_only_refresh_follows_the_providers_totals_but_leaves_the_text_alone() {
    let h = Harness::new().await;
    mount_mr_robot(&h).await;
    let id = h.media("Mr Robot", Some(2015), Category::Series).await;
    h.episode(id, 1, 1, true).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let before = h.row(id).await;
    assert_eq!(
        (before.season_count, before.metadata_episode_count),
        (Some(2), Some(5))
    );

    // the provider announces a third season - and rewrites the description
    let mut changed = tv_details(62560, "Mr. Robot", "2015-05-27", &[(1, 3), (2, 2), (3, 4)]);
    changed["overview"] = json!("A rewritten description.");
    h.replace_get("/tv/62560", 200, changed).await;
    h.get("/tv/62560/season/3", season_body(3, &names("Three", 4)))
        .await;

    h.svc
        .refresh(
            id,
            RefreshFields {
                episodes: true,
                ..RefreshFields::default()
            },
            true,
        )
        .await
        .unwrap();
    let row = h.row(id).await;
    assert_eq!(
        (row.season_count, row.metadata_episode_count),
        (Some(3), Some(9)),
        "the totals follow the episode data"
    );
    assert_eq!(
        row.description, before.description,
        "text fields were not selected"
    );
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
}

#[tokio::test]
async fn a_failed_refresh_keeps_everything_and_reports_the_error() {
    let h = Harness::new().await;
    mount_mr_robot(&h).await;
    let id = h.media("Mr Robot", Some(2015), Category::Series).await;
    h.episode(id, 1, 1, true).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let before = h.row(id).await;
    let episodes_before = h.episodes(id).await;

    h.replace_get("/tv/62560", 503, json!({})).await;
    let err = h
        .svc
        .refresh(id, RefreshFields::all(), true)
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::Provider { .. }), "{err:?}");

    let row = h.row(id).await;
    assert_eq!(
        (
            row.state(),
            row.title.clone(),
            row.description.clone(),
            row.rating
        ),
        (
            MetadataState::Matched,
            before.title.clone(),
            before.description.clone(),
            before.rating
        )
    );
    assert_eq!(row.poster_cache_key, before.poster_cache_key);
    assert!(
        row.metadata_error.is_some(),
        "the problem is visible to the user"
    );
    assert_eq!(h.episodes(id).await, episodes_before);
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
    // a server error is reported, not silently queued: the user can simply press refresh again
    assert_eq!(h.svc.queued_refresh_count().await.unwrap(), 0);

    // a later success clears the error
    h.replace_get(
        "/tv/62560",
        200,
        tv_details(62560, "Mr. Robot", "2015-05-27", &[(1, 3), (2, 2)]),
    )
    .await;
    h.svc.refresh(id, RefreshFields::all(), true).await.unwrap();
    assert!(h.row(id).await.metadata_error.is_none());
}

#[tokio::test]
async fn a_rate_limited_refresh_is_queued_and_completed_later() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());

    Mock::given(method("GET"))
        .and(path("/movie/603"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "600"))
        .with_priority(1)
        .mount(&h.server)
        .await;
    let err = h
        .svc
        .refresh(id, RefreshFields::all(), true)
        .await
        .unwrap_err();
    assert!(matches!(err, NoirError::RateLimited { .. }), "{err:?}");
    assert_eq!(h.svc.queued_refresh_count().await.unwrap(), 1);

    // the provider recovers: the queued work runs and leaves the queue
    h.server.reset().await;
    mount_matrix(&h).await;
    let queued = h.svc.queued_refreshes(10).await.unwrap();
    assert_eq!(queued, vec![(id, RefreshFields::all())]);
    for (media_id, fields) in queued {
        h.svc.refresh(media_id, fields, true).await.unwrap();
    }
    assert_eq!(h.svc.queued_refresh_count().await.unwrap(), 0);
}

#[tokio::test]
async fn a_refresh_with_a_failing_season_applies_the_rest_and_never_deletes_what_it_could_not_check(
) {
    let h = Harness::new().await;
    mount_mr_robot(&h).await;
    let id = h.media("Mr Robot", Some(2015), Category::Series).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert_eq!(h.episodes(id).await.len(), 5);

    h.replace_get(
        "/tv/62560/season/1",
        200,
        season_body(
            1,
            &[
                "Renamed One".into(),
                "Ones and Zer0es".into(),
                "D3bug".into(),
            ],
        ),
    )
    .await;
    h.replace_get("/tv/62560/season/2", 500, json!({})).await;
    let out = h
        .svc
        .refresh(
            id,
            RefreshFields {
                episodes: true,
                ..RefreshFields::default()
            },
            true,
        )
        .await
        .unwrap();
    assert!(out.updated && out.partial, "{out:?}");

    let eps = h.episodes(id).await;
    assert_eq!(
        eps.len(),
        5,
        "season 2 could not be checked, so none of its episodes were removed"
    );
    assert_eq!(eps[0].2.as_deref(), Some("Renamed One"));
    assert_eq!(eps[3].2.as_deref(), Some("Unm4sk Part 1"));
}

#[tokio::test]
async fn refreshing_an_unmatched_item_matches_it_instead() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;

    let out = h
        .svc
        .refresh(id, RefreshFields::all(), false)
        .await
        .unwrap();
    assert!(out.updated);
    assert!(
        out.rematch.as_ref().is_some_and(MatchOutcome::is_matched),
        "{out:?}"
    );
    assert_eq!(h.row(id).await.state(), MetadataState::Matched);
    // nothing selected, nothing done
    assert_eq!(
        h.svc
            .refresh(id, RefreshFields::default(), true)
            .await
            .unwrap(),
        RefreshOutcome::default()
    );
}

// ---------------------------------------------------------------------------
// The optional TMDB episode fallback for anime
// ---------------------------------------------------------------------------

async fn enable_fallback(h: &Harness) {
    h.settings
        .update(json!({"metadata": {"animeEpisodeFallback": true}}))
        .await
        .unwrap();
}

async fn mount_aot_without_episode_data(h: &Harness) {
    h.anilist_search(vec![aot(None)]).await;
    h.anilist_details(16498, aot(Some(json!([])))).await;
}

#[tokio::test]
async fn without_the_fallback_option_anime_episodes_stay_untitled_and_tmdb_is_not_asked() {
    let h = Harness::new().await;
    mount_aot_without_episode_data(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, false).await;

    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let eps = h.episodes(id).await;
    assert_eq!(
        eps,
        vec![(1, 1, None, None)],
        "AniList lists no episodes: the UI shows \"Episode 01\""
    );
    assert!(h.row(id).await.extra().fallback.is_none());
    assert!(
        h.provider_requests().await.iter().all(|p| p == "/graphql"),
        "TMDB is only contacted when the user turned the fallback on: {:?}",
        h.paths().await
    );
}

#[tokio::test]
async fn with_the_fallback_option_a_reliable_tmdb_season_supplies_flagged_episode_titles() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_aot_without_episode_data(&h).await;
    h.get("/search/tv", json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07"), tv_result(777, "Attack on Titan: Junior High", "2015-10-01")]})).await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 25)]),
    )
    .await;
    h.get(
        "/tv/1429/season/1",
        season_body(1, &names("Titan Episode", 25)),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(
        matches!(
            &out,
            MatchOutcome::Matched {
                provider: Provider::Anilist,
                ..
            }
        ),
        "the show itself stays an AniList match: {out:?}"
    );

    let row = h.row(id).await;
    assert_eq!(
        row.extra().fallback,
        Some(FallbackInfo {
            provider: Provider::Tmdb,
            external_id: "1429".into(),
            title: "Attack on Titan".into()
        }),
        "the fallback is recorded so the details page can say where the titles came from"
    );
    let eps = h.episodes(id).await;
    assert_eq!(eps.len(), 25);
    assert!(eps.iter().all(|e| e.3.as_deref() == Some("tmdb-fallback")));
    assert_eq!(eps[0].2.as_deref(), Some("Titan Episode 1"));
    assert_eq!((row.local_episode_count, row.watched_local_count), (2, 1));
    assert_eq!(row.metadata_episode_count, Some(25));
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
}

/// AniList's list of streaming episodes is a by-product of the streaming sites and is often
/// incomplete: five episodes of twenty-five, say. NOIR used to take that list as the whole truth,
/// so the other episodes of a show that was on disk had no title and no still (a stripe
/// placeholder and "Episode 06" in the details page) even with the fallback switched on.
#[tokio::test]
async fn episodes_the_anilist_list_lacks_are_filled_from_the_tmdb_fallback() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    h.anilist_search(vec![aot(None)]).await;
    let streaming: Vec<Value> = (1..=5)
        .map(|n| json!({"title": format!("Episode {n} - AniList {n}"), "thumbnail": format!("https://t.example/{n}.jpg")}))
        .collect();
    h.anilist_details(16498, aot(Some(json!(streaming)))).await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07")]}),
    )
    .await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 25)]),
    )
    .await;
    h.get(
        "/tv/1429/season/1",
        season_body(1, &names("Titan Episode", 25)),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    for n in 1..=10 {
        h.episode(id, 1, n, n <= 2).await;
    }

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(
        matches!(
            &out,
            MatchOutcome::Matched {
                provider: Provider::Anilist,
                ..
            }
        ),
        "the show itself stays an AniList match: {out:?}"
    );
    let eps = h.episodes(id).await;
    let view: Vec<_> = eps
        .iter()
        .map(|(s, n, t, src)| {
            (
                *s,
                *n,
                t.as_deref().unwrap_or("-").to_string(),
                src.as_deref().unwrap_or("-").to_string(),
            )
        })
        .collect();
    for n in 1..=5 {
        assert_eq!(
            view[n - 1],
            (1, n as i64, format!("AniList {n}"), "anilist".to_string()),
            "what AniList lists stays AniList's"
        );
    }
    for n in 6..=10 {
        assert_eq!(
            view[n - 1],
            (
                1,
                n as i64,
                format!("Titan Episode {n}"),
                "tmdb-fallback".to_string()
            ),
            "episode {n} was on disk and AniList did not list it"
        );
    }
    let row = h.row(id).await;
    assert_eq!(
        row.extra().fallback.map(|f| f.external_id),
        Some("1429".to_string()),
        "the details page is told where the other titles came from"
    );
    // the two watched files and the counts are untouched by all this
    assert_eq!((row.local_episode_count, row.watched_local_count), (10, 2));
}

/// AniList names five of twenty-five episodes; TMDB knows all of them; ten files are on disk.
async fn mount_partial_anilist_and_full_tmdb(h: &Harness) {
    h.anilist_search(vec![aot(None)]).await;
    let streaming: Vec<Value> = (1..=5)
        .map(|n| json!({"title": format!("Episode {n} - AniList {n}"), "thumbnail": format!("https://t.example/{n}.jpg")}))
        .collect();
    h.anilist_details(16498, aot(Some(json!(streaming)))).await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07")]}),
    )
    .await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 25)]),
    )
    .await;
    h.get(
        "/tv/1429/season/1",
        season_body(1, &names("Titan Episode", 25)),
    )
    .await;
}

fn episodes_only() -> RefreshFields {
    RefreshFields {
        episodes: true,
        ..RefreshFields::default()
    }
}

#[tokio::test]
async fn a_refresh_while_tmdb_is_down_keeps_the_titles_it_filled_in_before() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_partial_anilist_and_full_tmdb(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    for n in 1..=10 {
        h.episode(id, 1, n, false).await;
    }
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let before = h.episodes(id).await;
    assert_eq!(before[7].2.as_deref(), Some("Titan Episode 8"));

    // TMDB goes down; AniList is as before
    h.replace_get("/search/tv", 500, json!({})).await;
    h.replace_get("/tv/1429", 500, json!({})).await;
    let out = h.svc.refresh(id, episodes_only(), true).await.unwrap();
    assert!(out.updated, "AniList's part is still refreshed");

    assert_eq!(
        h.episodes(id).await,
        before,
        "nothing that TMDB supplied earlier was lost because it could not be asked again"
    );
    assert!(
        h.row(id).await.extra().fallback.is_some(),
        "and the page still says where those titles come from"
    );
}

#[tokio::test]
async fn turning_the_fallback_off_removes_only_what_it_filled_in() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_partial_anilist_and_full_tmdb(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    for n in 1..=10 {
        h.episode(id, 1, n, false).await;
    }
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert_eq!(h.episodes(id).await.len(), 25);

    h.settings
        .update(json!({"metadata": {"animeEpisodeFallback": false}}))
        .await
        .unwrap();
    let out = h.svc.refresh(id, episodes_only(), true).await.unwrap();
    assert!(out.updated && !out.fallback_used);

    let eps = h.episodes(id).await;
    let titled: Vec<_> = eps
        .iter()
        .filter(|e| e.2.is_some())
        .map(|e| (e.1, e.3.as_deref().unwrap_or("-")))
        .collect();
    assert_eq!(
        titled,
        (1..=5).map(|n| (n, "anilist")).collect::<Vec<_>>(),
        "AniList's five stay, TMDB's are gone"
    );
    assert!(h.row(id).await.extra().fallback.is_none());
}

#[tokio::test]
async fn tmdb_is_not_asked_while_the_anilist_list_covers_every_file() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_partial_anilist_and_full_tmdb(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    for n in 1..=5 {
        h.episode(id, 1, n, false).await;
    }
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert!(
        h.provider_requests().await.iter().all(|p| p == "/graphql"),
        "every episode on disk has its title from AniList: {:?}",
        h.paths().await
    );
    assert!(h.row(id).await.extra().fallback.is_none());

    // a sixth file arrives: now the fallback is needed, and only for it
    h.episode(id, 1, 6, false).await;
    let out = h.svc.refresh(id, episodes_only(), true).await.unwrap();
    assert!(out.updated);
    let eps = h.episodes(id).await;
    assert_eq!(eps[5].2.as_deref(), Some("Titan Episode 6"));
    assert_eq!(eps[5].3.as_deref(), Some("tmdb-fallback"));
    assert_eq!(eps[0].3.as_deref(), Some("anilist"));
}

// ---------------------------------------------------------------------------
// Episodes the provider has said nothing about (yet)
// ---------------------------------------------------------------------------

impl Harness {
    /// Pretends the item was last refreshed `secs_ago` seconds ago and its files appeared
    /// `seen_ago` seconds ago.
    async fn age(&self, media: i64, refreshed_ago: i64, seen_ago: i64) {
        let now = now_secs();
        // a refresh that renews the details stamps the renewal and the attempt together
        sqlx::query(
            "UPDATE media_items SET last_metadata_refresh = ?1, last_metadata_attempt = ?1 WHERE id = ?2",
        )
        .bind(now - refreshed_ago)
        .bind(media)
        .execute(self.db.pool())
        .await
        .unwrap();
        sqlx::query("UPDATE file_entries SET first_seen_at = ? WHERE media_item_id = ?")
            .bind(now - seen_ago)
            .bind(media)
            .execute(self.db.pool())
            .await
            .unwrap();
    }

    async fn settle(&self, id: i64) {
        self.set_matched(id, Provider::Tmdb, "1429").await;
    }
}

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

#[tokio::test]
async fn titles_with_episodes_the_provider_has_not_described_are_looked_at_again_daily_then_weekly()
{
    let h = Harness::new().await;
    let young = h.media("Young Gap", None, Category::Series).await;
    let old = h.media("Old Gap", None, Category::Series).await;
    let complete = h.media("Complete", None, Category::Series).await;
    for id in [young, old, complete] {
        h.settle(id).await;
        h.episode(id, 1, 1, false).await;
    }
    // the provider knows the first episode of the complete one, nothing of the others
    sqlx::query(
        "UPDATE episodes SET title = 'Pilot', still_cache_key = 'k' WHERE media_item_id = ?",
    )
    .bind(complete)
    .execute(h.db.pool())
    .await
    .unwrap();

    // refreshed 25 hours ago, files appeared 3 days ago: a daily look
    h.age(young, 25 * HOUR, 3 * DAY).await;
    // refreshed 25 hours ago, files there for 200 days: only as often as stale data (7 days)
    h.age(old, 25 * HOUR, 200 * DAY).await;
    h.age(complete, 30 * DAY, 3 * DAY).await;
    assert_eq!(h.svc.with_episode_gaps(10).await.unwrap(), vec![young]);

    // not yet a day later: nothing to do
    h.age(young, 23 * HOUR, 3 * DAY).await;
    assert!(h.svc.with_episode_gaps(10).await.unwrap().is_empty());

    // the old gap comes round after the cache lifetime
    h.age(old, 8 * DAY, 200 * DAY).await;
    assert_eq!(h.svc.with_episode_gaps(10).await.unwrap(), vec![old]);
}

#[tokio::test]
async fn a_still_that_is_missing_while_the_title_is_known_counts_as_a_gap_too() {
    let h = Harness::new().await;
    let id = h.media("Titles Only", None, Category::Series).await;
    h.settle(id).await;
    h.episode(id, 1, 1, false).await;
    sqlx::query("UPDATE episodes SET title = 'Pilot' WHERE media_item_id = ?")
        .bind(id)
        .execute(h.db.pool())
        .await
        .unwrap();
    h.age(id, 2 * DAY, DAY).await;
    assert_eq!(
        h.svc.with_episode_gaps(10).await.unwrap(),
        vec![id],
        "TMDB often adds the picture a few days after the title"
    );
}

#[tokio::test]
async fn gaps_of_files_that_are_gone_or_of_unsettled_titles_are_not_chased() {
    let h = Harness::new().await;
    let gone = h.media("Gone", None, Category::Series).await;
    let unsettled = h.media("Unsettled", None, Category::Series).await;
    h.settle(gone).await;
    h.episode(gone, 1, 1, false).await;
    h.episode(unsettled, 1, 1, false).await;
    h.age(gone, 3 * DAY, DAY).await;
    h.age(unsettled, 3 * DAY, DAY).await;
    sqlx::query("UPDATE file_entries SET status = 'missing' WHERE media_item_id = ?")
        .bind(gone)
        .execute(h.db.pool())
        .await
        .unwrap();
    assert!(
        h.svc.with_episode_gaps(10).await.unwrap().is_empty(),
        "no file on disk means nothing the viewer is missing; no match means matching is the job"
    );
}

#[tokio::test]
async fn a_movie_is_never_chased_for_episode_details() {
    let h = Harness::new().await;
    let movie = h.media("Quiet Film", Some(2020), Category::Movie).await;
    let anime_movie = h
        .media("Quiet Anime Film", Some(2021), Category::AnimeMovie)
        .await;
    for id in [movie, anime_movie] {
        h.settle(id).await;
        // a movie's one file is stored as a single episode, which has no title and no still of its
        // own: there is nothing for a provider to describe
        h.episode(id, 1, 1, false).await;
        h.age(id, 30 * DAY, 3 * DAY).await;
    }
    assert!(
        h.svc.with_episode_gaps(10).await.unwrap().is_empty(),
        "asking about movies again and again would only spend the provider's patience"
    );
}

#[tokio::test]
async fn an_answer_that_adds_nothing_is_not_asked_for_again_at_once() {
    let h = Harness::new().await;
    mount_aot_without_episode_data(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, false).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());

    // a day and an hour later the gap is due
    h.age(id, 25 * HOUR, 3 * DAY).await;
    assert_eq!(h.svc.with_episode_gaps(10).await.unwrap(), vec![id]);
    let renewed = h.row(id).await.last_metadata_refresh;

    // the provider is asked about the episodes only, and still has nothing to say
    assert!(h.svc.refresh_known_episodes(id).await.unwrap().updated);
    assert_eq!(h.episodes(id).await, vec![(1, 1, None, None)]);

    // that settles it for the day: asked again on every pass, it would be a request loop
    assert!(
        h.svc.with_episode_gaps(10).await.unwrap().is_empty(),
        "a gap the provider cannot fill is looked at on a schedule"
    );
    let row = h.row(id).await;
    assert_eq!(
        row.last_metadata_refresh, renewed,
        "the details were not asked for, so the date they were renewed stays"
    );
    assert!(
        row.last_metadata_attempt
            .is_some_and(|t| t >= now_secs() - 10),
        "the attempt itself is noted"
    );

    // a day on, it comes round again
    sqlx::query("UPDATE media_items SET last_metadata_attempt = ? WHERE id = ?")
        .bind(now_secs() - 25 * HOUR)
        .bind(id)
        .execute(h.db.pool())
        .await
        .unwrap();
    assert_eq!(h.svc.with_episode_gaps(10).await.unwrap(), vec![id]);
}

#[tokio::test]
async fn the_second_look_describes_the_episodes_on_disk_and_adds_none_that_are_not() {
    let h = Harness::new().await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Late Show", "2013-04-07")]}),
    )
    .await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Late Show", "2013-04-07", &[(1, 12)]),
    )
    .await;
    h.get("/tv/1429/season/1", season_body(1, &names("Late", 12)))
        .await;
    let id = h.media("Late Show", None, Category::Series).await;
    h.settle(id).await;
    for n in 1..=3 {
        h.episode(id, 1, n, false).await;
    }
    h.age(id, 2 * DAY, DAY).await;
    let renewed = h.row(id).await.last_metadata_refresh;
    let description = h.row(id).await.description;

    assert!(h.svc.refresh_known_episodes(id).await.unwrap().updated);

    let eps = h.episodes(id).await;
    assert_eq!(
        eps.iter().map(|e| e.1).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "episodes 4 to 12 are listed by the provider but are not in the library: no row is made \
         for them, or the files that arrive later would not be recognised as new"
    );
    assert!(eps
        .iter()
        .all(|e| e.2.is_some() && e.3.as_deref() == Some("tmdb")));
    let row = h.row(id).await;
    assert_eq!(row.last_metadata_refresh, renewed);
    assert_eq!(
        row.description, description,
        "the details are left as they were"
    );
    assert!(
        h.svc.with_episode_gaps(10).await.unwrap().is_empty(),
        "nothing on disk is left without its title and picture"
    );

    // a full refresh, asked for by the viewer, still lists everything the provider has
    let all = RefreshFields {
        details: true,
        artwork: true,
        episodes: true,
    };
    h.svc.refresh(id, all, true).await.unwrap();
    assert_eq!(h.episodes(id).await.len(), 12);
}

#[tokio::test]
async fn the_fallback_is_refused_when_the_tmdb_season_does_not_clearly_fit() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_aot_without_episode_data(&h).await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07")]}),
    )
    .await;
    // TMDB's only season has 12 episodes, AniList says 25: not the same thing
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 12)]),
    )
    .await;
    h.get("/tv/1429/season/1", season_body(1, &names("Wrong", 12)))
        .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, false).await;

    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert_eq!(h.episodes(id).await, vec![(1, 1, None, None)]);
    assert!(h.row(id).await.extra().fallback.is_none());
    assert!(
        h.requests("/tv/1429/season/1").await.is_empty(),
        "the season was not even downloaded"
    );
}

#[tokio::test]
async fn the_fallback_is_skipped_quietly_without_a_tmdb_credential() {
    let h = Harness::without_credential().await;
    enable_fallback(&h).await;
    mount_aot_without_episode_data(&h).await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, false).await;

    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(out.is_matched(), "{out:?}");
    assert_eq!(h.episodes(id).await, vec![(1, 1, None, None)]);
    assert!(h.provider_requests().await.iter().all(|p| p == "/graphql"));
}

#[tokio::test]
async fn turning_the_fallback_off_removes_its_titles_and_its_flag_on_an_episode_refresh() {
    let h = Harness::new().await;
    enable_fallback(&h).await;
    mount_aot_without_episode_data(&h).await;
    h.get(
        "/search/tv",
        json!({"results": [tv_result(1429, "Attack on Titan", "2013-04-07")]}),
    )
    .await;
    h.get(
        "/tv/1429",
        tv_details(1429, "Attack on Titan", "2013-04-07", &[(1, 25)]),
    )
    .await;
    h.get(
        "/tv/1429/season/1",
        season_body(1, &names("Titan Episode", 25)),
    )
    .await;
    let id = h.media("Attack on Titan", None, Category::Anime).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    assert!(h.row(id).await.extra().fallback.is_some());
    assert_eq!(h.episodes(id).await.len(), 25);

    h.settings
        .update(json!({"metadata": {"animeEpisodeFallback": false}}))
        .await
        .unwrap();
    let out = h
        .svc
        .refresh(
            id,
            RefreshFields {
                episodes: true,
                ..RefreshFields::default()
            },
            true,
        )
        .await
        .unwrap();
    assert!(out.updated && !out.fallback_used);

    assert!(
        h.row(id).await.extra().fallback.is_none(),
        "the flag follows the episodes even for an episodes-only refresh"
    );
    assert_eq!(
        h.episodes(id).await,
        vec![(1, 1, None, None), (1, 2, None, None)],
        "titles are gone; the local episodes and their history remain"
    );
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
}

// ---------------------------------------------------------------------------
// Discover, credential test, maintenance
// ---------------------------------------------------------------------------

#[tokio::test]
async fn discover_lists_trending_titles_marks_the_ones_in_the_library_and_survives_going_offline() {
    let h = Harness::new().await;
    h.get("/trending/movie/week", json!({"results": [movie_result(1, "Hot Movie", "2026-01-01"), movie_result(603, "The Matrix", "1999-03-30")]})).await;
    h.get(
        "/trending/tv/week",
        json!({"results": [tv_result(2, "Hot Show", "2026-02-01")]}),
    )
    .await;
    h.anilist_trending(
        200,
        vec![anilist_media(
            5,
            "Hot Anime",
            "Hot Anime",
            2026,
            Some(12),
            "TV",
        )],
    )
    .await;
    let owned = h.media("The Matrix", Some(1999), Category::Movie).await;
    h.set_matched(owned, Provider::Tmdb, "603").await;

    let d = h.svc.discover(false).await.unwrap();
    assert!(!d.stale && d.unavailable_reason.is_none() && d.fetched_at.is_some());
    let view: Vec<_> = d
        .items
        .iter()
        .map(|i| (i.kind.as_str(), i.title.as_str(), i.in_library))
        .collect();
    assert_eq!(
        view,
        vec![
            ("movie", "Hot Movie", false),
            ("movie", "The Matrix", true),
            ("series", "Hot Show", false),
            ("anime", "Hot Anime", false)
        ]
    );
    assert!(d.items.iter().all(|i| i
        .poster
        .as_deref()
        .is_some_and(crate::metadata::artwork::is_valid_key)));

    // the shelf is cached: a second look asks nobody
    let requests = h.paths().await.len();
    h.svc.discover(false).await.unwrap();
    assert_eq!(h.paths().await.len(), requests);

    // the cache expires while the providers are down: the old shelf is shown, flagged
    sqlx::query("UPDATE metadata_cache SET expires_at = 0 WHERE kind = 'trending'")
        .execute(h.db.pool())
        .await
        .unwrap();
    h.replace_get("/trending/movie/week", 503, json!({})).await;
    h.replace_get("/trending/tv/week", 503, json!({})).await;
    h.anilist_trending(503, vec![]).await;
    for force in [false, true] {
        let d = h.svc.discover(force).await.unwrap();
        assert!(d.stale, "force={force}");
        assert_eq!(d.items.len(), 4, "force={force}");
        assert!(d.unavailable_reason.is_none());
    }
}

#[tokio::test]
async fn discover_says_why_it_is_empty() {
    // no TMDB key: anime still works through AniList
    let h = Harness::without_credential().await;
    h.anilist_trending(
        200,
        vec![anilist_media(
            5,
            "Hot Anime",
            "Hot Anime",
            2026,
            Some(12),
            "TV",
        )],
    )
    .await;
    let d = h.svc.discover(false).await.unwrap();
    assert_eq!(d.items.len(), 1);
    assert!(d.unavailable_reason.is_none());
    assert!(h.paths().await.iter().all(|p| p == "/graphql"));

    // nothing reachable and nothing cached
    let h = Harness::without_credential().await;
    h.anilist_trending(503, vec![]).await;
    let d = h.svc.discover(false).await.unwrap();
    assert!(d.items.is_empty());
    assert_eq!(
        d.unavailable_reason.as_deref(),
        Some("Trending titles need an internet connection.")
    );

    // reachable, but nothing to show and no key for the rest
    let h = Harness::without_credential().await;
    h.anilist_trending(200, vec![]).await;
    let d = h.svc.discover(false).await.unwrap();
    assert!(d.items.is_empty());
    assert_eq!(
        d.unavailable_reason.as_deref(),
        Some("Add a TMDB key in Settings to see trending movies and series.")
    );
}

#[tokio::test]
async fn the_credential_can_be_tested_without_being_saved_and_without_being_echoed() {
    let h = Harness::without_credential().await;
    Mock::given(method("GET"))
        .and(path("/authentication"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"success": true})))
        .mount(&h.server)
        .await;

    // nothing configured and nothing typed
    let t = h.svc.test_tmdb_credential(None).await.unwrap();
    assert!(!t.ok && t.reachable && t.kind.is_none());
    assert!(h.paths().await.is_empty());

    // something that cannot be a key never leaves the machine
    let t = h
        .svc
        .test_tmdb_credential(Some("short".into()))
        .await
        .unwrap();
    assert!(!t.ok && t.message.contains("does not look like"));
    assert!(h.paths().await.is_empty());

    // a good one
    let t = h.svc.test_tmdb_credential(Some(KEY.into())).await.unwrap();
    assert!(t.ok && t.reachable, "{t:?}");
    assert_eq!(t.kind, Some(CredentialKind::ApiKey));
    assert!(!t.message.contains(KEY));
    assert!(
        !h.svc.credential_status().configured,
        "testing does not save"
    );
    let auth = h.requests("/authentication").await;
    assert_eq!(auth.len(), 1);
    assert!(auth[0]
        .url
        .query_pairs()
        .any(|(k, v)| k == "api_key" && v == KEY));

    // a rejected one
    h.replace_get(
        "/authentication",
        401,
        json!({"success": false, "status_code": 7}),
    )
    .await;
    let t = h.svc.test_tmdb_credential(Some(KEY.into())).await.unwrap();
    assert!(
        !t.ok && t.reachable && t.message.contains("rejected"),
        "{t:?}"
    );
    assert!(!t.message.contains(KEY));

    // the stored credential is tested when nothing is typed
    h.replace_get("/authentication", 200, json!({"success": true}))
        .await;
    h.secrets
        .set_tmdb_credential(Some(KEY.to_string()))
        .unwrap();
    let t = h.svc.test_tmdb_credential(None).await.unwrap();
    assert!(t.ok, "{t:?}");

    // unreachable: "could not check" is not "wrong"
    let h = Harness::unreachable().await;
    let t = h.svc.test_tmdb_credential(Some(KEY.into())).await.unwrap();
    assert!(!t.ok && !t.reachable, "{t:?}");
    assert!(!t.message.contains(KEY));
}

#[tokio::test]
async fn connectivity_reflects_what_was_last_seen() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    let before = h.svc.connectivity();
    assert_eq!(before.online, None);
    assert!(before.providers.iter().all(|p| p.reachability == "unknown"));
    assert!(before.providers[0].configured && before.providers[1].configured);

    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    h.svc.auto_match(id, false).await.unwrap();
    let after = h.svc.connectivity();
    assert_eq!(after.online, Some(true));
    assert_eq!(after.providers[0].reachability, "online");
    assert!(
        after.providers[0].last_success_at.is_some() && after.providers[0].last_error.is_none()
    );
    assert_eq!(
        after.providers[1].reachability, "unknown",
        "AniList was not needed"
    );

    h.secrets.set_tmdb_credential(None).unwrap();
    assert!(!h.svc.connectivity().providers[0].configured);
}

#[tokio::test]
async fn artwork_is_downloaded_lazily_cached_on_disk_and_can_be_cleared_and_refetched() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    h.image("/img/w500/p603.jpg").await;
    h.image("/img/w1280/b603.jpg").await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    // matching only *references* the images
    assert!(h.requests("/img/w500/p603.jpg").await.is_empty());
    let row = h.row(id).await;
    let poster = row.poster_cache_key.clone().unwrap();
    assert!(h.svc.artwork().lookup(&poster).await.unwrap().is_none());

    let report = h
        .svc
        .prefetch_artwork(10, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((report.downloaded, report.failed), (2, 0), "{report:?}");
    let file = h.svc.artwork().lookup(&poster).await.unwrap().unwrap();
    assert_eq!(file.content_type, "image/png");
    assert!(file.path.exists());

    let stats = h.svc.cache_stats().await.unwrap();
    assert_eq!(stats.artwork_files, 2);
    assert!(stats.metadata_entries >= 2 && stats.artwork_bytes > 0 && stats.metadata_bytes > 0);

    // clearing the image cache keeps the references: the picture comes back on demand
    let cleared = h.svc.clear_artwork_cache().await.unwrap();
    assert_eq!(cleared.files, 2);
    assert_eq!(h.svc.cache_stats().await.unwrap().artwork_files, 0);
    assert_eq!(h.row(id).await.poster_cache_key, Some(poster.clone()));
    assert!(h.svc.artwork().ensure(&poster).await.is_ok());
    assert_eq!(h.requests("/img/w500/p603.jpg").await.len(), 2);

    // clearing provider responses never touches the library entry
    assert!(h.svc.clear_metadata_cache().await.unwrap() >= 2);
    assert_eq!(h.svc.cache_stats().await.unwrap().metadata_entries, 0);
    assert_eq!(h.row(id).await.title, "The Matrix");

    // routine maintenance has nothing to repair in a healthy cache
    assert_eq!(
        h.svc.maintenance().await.unwrap(),
        MaintenanceReport::default()
    );
}

#[tokio::test]
async fn a_refresh_somebody_asked_for_gives_the_pictures_that_failed_another_try() {
    let h = Harness::new().await;
    mount_matrix(&h).await;
    // the CDN does not have the poster yet when the title is first looked at
    Mock::given(method("GET"))
        .and(path("/img/w500/p603.jpg"))
        .respond_with(ResponseTemplate::new(404))
        .with_priority(h.next_priority())
        .mount(&h.server)
        .await;
    h.image("/img/w1280/b603.jpg").await;
    let id = h.media("The Matrix", Some(1999), Category::Movie).await;
    assert!(h.svc.auto_match(id, false).await.unwrap().is_matched());
    let poster = h.row(id).await.poster_cache_key.clone().unwrap();
    let report = h
        .svc
        .prefetch_artwork(10, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((report.downloaded, report.failed), (1, 1), "{report:?}");

    // ... and a little later it does
    Mock::given(method("GET"))
        .and(path("/img/w500/p603.jpg"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(PNG)
                .insert_header("content-type", "image/png"),
        )
        .with_priority(h.next_priority())
        .mount(&h.server)
        .await;
    let again = h
        .svc
        .prefetch_artwork(10, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        again.downloaded, 0,
        "the failed picture waits for its own back-off: {again:?}"
    );

    // a refresh nobody asked for (the cache is fresh) leaves the schedule alone ...
    h.svc
        .refresh(id, RefreshFields::all(), false)
        .await
        .unwrap();
    assert!(h.svc.artwork().lookup(&poster).await.unwrap().is_none());
    assert_eq!(
        h.svc
            .prefetch_artwork(10, &CancellationToken::new())
            .await
            .unwrap()
            .downloaded,
        0
    );
    // ... one the viewer asked for tries the picture again at once
    h.svc.refresh(id, RefreshFields::all(), true).await.unwrap();
    let report = h
        .svc
        .prefetch_artwork(10, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!((report.downloaded, report.failed), (1, 0), "{report:?}");
    assert!(h.svc.artwork().lookup(&poster).await.unwrap().is_some());
    assert_eq!(h.svc.cache_stats().await.unwrap().artwork_files, 2);
}

// ---------------------------------------------------------------------------
// What is due
// ---------------------------------------------------------------------------

#[tokio::test]
async fn automatic_matching_is_scheduled_with_a_growing_delay_and_never_for_settled_items() {
    let h = Harness::new().await;
    let now = now_secs();
    let mut due = Vec::new();

    // never tried
    due.push(h.media("never tried", None, Category::Movie).await);
    // waiting out the backoff (2 failures -> 5 minutes)
    let waiting = h.media("waiting", None, Category::Movie).await;
    h.set_attempts(waiting, "pending", 2, Some(now - 100)).await;
    let ready = h.media("ready", None, Category::Movie).await;
    h.set_attempts(ready, "pending", 2, Some(now - 400)).await;
    due.push(ready);
    // many failures cap at six hours
    let capped_wait = h.media("capped wait", None, Category::Movie).await;
    h.set_attempts(capped_wait, "error", 50, Some(now - 21_000))
        .await;
    let capped_ready = h.media("capped ready", None, Category::Movie).await;
    h.set_attempts(capped_ready, "error", 50, Some(now - 22_000))
        .await;
    due.push(capped_ready);
    // unknown titles come back after a week
    let unknown_recent = h.media("unknown recent", None, Category::Movie).await;
    h.set_attempts(unknown_recent, "not_found", 0, Some(now - 86_400))
        .await;
    let unknown_old = h.media("unknown old", None, Category::Movie).await;
    h.set_attempts(unknown_old, "not_found", 0, Some(now - 8 * 86_400))
        .await;
    due.push(unknown_old);
    // never automatically
    for (name, state) in [
        ("ambiguous", "ambiguous"),
        ("needs key", "needs_credentials"),
        ("matched", "matched"),
        ("manual", "manual"),
    ] {
        let id = h.media(name, None, Category::Movie).await;
        h.set_attempts(id, state, 0, None).await;
    }
    let gone = h.media("gone", None, Category::Movie).await;
    sqlx::query("UPDATE media_items SET missing_on_disk = 1 WHERE id = ?")
        .bind(gone)
        .execute(h.db.pool())
        .await
        .unwrap();

    let mut got = h.svc.due_for_matching(100).await.unwrap();
    got.sort_unstable();
    due.sort_unstable();
    assert_eq!(got, due);
    assert_eq!(
        h.svc.due_for_matching(2).await.unwrap().len(),
        2,
        "the batch size is honoured"
    );
    assert_eq!(
        h.svc.pending_count().await.unwrap(),
        3,
        "never tried + waiting + ready"
    );
}

// ---------------------------------------------------------------------------
// Seasons: every season has a record of its own
// ---------------------------------------------------------------------------

use crate::models::SeasonDto;
use crate::services::query as read;

impl Harness {
    /// A newer answer for an AniList entry that was mocked before.
    async fn replace_anilist_details(&self, id: i64, media: Value) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(BodyContains("streamingEpisodes"))
            .and(body_partial_json(json!({"variables": {"id": id}})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": {"Media": media}})),
            )
            .with_priority(self.next_priority())
            .mount(&self.server)
            .await;
    }

    /// The AniList entries that were asked for by id, in the order they were asked for.
    async fn anilist_entries_asked(&self) -> Vec<i64> {
        self.server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path() == "/graphql")
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .filter_map(|b| b["variables"]["id"].as_i64())
            .collect()
    }

    async fn seasons(&self, media: i64) -> Vec<SeasonDto> {
        read::seasons(&self.db, media).await.unwrap()
    }
}

/// What the title's own record says: nothing a season may change.
type SeriesFacts = (
    String,
    Option<String>,
    Option<f64>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    String,
);

fn series_facts(r: &MediaRow) -> SeriesFacts {
    (
        r.title.clone(),
        r.description.clone(),
        r.rating,
        r.poster_cache_key.clone(),
        r.backdrop_cache_key.clone(),
        r.metadata_episode_count,
        r.season_count,
        r.last_metadata_refresh,
        r.genres.clone(),
    )
}

/// One season as TMDB answers for it: its own name, overview, air date, poster and score.
fn season_record(
    n: i32,
    name: &str,
    overview: Option<&str>,
    air_date: &str,
    vote: f64,
    poster: Option<&str>,
    titles: &[String],
) -> Value {
    let mut v = season_body(n, titles);
    v["name"] = json!(name);
    v["overview"] = json!(overview);
    v["air_date"] = json!(air_date);
    v["vote_average"] = json!(vote);
    v["poster_path"] = json!(poster);
    v
}

/// "Night Ferry": two seasons that each have their own poster, text, date and score on TMDB.
async fn mount_night_ferry(h: &Harness) {
    h.get(
        "/search/tv",
        json!({"results": [tv_result(7001, "Night Ferry", "2017-01-05")]}),
    )
    .await;
    h.get(
        "/tv/7001",
        tv_details(7001, "Night Ferry", "2017-01-05", &[(1, 3), (2, 2)]),
    )
    .await;
    h.get(
        "/tv/7001/season/1",
        season_record(
            1,
            "Season 1",
            Some("Where the ferry line begins."),
            "2017-01-05",
            8.4,
            Some("/ferry-s1.jpg"),
            &names("One", 3),
        ),
    )
    .await;
    h.get(
        "/tv/7001/season/2",
        season_record(
            2,
            "The Long Winter",
            Some("The ice comes early."),
            "2018-06-01",
            7.1,
            Some("/ferry-s2.jpg"),
            &names("Two", 2),
        ),
    )
    .await;
}

/// Night Ferry in the library (three episodes on disk, one of them watched) and matched.
async fn night_ferry(h: &Harness) -> i64 {
    mount_night_ferry(h).await;
    let id = h.media("Night Ferry", Some(2017), Category::Series).await;
    h.episode(id, 1, 1, true).await;
    h.episode(id, 1, 2, false).await;
    h.episode(id, 2, 1, false).await;
    let out = h.svc.auto_match(id, false).await.unwrap();
    assert_eq!(matched_tmdb_id(&out), Some("7001"), "{out:?}");
    id
}

#[tokio::test]
async fn every_season_keeps_the_poster_text_date_and_score_tmdb_gives_it_and_the_series_keeps_its_own(
) {
    let h = Harness::new().await;
    let id = night_ferry(&h).await;

    let seasons = h.seasons(id).await;
    assert_eq!(seasons.len(), 2);
    let (one, two) = (&seasons[0], &seasons[1]);
    assert_eq!((one.season, two.season), (1, 2));
    assert_eq!(one.title.as_deref(), Some("Season 1"));
    assert_eq!(two.title.as_deref(), Some("The Long Winter"));
    assert_eq!(
        one.overview.as_deref(),
        Some("Where the ferry line begins.")
    );
    assert_eq!(two.overview.as_deref(), Some("The ice comes early."));
    assert_eq!(
        (one.air_date.as_deref(), two.air_date.as_deref()),
        (Some("2017-01-05"), Some("2018-06-01"))
    );
    assert_eq!(
        (one.release_year, two.release_year),
        (Some(2017), Some(2018))
    );
    assert_eq!((one.rating, two.rating), (Some(8.4), Some(7.1)));
    assert!(
        one.poster.is_some() && two.poster.is_some() && one.poster != two.poster,
        "each season has a picture of its own"
    );
    assert_eq!(
        (one.backdrop.as_deref(), two.backdrop.as_deref()),
        (None, None),
        "TMDB has no backdrop of a season: the page shows the series' and says so"
    );
    assert_eq!(one.provider, Some(Provider::Tmdb));
    assert_eq!(one.source_type, SeasonSource::Provider);
    assert!(one.metadata_updated_at.is_some());

    // each season counts its own episodes: provider list, files on disk, watched, still to watch
    let stats = |s: &SeasonDto| {
        (
            s.stats.metadata,
            s.stats.local,
            s.stats.watched,
            s.stats.unwatched,
        )
    };
    assert_eq!(stats(one), (Some(3), 2, 1, 1));
    assert_eq!(stats(two), (Some(2), 1, 0, 1));

    // the series keeps its own text, score and pictures: no season value leaked into it
    let row = h.row(id).await;
    assert_eq!(
        row.description.as_deref(),
        Some("The story of Night Ferry.")
    );
    assert_eq!(row.rating, Some(8.3));
    assert_eq!(row.metadata_episode_count, Some(5));
    assert_eq!(row.season_count, Some(2));
    assert!(row.poster_cache_key.is_some() && row.backdrop_cache_key.is_some());
    assert_ne!(row.poster_cache_key, one.poster);
    assert_ne!(row.poster_cache_key, two.poster);
    assert_eq!(
        h.watched_flags(id).await,
        vec![(1, true)],
        "watch history is untouched"
    );

    // choosing a season is a database read: it asks no provider, so it works offline and at once
    let asked = h.provider_requests().await.len();
    for _ in 0..3 {
        h.seasons(id).await;
    }
    assert_eq!(h.provider_requests().await.len(), asked);

    // seasons are cached one by one: looking at the title again asks nobody again
    h.svc
        .refresh(id, RefreshFields::all(), false)
        .await
        .unwrap();
    assert_eq!(h.requests("/tv/7001/season/1").await.len(), 1);
    assert_eq!(h.requests("/tv/7001/season/2").await.len(), 1);
    assert_eq!(h.seasons(id).await, seasons, "and nothing changed");
}

#[tokio::test]
async fn refreshing_one_season_asks_for_that_season_only_and_touches_nothing_else() {
    let h = Harness::new().await;
    let id = night_ferry(&h).await;
    let seasons = h.seasons(id).await;
    let series = series_facts(&h.row(id).await);
    let episodes = h.episodes(id).await;
    let asked = h.provider_requests().await.len();

    // TMDB now says more about season 2
    h.replace_get(
        "/tv/7001/season/2",
        200,
        season_record(
            2,
            "The Long Winter",
            Some("The ice comes early, and stays."),
            "2018-06-02",
            7.6,
            Some("/ferry-s2-new.jpg"),
            &names("Two, revised", 2),
        ),
    )
    .await;
    let out = h.svc.season_refresh(id, 2).await.unwrap();
    assert_eq!(
        (out.season, out.updated, out.episodes_written),
        (2, true, 2)
    );

    // what was asked: season 2, and nothing else
    let new: Vec<String> = h.provider_requests().await.split_off(asked);
    assert_eq!(new, vec!["/tv/7001/season/2".to_string()]);

    let after = h.seasons(id).await;
    assert_eq!(after[0], seasons[0], "season 1 is exactly as it was");
    let two = &after[1];
    assert_eq!(
        two.overview.as_deref(),
        Some("The ice comes early, and stays.")
    );
    assert_eq!(two.air_date.as_deref(), Some("2018-06-02"));
    assert_eq!(two.rating, Some(7.6));
    assert_ne!(two.poster, seasons[1].poster, "the new picture is its own");
    assert_eq!(
        two.stats, seasons[1].stats,
        "the counters describe files and episodes, not the text"
    );

    // the episodes of season 2 are renewed; those of season 1 are not
    let now = h.episodes(id).await;
    let titles =
        |season: i64, list: &[(i64, i64, Option<String>, Option<String>)]| -> Vec<Option<String>> {
            list.iter()
                .filter(|e| e.0 == season)
                .map(|e| e.2.clone())
                .collect()
        };
    assert_eq!(titles(1, &now), titles(1, &episodes));
    assert_eq!(
        titles(2, &now),
        vec![Some("Two, revised 1".into()), Some("Two, revised 2".into())]
    );
    // the series' own record, the files and the watch history are not touched
    assert_eq!(series_facts(&h.row(id).await), series);
    assert_eq!(h.watched_flags(id).await, vec![(1, true)]);
}

#[tokio::test]
async fn a_season_refresh_that_cannot_be_answered_keeps_the_season_as_it_was() {
    let h = Harness::new().await;
    let id = night_ferry(&h).await;
    let seasons = h.seasons(id).await;
    let episodes = h.episodes(id).await;

    h.replace_get("/tv/7001/season/2", 500, json!({"status_message": "boom"}))
        .await;
    assert!(h.svc.season_refresh(id, 2).await.is_err());
    assert_eq!(h.seasons(id).await, seasons);
    assert_eq!(h.episodes(id).await, episodes);

    // a season TMDB does not have is said so, not invented
    let err = h.svc.season_refresh(id, 9).await.unwrap_err();
    assert!(err.to_string().contains("was not found"), "{err}");
    assert_eq!(h.seasons(id).await, seasons);
    assert!(h.svc.season_refresh(id, 1000).await.is_err());
}

/// A franchise on AniList: `100` (TV, 12) -> `101` (TV, 8). The first also has a movie sequel, an OVA, a
/// spin-off and a manga; the second an OVA and the same movie.
async fn mount_moon_academy(h: &Harness) {
    let first = with_relations(
        anilist_media(100, "Moon Academy", "Tsuki Gakuen", 2022, Some(12), "TV"),
        &[
            ("SEQUEL", 101, "ANIME", "TV"),
            ("SEQUEL", 300, "ANIME", "MOVIE"),
            ("SIDE_STORY", 301, "ANIME", "OVA"),
            ("SPIN_OFF", 302, "ANIME", "TV"),
            ("ADAPTATION", 400, "MANGA", "MANGA"),
        ],
    );
    let second = with_relations(
        anilist_media(
            101,
            "Moon Academy 2nd Season",
            "Tsuki Gakuen 2",
            2023,
            Some(8),
            "TV",
        ),
        &[
            ("PREQUEL", 100, "ANIME", "TV"),
            ("SEQUEL", 300, "ANIME", "MOVIE"),
            ("SIDE_STORY", 303, "ANIME", "OVA"),
        ],
    );
    h.anilist_search(vec![first.clone()]).await;
    h.anilist_details(100, first).await;
    h.anilist_details(101, second).await;
}

/// An AniList entry with its relations: `(relation, id, type, format)`.
fn with_relations(mut media: Value, edges: &[(&str, i64, &str, &str)]) -> Value {
    media["relations"] = json!({"edges": edges.iter().map(|(relation, id, kind, format)| json!({
        "relationType": relation,
        "node": {"id": id, "type": kind, "format": format, "title": {"romaji": format!("Related {id}")}}
    })).collect::<Vec<_>>()});
    media
}

async fn moon_academy(h: &Harness, local: &[(i64, i64)]) -> i64 {
    mount_moon_academy(h).await;
    let id = h.media("Moon Academy", None, Category::Anime).await;
    for (season, number) in local {
        h.episode(id, *season, *number, false).await;
    }
    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(
        matches!(&out, MatchOutcome::Matched { provider: Provider::Anilist, external_id, .. } if external_id == "100"),
        "{out:?}"
    );
    id
}

#[tokio::test]
async fn the_tv_sequels_of_an_anime_are_its_seasons_and_movies_ovas_and_spin_offs_never_are() {
    let h = Harness::without_credential().await;
    let id = moon_academy(&h, &[(1, 1), (1, 2), (2, 1), (2, 2)]).await;

    let seasons = h.seasons(id).await;
    assert_eq!(
        seasons.iter().map(|s| s.season).collect::<Vec<_>>(),
        vec![1, 2],
        "two seasons: no movie, OVA, spin-off or manga became one"
    );
    let (one, two) = (&seasons[0], &seasons[1]);
    assert_eq!(
        (one.external_id.as_deref(), one.source_type),
        (Some("100"), SeasonSource::Provider)
    );
    assert_eq!(
        (two.external_id.as_deref(), two.source_type),
        (Some("101"), SeasonSource::Sequel)
    );
    assert_eq!(two.provider, Some(Provider::Anilist));
    assert_eq!(two.title.as_deref(), Some("Moon Academy 2nd Season"));
    assert_eq!(
        two.overview.as_deref(),
        Some("About Moon Academy 2nd Season.")
    );
    assert_eq!(two.release_year, Some(2023));
    assert_eq!(two.extra.format.as_deref(), Some("TV"));
    assert!(
        one.poster.is_some() && two.poster.is_some() && one.poster != two.poster,
        "the second entry's cover is the second season's poster"
    );
    assert_eq!((two.stats.metadata, two.stats.local), (Some(8), 2));
    assert_eq!((one.stats.metadata, one.stats.local), (Some(12), 2));

    // the series now speaks for all its seasons
    let row = h.row(id).await;
    assert_eq!(row.season_count, Some(2));
    assert_eq!(row.metadata_episode_count, Some(20));
    assert_eq!(row.title, "Moon Academy", "the series keeps its own title");

    // only the entries of the chain were asked for: the movie, the OVAs and the spin-off never were
    let mut asked = h.anilist_entries_asked().await;
    asked.sort_unstable();
    asked.dedup();
    assert_eq!(asked, vec![100, 101]);
    // one library item, as ever
    let (items,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items")
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(items, 1);
}

#[tokio::test]
async fn files_beyond_what_an_entry_has_are_not_that_entrys_season() {
    let h = Harness::without_credential().await;
    // "season 2" holds an episode 13; the sequel entry has eight: it is not this season
    let id = moon_academy(&h, &[(1, 1), (2, 1), (2, 13)]).await;
    // the extents the check relies on: the highest episode each season's files carry
    let extents = {
        let mut conn = h.db.pool().acquire().await.unwrap();
        crate::metadata::apply::local_season_extents(&mut conn, id)
            .await
            .unwrap()
    };
    assert_eq!(
        extents.into_iter().collect::<Vec<_>>(),
        vec![(1, 1), (2, 13)]
    );
    let seasons = h.seasons(id).await;
    assert_eq!(
        seasons.iter().map(|s| s.season).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        seasons[1].provider, None,
        "season 2 has no entry: the page shows the series' values"
    );
    assert_eq!(seasons[1].external_id, None);
    assert_eq!(seasons[1].stats.local, 2);
    // and the totals are not claimed for a series whose seasons are not all known
    assert_eq!(h.row(id).await.metadata_episode_count, Some(12));
}

async fn hollow_bell(h: &Harness) -> i64 {
    let first = with_relations(
        anilist_media(200, "Hollow Bell", "Utsuro no Kane", 2021, Some(12), "TV"),
        &[],
    );
    h.anilist_search(vec![first.clone()]).await;
    h.anilist_details(200, first).await;
    // an entry AniList does not relate to the first: the person will say it is season 2
    h.anilist_details(
        201,
        with_relations(
            anilist_media(
                201,
                "Hollow Bell: Second Bell",
                "Utsuro no Kane 2",
                2023,
                Some(10),
                "TV",
            ),
            &[],
        ),
    )
    .await;
    let id = h.media("Hollow Bell", None, Category::Anime).await;
    for (season, number) in [(1, 1), (1, 2), (2, 1)] {
        h.episode(id, season, number, season == 1 && number == 1)
            .await;
    }
    let out = h.svc.auto_match(id, false).await.unwrap();
    assert!(out.is_matched(), "{out:?}");
    id
}

#[tokio::test]
async fn an_anime_without_season_entries_shows_the_series_and_a_chosen_entry_becomes_a_season() {
    let h = Harness::without_credential().await;
    let id = hollow_bell(&h).await;

    // nothing on AniList ties the entries together: both seasons come from the files alone
    let seasons = h.seasons(id).await;
    assert_eq!(seasons.len(), 2);
    for s in &seasons {
        assert_eq!(
            (s.provider, s.title.as_deref(), s.poster.as_deref()),
            (None, None, None)
        );
    }
    assert_eq!(seasons[1].stats.local, 1);
    let series = series_facts(&h.row(id).await);
    let one = seasons[0].clone();

    let out = h.svc.season_match_set(id, 2, " 201 ").await.unwrap();
    assert_eq!((out.season, out.updated), (2, true));
    let seasons = h.seasons(id).await;
    assert_eq!(seasons[0], one, "season 1 is not touched");
    let two = &seasons[1];
    assert_eq!(
        (two.external_id.as_deref(), two.source_type, two.provider),
        (Some("201"), SeasonSource::Manual, Some(Provider::Anilist))
    );
    assert_eq!(two.title.as_deref(), Some("Hollow Bell: Second Bell"));
    assert_eq!(
        two.overview.as_deref(),
        Some("About Hollow Bell: Second Bell.")
    );
    assert!(two.poster.is_some());
    assert_eq!(
        two.stats.local, 1,
        "the files of the season are the same files"
    );
    assert_eq!(
        series_facts(&h.row(id).await),
        series,
        "the series is not touched"
    );

    // an automatic refresh of the title keeps the person's choice
    h.svc.refresh(id, RefreshFields::all(), true).await.unwrap();
    let again = h.seasons(id).await;
    assert_eq!(
        (again[1].external_id.as_deref(), again[1].source_type),
        (Some("201"), SeasonSource::Manual)
    );
    assert_eq!(again[1].overview, two.overview);

    // taking it back returns the season to the series' values
    h.svc.season_match_clear(id, 2).await.unwrap();
    let cleared = h.seasons(id).await;
    assert_eq!(cleared[1].provider, None);
    assert_eq!(cleared[1].title, None);
    assert_eq!(cleared[1].stats.local, 1);
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM seasons WHERE media_item_id = ?")
        .bind(id)
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn a_chosen_season_beats_the_one_found_automatically_and_the_automatic_one_returns_when_it_is_taken_back(
) {
    let h = Harness::without_credential().await;
    let id = moon_academy(&h, &[(1, 1), (2, 1)]).await;
    h.anilist_details(
        555,
        with_relations(
            anilist_media(
                555,
                "Moon Academy: Redo",
                "Tsuki Gakuen Redo",
                2024,
                Some(6),
                "TV",
            ),
            &[],
        ),
    )
    .await;
    assert_eq!(h.seasons(id).await[1].external_id.as_deref(), Some("101"));

    h.svc.season_match_set(id, 2, "555").await.unwrap();
    let chosen = h.seasons(id).await;
    assert_eq!(
        (chosen[1].external_id.as_deref(), chosen[1].source_type),
        (Some("555"), SeasonSource::Manual)
    );
    assert_eq!(
        chosen[1].title.as_deref(),
        Some("Moon Academy: Redo"),
        "nothing of the entry it replaced survives: no mixed descriptions or pictures"
    );

    // a refresh of the whole title, and of that season, do not undo the choice
    h.svc.refresh(id, RefreshFields::all(), true).await.unwrap();
    h.svc.season_refresh(id, 2).await.unwrap();
    let kept = h.seasons(id).await;
    assert_eq!(
        (kept[1].external_id.as_deref(), kept[1].source_type),
        (Some("555"), SeasonSource::Manual)
    );
    assert_eq!(kept[0].external_id.as_deref(), Some("100"));

    h.svc.season_match_clear(id, 2).await.unwrap();
    let back = h.seasons(id).await;
    assert_eq!(
        (back[1].external_id.as_deref(), back[1].source_type),
        (Some("101"), SeasonSource::Sequel),
        "the sequel found through AniList's relations is the season again"
    );
}

#[tokio::test]
async fn refreshing_a_sequel_season_asks_for_its_entry_only() {
    let h = Harness::without_credential().await;
    let id = moon_academy(&h, &[(1, 1), (2, 1)]).await;
    let seasons = h.seasons(id).await;
    let series = series_facts(&h.row(id).await);
    let before = h.anilist_entries_asked().await.len();

    let mut newer = with_relations(
        anilist_media(
            101,
            "Moon Academy 2nd Season",
            "Tsuki Gakuen 2",
            2023,
            Some(8),
            "TV",
        ),
        &[("PREQUEL", 100, "ANIME", "TV")],
    );
    newer["description"] = json!("The second term, rewritten.");
    h.replace_anilist_details(101, newer).await;

    let out = h.svc.season_refresh(id, 2).await.unwrap();
    assert!(out.updated);
    assert_eq!(h.anilist_entries_asked().await.split_off(before), vec![101]);
    let after = h.seasons(id).await;
    assert_eq!(after[0], seasons[0]);
    assert_eq!(
        after[1].overview.as_deref(),
        Some("The second term, rewritten.")
    );
    assert_eq!(series_facts(&h.row(id).await), series);

    // the single season of the first entry has nothing of its own to refresh but the title
    let err = h.svc.season_refresh(id, 7).await.unwrap_err();
    assert!(err.to_string().contains("no entry"), "{err}");
}

#[tokio::test]
async fn seasons_cannot_be_chosen_for_what_has_none_and_a_provider_that_is_down_changes_nothing() {
    let h = Harness::new().await;
    // a movie and a TMDB series have no AniList seasons to choose
    let movie = h.media("The Matrix", Some(1999), Category::Movie).await;
    h.set_matched(movie, Provider::Tmdb, "603").await;
    assert!(h.svc.season_match_set(movie, 1, "1").await.is_err());
    assert!(h.svc.season_refresh(movie, 1).await.is_err());
    let series = h.media("Mr Robot", Some(2015), Category::Series).await;
    assert!(h.svc.season_match_set(series, 2, "1").await.is_err());
    assert!(h.svc.season_candidates(series, 2, None).await.is_err());
    // a title that was never matched has no seasons to refresh
    assert!(h.svc.season_refresh(series, 1).await.is_err());
    let anime = h.media("Hollow Bell", None, Category::Anime).await;
    assert!(h.svc.season_match_set(anime, 1000, "201").await.is_err());

    let down = Harness::unreachable().await;
    let id = down.media("Hollow Bell", None, Category::Anime).await;
    down.set_matched(id, Provider::Anilist, "200").await;
    down.episode(id, 1, 1, false).await;
    let err = down.svc.season_match_set(id, 2, "201").await.unwrap_err();
    assert!(refresh_was_deferred(&err), "{err}");
    assert!(down.seasons(id).await.iter().all(|s| s.provider.is_none()));
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM seasons")
        .fetch_one(down.db.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0, "nothing was written");
}

#[tokio::test]
async fn the_search_for_a_season_offers_every_format_of_the_entry() {
    let h = Harness::without_credential().await;
    let id = h.media("Hollow Bell", None, Category::Anime).await;
    h.anilist_search(vec![
        anilist_media(
            201,
            "Hollow Bell: Second Bell",
            "Utsuro no Kane 2",
            2023,
            Some(10),
            "TV",
        ),
        anilist_media(
            210,
            "Hollow Bell: Night Bell",
            "Utsuro no Kane OVA",
            2023,
            Some(1),
            "OVA",
        ),
    ])
    .await;
    let found = h
        .svc
        .season_candidates(id, 2, Some("Hollow Bell".into()))
        .await
        .unwrap();
    assert_eq!(found.provider, Provider::Anilist);
    let ids: Vec<&str> = found
        .candidates
        .iter()
        .map(|c| c.external_id.as_str())
        .collect();
    assert!(ids.contains(&"201") && ids.contains(&"210"), "{ids:?}");
}

#[tokio::test]
async fn forgetting_the_match_forgets_the_seasons_with_it_but_never_the_files_or_the_history() {
    let h = Harness::without_credential().await;
    let id = moon_academy(&h, &[(1, 1), (2, 1)]).await;
    h.svc.season_match_set(id, 2, "100").await.unwrap();
    h.svc.reset_match(id).await.unwrap();
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM seasons WHERE media_item_id = ?")
        .bind(id)
        .fetch_one(h.db.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let seasons = h.seasons(id).await;
    assert_eq!(
        seasons.len(),
        2,
        "the seasons the files make are still listed"
    );
    assert!(seasons
        .iter()
        .all(|s| s.provider.is_none() && s.stats.local == 1));
}
