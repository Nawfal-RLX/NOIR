//! HTTP plumbing shared by every external provider.
//!
//! One [`HttpCore`] exists per host family (TMDB API, AniList, image CDN) and
//! provides, in this order for every request:
//!
//! 1. an **offline circuit breaker** - after a few consecutive transport
//!    failures requests fail immediately (without touching the network) until a
//!    cool-down passes, then a single probe request decides whether to resume;
//! 2. a **token-bucket rate limiter** - sustained rate plus a small burst, so a
//!    large library scan can never produce an uncontrolled burst of requests;
//! 3. a **bound on concurrent requests**;
//! 4. a **per-request timeout** and **controlled retries** with exponential
//!    backoff and jitter for transport errors, `5xx` and `429` (honouring
//!    `Retry-After`).
//!
//! Secrets travel in query strings (TMDB v3) or headers. Neither the request URL
//! nor headers are ever logged or put into an error message.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::{header, Client, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;
use tracing::{debug, warn};

use crate::errors::{NoirError, Result};
use crate::util::now_secs;

#[derive(Debug, Clone)]
pub struct HttpConfig {
    /// Name shown to the user in error messages (`TMDB`, `AniList`, ...).
    pub provider: &'static str,
    /// Sustained request rate. `0` disables throttling.
    pub requests_per_second: f64,
    pub burst: u32,
    pub max_in_flight: usize,
    /// Total tries per request, the first one included.
    pub max_attempts: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// Longest `Retry-After` that is waited out (longer ones become an error).
    pub max_retry_after: Duration,
    pub timeout: Duration,
    pub connect_timeout: Duration,
    /// Largest response body that is read. Anything bigger is refused while it
    /// streams in, so a broken or hostile server cannot exhaust memory.
    pub max_body_bytes: u64,
    /// Consecutive transport failures that open the breaker.
    pub offline_after_failures: u32,
    pub offline_cooldown: Duration,
    pub max_offline_cooldown: Duration,
    pub user_agent: String,
    /// Keep the breaker (and the notion of "reachable") per host. Image servers are many and
    /// independent - TMDB's CDN, AniList's, the streaming sites behind AniList's thumbnails -
    /// so one that does not answer must not stop the pictures of the others.
    pub per_host: bool,
}

fn user_agent() -> String {
    format!(
        "NOIR/{} (+https://github.com/noir-app/noir)",
        env!("CARGO_PKG_VERSION")
    )
}

impl HttpConfig {
    /// TMDB allows far more, but there is no reason to get close to it.
    pub fn tmdb() -> Self {
        Self {
            provider: "TMDB",
            requests_per_second: 8.0,
            burst: 8,
            max_in_flight: 4,
            max_attempts: 4,
            base_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(20),
            max_retry_after: Duration::from_secs(30),
            timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(8),
            max_body_bytes: 8 * 1024 * 1024,
            offline_after_failures: 3,
            offline_cooldown: Duration::from_secs(15),
            max_offline_cooldown: Duration::from_secs(300),
            user_agent: user_agent(),
            per_host: false,
        }
    }

    /// AniList documents 90 requests a minute (30 while the API is degraded).
    pub fn anilist() -> Self {
        Self {
            provider: "AniList",
            requests_per_second: 0.8,
            burst: 3,
            max_in_flight: 2,
            max_retry_after: Duration::from_secs(90),
            ..Self::tmdb()
        }
    }

    /// Artwork hosts (TMDB / AniList CDNs).
    pub fn images(concurrency: usize) -> Self {
        Self {
            provider: "the image server",
            requests_per_second: 20.0,
            burst: 10,
            max_in_flight: concurrency.max(1),
            max_attempts: 3,
            timeout: Duration::from_secs(30),
            max_body_bytes: 25 * 1024 * 1024,
            per_host: true,
            ..Self::tmdb()
        }
    }
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: StatusCode,
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub content_type: Option<String>,
}

impl HttpResponse {
    pub fn is_not_found(&self) -> bool {
        self.status == StatusCode::NOT_FOUND
    }

    pub fn is_not_modified(&self) -> bool {
        self.status == StatusCode::NOT_MODIFIED
    }

    /// Parses the body. The error never contains the body itself.
    pub fn json<T: DeserializeOwned>(&self, provider: &str) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|e| NoirError::Provider {
            provider: provider.to_string(),
            detail: format!("the response could not be understood ({e})"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reachability {
    /// Nothing has been attempted yet, or too few attempts have failed to say.
    Unknown,
    Online,
    /// The breaker opened and no request has got through since.
    Offline,
}

struct Health {
    consecutive_failures: u32,
    offline_until: Option<Instant>,
    cooldown: Duration,
    last_ok: bool,
    ever_contacted: bool,
    last_error: Option<String>,
    last_success_at: Option<i64>,
}

struct LimiterState {
    tokens: f64,
    last: Instant,
    paused_until: Option<Instant>,
}

pub struct HttpCore {
    client: Client,
    cfg: HttpConfig,
    limiter: Mutex<LimiterState>,
    in_flight: Semaphore,
    /// By host when `cfg.per_host`, otherwise a single entry under the empty name.
    health: Mutex<HashMap<String, Health>>,
}

impl Health {
    fn new(cooldown: Duration) -> Self {
        Self {
            consecutive_failures: 0,
            offline_until: None,
            cooldown,
            last_ok: false,
            ever_contacted: false,
            last_error: None,
            last_success_at: None,
        }
    }
}

impl HttpCore {
    pub fn new(cfg: HttpConfig) -> Result<Self> {
        let client = Client::builder()
            .user_agent(cfg.user_agent.clone())
            .timeout(cfg.timeout)
            .connect_timeout(cfg.connect_timeout)
            .redirect(reqwest::redirect::Policy::limited(4))
            .build()
            .map_err(|e| {
                NoirError::other(format!(
                    "cannot create the HTTP client: {}",
                    e.without_url()
                ))
            })?;
        Ok(Self {
            client,
            limiter: Mutex::new(LimiterState {
                tokens: cfg.burst.max(1) as f64,
                last: Instant::now(),
                paused_until: None,
            }),
            in_flight: Semaphore::new(cfg.max_in_flight.max(1)),
            health: Mutex::new(HashMap::new()),
            cfg,
        })
    }

    pub fn provider(&self) -> &'static str {
        self.cfg.provider
    }

    /// Whether the provider answers. With per-host health, one host answering is enough to be
    /// online, and it takes every host that was tried failing to be offline.
    pub fn reachability(&self) -> Reachability {
        let map = self.health.lock().unwrap();
        let tried: Vec<&Health> = map.values().filter(|h| h.ever_contacted).collect();
        if tried.is_empty() {
            Reachability::Unknown
        } else if tried.iter().any(|h| h.last_ok) {
            Reachability::Online
        } else if tried
            .iter()
            .all(|h| h.consecutive_failures >= self.cfg.offline_after_failures)
        {
            // The breaker opened and nothing has got through since. The cool-down only says
            // when the next request may try again; it does not say the network is back. Staying
            // offline here is what keeps the indicator up while the network is down, and what
            // lets the periodic re-check (which only runs while offline) find the way back.
            Reachability::Offline
        } else {
            // contacted and the last outcome was a failure, but too few of them to call it offline
            Reachability::Unknown
        }
    }

    pub fn last_error(&self) -> Option<String> {
        let map = self.health.lock().unwrap();
        map.values().find_map(|h| h.last_error.clone())
    }

    pub fn last_success_at(&self) -> Option<i64> {
        let map = self.health.lock().unwrap();
        map.values().filter_map(|h| h.last_success_at).max()
    }

    /// Forgets that the provider was unreachable (the network came back, the
    /// user pressed "Retry").
    pub fn reset_offline(&self) {
        let mut map = self.health.lock().unwrap();
        for h in map.values_mut() {
            h.offline_until = None;
            h.consecutive_failures = 0;
            h.cooldown = self.cfg.offline_cooldown;
        }
    }

    /// The name health is kept under for the request `build` makes: its host when the
    /// configuration says so, otherwise the one shared name.
    fn scope<F>(&self, build: &F) -> String
    where
        F: Fn(&Client) -> RequestBuilder,
    {
        if !self.cfg.per_host {
            return String::new();
        }
        // host and, when it is not the protocol's own, port: two ports are two servers
        build(&self.client)
            .build()
            .ok()
            .and_then(|r| {
                let url = r.url();
                let host = url.host_str()?.to_ascii_lowercase();
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host,
                })
            })
            .unwrap_or_default()
    }

    fn offline_error(&self, scope: &str) -> NoirError {
        if self.cfg.per_host && !scope.is_empty() {
            // one host is not answering: that is that host's trouble, not the network's
            NoirError::Network {
                provider: self.cfg.provider.to_string(),
                detail: format!("{scope} is not answering; it is tried again shortly"),
            }
        } else {
            NoirError::Offline {
                provider: self.cfg.provider.to_string(),
            }
        }
    }

    /// `Ok(true)` when the breaker is half open and this request is the probe.
    fn gate(&self, scope: &str) -> Result<bool> {
        let map = self.health.lock().unwrap();
        let Some(h) = map.get(scope) else {
            return Ok(false);
        };
        if let Some(until) = h.offline_until {
            if until > Instant::now() {
                return Err(self.offline_error(scope));
            }
        }
        Ok(h.consecutive_failures >= self.cfg.offline_after_failures)
    }

    fn record_reachable(&self, scope: &str) {
        let mut map = self.health.lock().unwrap();
        let h = map
            .entry(scope.to_string())
            .or_insert_with(|| Health::new(self.cfg.offline_cooldown));
        h.consecutive_failures = 0;
        h.offline_until = None;
        h.cooldown = self.cfg.offline_cooldown;
        h.last_ok = true;
        h.ever_contacted = true;
        h.last_error = None;
        h.last_success_at = Some(now_secs());
    }

    /// Returns true when this failure opened (or re-opened) the breaker.
    fn record_failure(&self, scope: &str, detail: String) -> bool {
        let mut map = self.health.lock().unwrap();
        let h = map
            .entry(scope.to_string())
            .or_insert_with(|| Health::new(self.cfg.offline_cooldown));
        h.consecutive_failures += 1;
        h.last_ok = false;
        h.ever_contacted = true;
        h.last_error = Some(detail);
        if h.consecutive_failures >= self.cfg.offline_after_failures {
            h.offline_until = Some(Instant::now() + h.cooldown);
            h.cooldown = (h.cooldown * 2).min(self.cfg.max_offline_cooldown);
            true
        } else {
            false
        }
    }

    async fn acquire_token(&self) {
        if self.cfg.requests_per_second <= 0.0 {
            return;
        }
        let capacity = self.cfg.burst.max(1) as f64;
        loop {
            let wait = {
                let mut s = self.limiter.lock().unwrap();
                let now = Instant::now();
                match s.paused_until {
                    Some(p) if p > now => Some(p - now),
                    _ => {
                        s.paused_until = None;
                        let elapsed = now.duration_since(s.last).as_secs_f64();
                        s.tokens =
                            (s.tokens + elapsed * self.cfg.requests_per_second).min(capacity);
                        s.last = now;
                        if s.tokens >= 1.0 {
                            s.tokens -= 1.0;
                            None
                        } else {
                            Some(Duration::from_secs_f64(
                                (1.0 - s.tokens) / self.cfg.requests_per_second,
                            ))
                        }
                    }
                }
            };
            match wait {
                None => return,
                Some(d) => tokio::time::sleep(d).await,
            }
        }
    }

    /// The provider asked us to slow down: nothing leaves before `d` has passed.
    fn pause_requests(&self, d: Duration) {
        let mut s = self.limiter.lock().unwrap();
        let until = Instant::now() + d;
        if s.paused_until.map(|p| p < until).unwrap_or(true) {
            s.paused_until = Some(until);
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let exp = self.cfg.base_backoff.saturating_mul(
            1u32.checked_shl(attempt.saturating_sub(1))
                .unwrap_or(u32::MAX),
        );
        let capped = exp.min(self.cfg.max_backoff);
        // "equal jitter": between half and the full delay
        let jitter = 0.5 + fastrand::f64() * 0.5;
        capped.mul_f64(jitter)
    }

    /// Sends the request built by `build` (called once per attempt, so bodies and
    /// credentials are rebuilt each time).
    ///
    /// Returns every `2xx`, `304` and `404` response; other statuses become
    /// errors after the retry policy has run its course.
    pub async fn execute<F>(&self, build: F) -> Result<HttpResponse>
    where
        F: Fn(&Client) -> RequestBuilder,
    {
        let scope = self.scope(&build);
        let probe = self.gate(&scope)?;
        let attempts = if probe {
            1
        } else {
            self.cfg.max_attempts.max(1)
        };
        let mut last_err: Option<NoirError> = None;

        for attempt in 1..=attempts {
            self.acquire_token().await;
            let _permit = self
                .in_flight
                .acquire()
                .await
                .map_err(|_| NoirError::other("the HTTP client was shut down"))?;
            let started = Instant::now();

            let request = build(&self.client);
            let response = match request.send().await {
                Ok(r) => r,
                Err(e) => {
                    if e.is_builder() {
                        return Err(NoirError::other(format!(
                            "{}: the request could not be built ({})",
                            self.cfg.provider,
                            e.without_url()
                        )));
                    }
                    let detail = describe_transport_error(e);
                    debug!(
                        provider = self.cfg.provider,
                        attempt, "transport failure: {detail}"
                    );
                    if self.record_failure(&scope, detail.clone()) {
                        warn!(
                            provider = self.cfg.provider,
                            "provider unreachable; pausing requests"
                        );
                        return Err(self.offline_error(&scope));
                    }
                    last_err = Some(NoirError::Network {
                        provider: self.cfg.provider.to_string(),
                        detail,
                    });
                    if attempt < attempts {
                        drop(_permit);
                        tokio::time::sleep(self.backoff(attempt)).await;
                    }
                    continue;
                }
            };

            let status = response.status();
            let retry_after = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_retry_after);
            let etag = response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let content_type = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let body = match read_body(response, self.cfg.max_body_bytes).await {
                Ok(b) => b,
                Err(BodyFailure::TooLarge) => {
                    // the server did answer, so it is reachable; repeating will not shrink it
                    self.record_reachable(&scope);
                    return Err(NoirError::Provider {
                        provider: self.cfg.provider.to_string(),
                        detail: format!(
                            "the response is larger than the allowed {} MB",
                            (self.cfg.max_body_bytes / (1024 * 1024)).max(1)
                        ),
                    });
                }
                Err(BodyFailure::Transport(detail)) => {
                    if self.record_failure(&scope, detail.clone()) {
                        return Err(self.offline_error(&scope));
                    }
                    last_err = Some(NoirError::Network {
                        provider: self.cfg.provider.to_string(),
                        detail,
                    });
                    if attempt < attempts {
                        drop(_permit);
                        tokio::time::sleep(self.backoff(attempt)).await;
                    }
                    continue;
                }
            };
            // Any HTTP answer proves the provider is reachable.
            self.record_reachable(&scope);
            debug!(
                provider = self.cfg.provider,
                status = status.as_u16(),
                attempt,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "response"
            );

            if status.is_success()
                || status == StatusCode::NOT_MODIFIED
                || status == StatusCode::NOT_FOUND
            {
                return Ok(HttpResponse {
                    status,
                    body,
                    etag,
                    content_type,
                });
            }
            if status == StatusCode::UNAUTHORIZED {
                return Err(NoirError::InvalidCredentials {
                    provider: self.cfg.provider.to_string(),
                });
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = retry_after.unwrap_or_else(|| self.backoff(attempt));
                if wait > self.cfg.max_retry_after {
                    self.pause_requests(self.cfg.max_retry_after);
                    return Err(NoirError::RateLimited {
                        provider: self.cfg.provider.to_string(),
                        retry_after_secs: wait.as_secs().max(1),
                    });
                }
                self.pause_requests(wait);
                last_err = Some(NoirError::RateLimited {
                    provider: self.cfg.provider.to_string(),
                    retry_after_secs: wait.as_secs().max(1),
                });
                // the limiter holds every request back until the pause is over
                continue;
            }
            if status.is_server_error() {
                last_err = Some(NoirError::Provider {
                    provider: self.cfg.provider.to_string(),
                    detail: format!("the server answered HTTP {}", status.as_u16()),
                });
                if attempt < attempts {
                    drop(_permit);
                    tokio::time::sleep(
                        retry_after
                            .map(|d| d.min(self.cfg.max_retry_after))
                            .unwrap_or_else(|| self.backoff(attempt)),
                    )
                    .await;
                }
                continue;
            }
            // Other 4xx: the request itself is wrong; repeating it will not help.
            return Err(NoirError::Provider {
                provider: self.cfg.provider.to_string(),
                detail: format!("HTTP {}{}", status.as_u16(), provider_message(&body)),
            });
        }
        Err(last_err.unwrap_or_else(|| NoirError::other("the request failed")))
    }
}

enum BodyFailure {
    TooLarge,
    Transport(String),
}

/// Reads the body chunk by chunk and gives up as soon as it outgrows `cap`
/// (a declared `Content-Length` over the cap is refused before any byte is read).
async fn read_body(
    mut response: reqwest::Response,
    cap: u64,
) -> std::result::Result<Vec<u8>, BodyFailure> {
    if response.content_length().is_some_and(|len| len > cap) {
        return Err(BodyFailure::TooLarge);
    }
    let mut body: Vec<u8> =
        Vec::with_capacity(response.content_length().unwrap_or(0).min(cap).min(1 << 20) as usize);
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() as u64 + chunk.len() as u64 > cap {
                    return Err(BodyFailure::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(e) => return Err(BodyFailure::Transport(describe_transport_error(e))),
        }
    }
}

/// `Retry-After` is either a number of seconds or an HTTP date.
fn parse_retry_after(v: &str) -> Option<Duration> {
    let v = v.trim();
    if let Ok(secs) = v.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let when = httpdate::parse_http_date(v).ok()?;
    Some(
        when.duration_since(std::time::SystemTime::now())
            .unwrap_or_default(),
    )
}

/// A short, safe excerpt of the provider's own error message (TMDB and AniList
/// both send JSON with a human readable message), prefixed with `: `.
fn provider_message(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return String::new();
    };
    let msg = v
        .get("status_message")
        .or_else(|| v.get("message"))
        .or_else(|| v.pointer("/errors/0/message"))
        .and_then(|m| m.as_str());
    match msg {
        Some(m) if !m.is_empty() => format!(": {}", m.chars().take(160).collect::<String>()),
        _ => String::new(),
    }
}

/// Transport errors rendered without the request URL (which carries the API key).
fn describe_transport_error(e: reqwest::Error) -> String {
    let kind = if e.is_timeout() {
        "the request timed out"
    } else if e.is_connect() {
        "could not connect"
    } else if e.is_body() || e.is_decode() {
        "the connection was interrupted"
    } else {
        "the request failed"
    };
    let e = e.without_url();
    // the source chain usually holds the useful part ("dns error", "connection refused")
    let mut detail = String::new();
    let mut src: Option<&dyn std::error::Error> = std::error::Error::source(&e);
    while let Some(s) = src {
        detail = s.to_string();
        src = s.source();
    }
    if detail.is_empty() {
        kind.to_string()
    } else {
        format!("{kind} ({detail})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fast(provider: &'static str) -> HttpConfig {
        HttpConfig {
            provider,
            requests_per_second: 0.0,
            burst: 100,
            max_in_flight: 8,
            max_attempts: 4,
            base_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(40),
            max_retry_after: Duration::from_millis(300),
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_millis(500),
            max_body_bytes: 64 * 1024,
            offline_after_failures: 2,
            offline_cooldown: Duration::from_millis(250),
            max_offline_cooldown: Duration::from_secs(2),
            user_agent: "noir-test".into(),
            per_host: false,
        }
    }

    fn closed_port_url() -> (String, u16) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        (format!("http://127.0.0.1:{port}"), port)
    }

    #[tokio::test]
    async fn retries_server_errors_with_backoff_and_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(2)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .with_priority(2)
            .mount(&server)
            .await;
        let core = HttpCore::new(fast("Test")).unwrap();
        let url = format!("{}/x", server.uri());
        let resp = core.execute(|c| c.get(&url)).await.unwrap();
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        assert_eq!(core.reachability(), Reachability::Online);
    }

    #[tokio::test]
    async fn gives_up_after_the_configured_number_of_attempts() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let core = HttpCore::new(fast("Test")).unwrap();
        let url = format!("{}/x", server.uri());
        let err = core.execute(|c| c.get(&url)).await.unwrap_err();
        assert!(matches!(err, NoirError::Provider { .. }), "{err:?}");
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
        // a server error is not a network outage
        assert_eq!(core.reachability(), Reachability::Online);
    }

    #[tokio::test]
    async fn waits_out_retry_after_but_never_longer_than_the_cap() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .with_priority(2)
            .mount(&server)
            .await;
        let mut cfg = fast("Test");
        cfg.requests_per_second = 1000.0; // exercise the limiter path as well
        cfg.max_retry_after = Duration::from_secs(2);
        let core = HttpCore::new(cfg).unwrap();
        let url = format!("{}/x", server.uri());
        let started = Instant::now();
        let resp = core.execute(|c| c.get(&url)).await.unwrap();
        assert_eq!(resp.status, StatusCode::OK);
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "Retry-After was ignored: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn an_excessive_retry_after_becomes_a_rate_limit_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "3600"))
            .mount(&server)
            .await;
        let core = HttpCore::new(fast("Test")).unwrap();
        let url = format!("{}/x", server.uri());
        let started = Instant::now();
        match core.execute(|c| c.get(&url)).await.unwrap_err() {
            NoirError::RateLimited {
                retry_after_secs, ..
            } => assert_eq!(retry_after_secs, 3600),
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn client_errors_are_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/missing"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/bad"))
            .respond_with(
                ResponseTemplate::new(422)
                    .set_body_json(serde_json::json!({"status_message": "query must be provided"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/denied"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let core = HttpCore::new(fast("Test")).unwrap();

        let r = core
            .execute(|c| c.get(format!("{}/missing", server.uri())))
            .await
            .unwrap();
        assert!(r.is_not_found());
        match core
            .execute(|c| c.get(format!("{}/bad", server.uri())))
            .await
            .unwrap_err()
        {
            NoirError::Provider { detail, .. } => assert!(
                detail.contains("422") && detail.contains("query must be provided"),
                "{detail}"
            ),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            core.execute(|c| c.get(format!("{}/denied", server.uri())))
                .await
                .unwrap_err(),
            NoirError::InvalidCredentials { .. }
        ));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            3,
            "one request each"
        );
    }

    #[tokio::test]
    async fn the_breaker_opens_fails_fast_and_recovers_when_the_provider_returns() {
        let (base, port) = closed_port_url();
        let core = HttpCore::new(fast("Test")).unwrap();
        assert_eq!(core.reachability(), Reachability::Unknown);

        // refused connections: the first request exhausts the failure budget
        let err = core
            .execute(|c| c.get(format!("{base}/x")))
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::Offline { .. }), "{err:?}");
        assert_eq!(core.reachability(), Reachability::Offline);
        assert!(core.last_error().is_some());

        // ... and the next ones do not even try
        let started = Instant::now();
        for _ in 0..5 {
            assert!(matches!(
                core.execute(|c| c.get(format!("{base}/x")))
                    .await
                    .unwrap_err(),
                NoirError::Offline { .. }
            ));
        }
        assert!(started.elapsed() < Duration::from_millis(100));

        // the provider comes back on the same address; after the cool-down the probe succeeds
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("port still free");
        let server = MockServer::builder().listener(listener).start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let resp = core.execute(|c| c.get(format!("{base}/x"))).await.unwrap();
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(core.reachability(), Reachability::Online);
        assert!(core.last_success_at().is_some());
    }

    /// The cool-down only decides when the next request may try again. While nothing has got
    /// through, the provider is still offline: if the state lapsed to "unknown" when the
    /// cool-down ended, the offline indicator would vanish with the network still down, and
    /// the periodic re-check (which runs only while offline) would never run again.
    #[tokio::test]
    async fn the_offline_state_outlasts_the_cool_down_until_a_request_gets_through() {
        let (base, port) = closed_port_url();
        let core = HttpCore::new(fast("Test")).unwrap();
        let _ = core.execute(|c| c.get(format!("{base}/x"))).await;
        assert_eq!(core.reachability(), Reachability::Offline);

        tokio::time::sleep(Duration::from_millis(400)).await; // the 250 ms cool-down is over
        assert_eq!(
            core.reachability(),
            Reachability::Offline,
            "nothing has got through since"
        );

        // a failed attempt in the half-open state changes nothing
        let _ = core.execute(|c| c.get(format!("{base}/x"))).await;
        assert_eq!(core.reachability(), Reachability::Offline);

        // the provider returns: the first request that gets through ends it
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("port still free");
        let server = MockServer::builder().listener(listener).start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        tokio::time::sleep(Duration::from_millis(600)).await; // the doubled cool-down
        core.execute(|c| c.get(format!("{base}/x"))).await.unwrap();
        assert_eq!(core.reachability(), Reachability::Online);
    }

    #[tokio::test]
    async fn a_failed_probe_extends_the_cool_down() {
        let (base, _port) = closed_port_url();
        let core = HttpCore::new(fast("Test")).unwrap();
        let _ = core.execute(|c| c.get(format!("{base}/x"))).await;
        tokio::time::sleep(Duration::from_millis(300)).await; // cool-down over -> half open
        let before = Instant::now();
        let err = core
            .execute(|c| c.get(format!("{base}/x")))
            .await
            .unwrap_err();
        assert!(matches!(err, NoirError::Offline { .. }));
        // one probe only (no retries while half open): quick, and the breaker is shut again
        assert!(before.elapsed() < Duration::from_millis(400));
        assert!(matches!(
            core.execute(|c| c.get(format!("{base}/x")))
                .await
                .unwrap_err(),
            NoirError::Offline { .. }
        ));
        core.reset_offline();
        assert_ne!(core.reachability(), Reachability::Offline);
    }

    #[tokio::test]
    async fn credentials_in_the_url_never_reach_errors() {
        let (base, _) = closed_port_url();
        let mut cfg = fast("Test");
        cfg.offline_after_failures = 10; // keep it a plain network error
        cfg.max_attempts = 2;
        let core = HttpCore::new(cfg).unwrap();
        let err = core
            .execute(|c| {
                c.get(format!("{base}/3/search/tv"))
                    .query(&[("api_key", "SUPER-SECRET-KEY"), ("query", "x")])
            })
            .await
            .unwrap_err();
        let shown = format!("{err} / {err:?}");
        assert!(!shown.contains("SUPER-SECRET-KEY"), "{shown}");
        assert!(matches!(err, NoirError::Network { .. }));
        assert!(!core.last_error().unwrap().contains("SUPER-SECRET-KEY"));
    }

    #[tokio::test]
    async fn the_rate_limiter_spaces_requests_after_the_burst() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let mut cfg = fast("Test");
        cfg.requests_per_second = 20.0; // one every 50 ms
        cfg.burst = 1;
        let core = HttpCore::new(cfg).unwrap();
        let url = format!("{}/x", server.uri());
        let started = Instant::now();
        for _ in 0..6 {
            core.execute(|c| c.get(&url)).await.unwrap();
        }
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(230),
            "no throttling happened: {took:?}"
        );
        assert!(took < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_concurrent_flood_is_still_throttled() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let mut cfg = fast("Test");
        cfg.requests_per_second = 25.0;
        cfg.burst = 2;
        let core = std::sync::Arc::new(HttpCore::new(cfg).unwrap());
        let url = format!("{}/x", server.uri());
        let started = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..10 {
            let core = core.clone();
            let url = url.clone();
            tasks.push(tokio::spawn(async move {
                core.execute(|c| c.get(&url)).await.map(|r| r.status)
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap().unwrap(), StatusCode::OK);
        }
        // 10 requests, 2 immediately, the other 8 at 25/s => at least ~0.3 s
        assert!(
            started.elapsed() >= Duration::from_millis(280),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn parses_both_forms_of_retry_after() {
        assert_eq!(parse_retry_after("7"), Some(Duration::from_secs(7)));
        assert_eq!(parse_retry_after(" 0 "), Some(Duration::ZERO));
        assert!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT").is_some());
        assert_eq!(parse_retry_after("soon"), None);
    }

    #[tokio::test]
    async fn oversized_bodies_are_refused_without_retrying() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/big"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7u8; 100 * 1024]))
            .expect(1) // not retried: a retry cannot make the body smaller
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/ok"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7u8; 60 * 1024]))
            .mount(&server)
            .await;
        let core = HttpCore::new(fast("Test")).unwrap();
        let url = format!("{}/big", server.uri());
        let err = core.execute(|c| c.get(&url)).await.unwrap_err();
        match err {
            NoirError::Provider { detail, .. } => {
                assert!(detail.contains("larger than"), "{detail}")
            }
            other => panic!("{other:?}"),
        }
        let url = format!("{}/ok", server.uri());
        let ok = core.execute(|c| c.get(&url)).await.unwrap();
        assert_eq!(ok.body.len(), 60 * 1024);
        assert_eq!(
            core.reachability(),
            Reachability::Online,
            "an oversized answer is not an outage"
        );
    }

    #[test]
    fn provider_messages_are_short_and_optional() {
        assert_eq!(
            provider_message(br#"{"status_message":"Invalid id"}"#),
            ": Invalid id"
        );
        assert_eq!(
            provider_message(br#"{"errors":[{"message":"Not Found."}]}"#),
            ": Not Found."
        );
        assert_eq!(provider_message(b"<html>nope</html>"), "");
        let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(500));
        assert!(provider_message(long.as_bytes()).len() <= 164);
    }

    #[test]
    fn backoff_grows_and_stays_within_bounds() {
        let core = HttpCore::new(fast("Test")).unwrap();
        for attempt in 1..=10 {
            let d = core.backoff(attempt);
            assert!(d <= Duration::from_millis(40), "{d:?}");
            assert!(d >= Duration::from_millis(2));
        }
        // the first delay is never longer than the base
        assert!(core.backoff(1) <= Duration::from_millis(5));
    }
}
