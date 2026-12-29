//! Headless HTTP front for the NOIR engine.
//!
//! `noir-devserver` runs the very same [`Engine`] as the desktop application and
//! speaks the same command protocol over HTTP, so the user interface can be built
//! and tested in an ordinary browser:
//!
//! | route                  | what it does                                              |
//! |------------------------|-----------------------------------------------------------|
//! | `POST /api/<command>`  | JSON arguments in, JSON answer out (errors: `{"error": {code, message, retryable}}`) |
//! | `GET  /events`         | server-sent events, one per engine event                  |
//! | `GET  /art/<key>`      | artwork from the cache (downloaded on demand)             |
//! | `GET  /health`         | `ok`                                                      |
//! | `GET  /*`              | the built frontend (`dist/`), single-page-app fallback    |
//!
//! It listens on the loopback interface only and is never part of the shipped
//! desktop application.
//!
//! Environment:
//! * `NOIR_DEV_PORT` (default `5174`), `NOIR_DEV_HOST` (default `127.0.0.1`)
//! * `NOIR_DEV_DATA`  keep every NOIR folder (database, cache, settings) below this
//!   directory instead of the user's real application folders
//! * `NOIR_DEV_DIST`  the frontend build to serve (default `dist`)
//! * `NOIR_DEV_FAST=1`  no request pacing and quick retries: for runs against a mock
//!   provider server (`NOIR_TMDB_API_BASE`, `NOIR_TMDB_IMAGE_BASE`, `NOIR_ANILIST_API_BASE`)

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::Stream;
use noir_core::config::AppPaths;
use noir_core::discord::{DiscordOptions, Endpoints, Pictures, Timing};
use noir_core::metadata::http::HttpConfig;
use noir_core::metadata::HttpTuning;
use noir_core::services::workers::WorkerTuning;
use noir_core::{Engine, EngineConfig, IpcError, NoirError};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tracing::{error, info, warn};

#[derive(Clone)]
struct AppState {
    engine: Arc<Engine>,
    dist: Arc<PathBuf>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn quick(mut cfg: HttpConfig) -> HttpConfig {
    cfg.requests_per_second = 0.0;
    cfg.base_backoff = Duration::from_millis(5);
    cfg.max_backoff = Duration::from_millis(40);
    cfg.max_retry_after = Duration::from_secs(2);
    cfg.timeout = Duration::from_secs(10);
    cfg.connect_timeout = Duration::from_secs(3);
    cfg
}

fn main() -> anyhow::Result<()> {
    // libmpv needs the numeric locale to be "C" (see `noir_core::locale`): set it before the
    // runtime starts a single thread.
    if let Err(e) = noir_core::locale::initialize() {
        eprintln!("noir-devserver: {e}");
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve())
}

async fn serve() -> anyhow::Result<()> {
    let paths = match env("NOIR_DEV_DATA") {
        Some(dir) => AppPaths::under(Path::new(&dir)),
        None => AppPaths::platform_default(),
    };
    paths.ensure_dirs()?;
    let _log = noir_core::logging::init(&paths.logs_dir, "info", true);

    let mut config = EngineConfig::new(paths, env!("CARGO_PKG_VERSION"));
    // Discord Rich Presence, as in the application: looked for only once the person has said yes. The
    // tests point it at a Discord of their own with `NOIR_DEV_DISCORD_DIR`.
    let mut discord = DiscordOptions::system();
    if let Some(dir) = env("NOIR_DEV_DISCORD_DIR") {
        discord.endpoints = Endpoints::only_in(dir);
        discord.timing = Timing {
            retry_first: Duration::from_millis(200),
            retry_max: Duration::from_millis(800),
            min_gap: Duration::from_millis(300),
            ..Timing::default()
        };
        // the tests' own image server is on this computer: its pictures may be named to the tests' Discord
        discord.pictures = Pictures::with_loopback();
    }
    config.discord = Some(discord);
    if env("NOIR_DEV_FAST").as_deref() == Some("1") {
        config.http = Some(HttpTuning {
            tmdb: quick(HttpConfig::tmdb()),
            anilist: quick(HttpConfig::anilist()),
            images: quick(HttpConfig::images(4)),
        });
        config.workers = WorkerTuning {
            tick: Duration::from_millis(200),
            startup_delay: Duration::from_millis(100),
            first_maintenance: Duration::from_secs(2),
            connectivity_poll: Duration::from_millis(200),
            offline_probe_every: Duration::from_secs(2),
            ..WorkerTuning::default()
        };
    }
    // `NOIR_DEV_STREAM=1`: the picture goes to the page the way it does in the Windows application
    // (libmpv draws in memory, the page fetches it), so the real player page can be tested with a
    // picture. The player is then the application's ("embedded"), not the headless one.
    let streaming = env("NOIR_DEV_STREAM").as_deref() == Some("1");
    if streaming {
        config.player.embedded = true;
    }
    let engine = Engine::start(config).await?;
    let stream = if streaming {
        start_stream(&engine)
    } else {
        None
    };

    let dist = PathBuf::from(env("NOIR_DEV_DIST").unwrap_or_else(|| "dist".into()));
    let state = AppState {
        engine: engine.clone(),
        dist: Arc::new(dist.clone()),
    };
    let app = Router::new()
        .route("/api/{command}", post(api))
        .route("/events", get(events))
        .route("/art/{key}", get(art))
        .route("/health", get(|| async { "ok" }))
        .fallback(static_file)
        .with_state(state);

    let host = env("NOIR_DEV_HOST").unwrap_or_else(|| "127.0.0.1".into());
    let port: u16 = env("NOIR_DEV_PORT")
        .and_then(|p| p.parse().ok())
        .unwrap_or(5174);
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    if !addr.ip().is_loopback() {
        anyhow::bail!("the dev server only listens on the loopback interface (got {addr})");
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!(%addr, dist = %dist.display(), "NOIR dev server is up");
    println!("noir-devserver listening on http://{addr}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    // the render context goes first, then libmpv (as in the application)
    if let Some(stream) = stream {
        stream.stop();
    }
    engine.shutdown().await;
    Ok(())
}

/// Starts the picture stream (see `noir_core::playback::stream`) and tells the player about it.
fn start_stream(engine: &Arc<Engine>) -> Option<noir_core::playback::FrameStream> {
    use noir_core::playback::{FrameStream, RenderContext, StreamConfig};
    let player = engine.player();
    let mpv = match player.ensure() {
        Ok(mpv) => mpv,
        Err(f) => {
            eprintln!(
                "noir-devserver: no picture stream, libmpv is not available: {}",
                f.reason
            );
            return None;
        }
    };
    let ctx = match RenderContext::software(&mpv) {
        Ok(ctx) => ctx,
        Err(e) => {
            eprintln!("noir-devserver: no picture stream: {e}");
            return None;
        }
    };
    match FrameStream::start(ctx, &StreamConfig::from_env()) {
        Ok(stream) => {
            let note = "The picture is drawn by libmpv in memory and shown on the player page.";
            player.set_stream_surface(stream.address(), stream.hub().clone(), Some(note.into()));
            println!("noir-devserver: picture stream at {}", stream.address().url);
            Some(stream)
        }
        Err(e) => {
            eprintln!("noir-devserver: no picture stream: {e}");
            None
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        let term = async {
            if let Ok(mut s) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                s.recv().await;
            }
        };
        tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    }
    #[cfg(not(unix))]
    ctrl_c.await;
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

fn status_of(code: &str) -> StatusCode {
    match code {
        "invalid_input" | "json" => StatusCode::BAD_REQUEST,
        "not_found" | "unknown_command" => StatusCode::NOT_FOUND,
        "conflict" => StatusCode::CONFLICT,
        "rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        "offline"
        | "network"
        | "provider"
        | "invalid_credentials"
        | "missing_credentials"
        | "mpv_unavailable" => StatusCode::BAD_GATEWAY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn error_response(e: NoirError) -> Response {
    let ipc: IpcError = e.to_ipc();
    (status_of(&ipc.code), Json(json!({ "error": ipc }))).into_response()
}

async fn api(
    State(st): State<AppState>,
    UrlPath(command): UrlPath<String>,
    body: Bytes,
) -> Response {
    let args: Value = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return error_response(NoirError::invalid(format!("invalid JSON: {e}"))),
        }
    };
    match st.engine.dispatch(&command, args).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            if e.code() == "internal" || e.code() == "database" {
                error!(%command, error = %e, "command failed");
            }
            error_response(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

async fn events(
    State(st): State<AppState>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let mut rx = st.engine.subscribe();
    let stream = async_stream::stream! {
        // an immediate first line makes `EventSource` report "open" at once
        yield Ok(SseEvent::default().comment("noir"));
        loop {
            match rx.recv().await {
                Ok(event) => {
                    yield Ok(SseEvent::default()
                        .event(event.name())
                        .data(event.payload().to_string()));
                }
                // progress events are superseded by the next one: skipping is fine
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

// ---------------------------------------------------------------------------
// Artwork
// ---------------------------------------------------------------------------

/// An answer without a picture; the webview must not keep it (the same as the desktop shell's).
fn no_picture(status: StatusCode, retry_after: Option<&'static str>) -> Response {
    let mut response = status.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(seconds) = retry_after {
        headers.insert(header::RETRY_AFTER, HeaderValue::from_static(seconds));
    }
    response
}

async fn art(State(st): State<AppState>, UrlPath(key): UrlPath<String>) -> Response {
    match st.engine.artwork(&key).await {
        Ok(file) => match tokio::fs::read(&file.path).await {
            Ok(bytes) => {
                let mut response = Response::new(Body::from(bytes));
                let headers = response.headers_mut();
                if let Ok(v) = HeaderValue::from_str(&file.content_type) {
                    headers.insert(header::CONTENT_TYPE, v);
                }
                headers.insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=31536000, immutable"),
                );
                response
            }
            Err(e) => {
                warn!(
                    kind = "cache_read",
                    key = %key,
                    file = %file.path.display(),
                    error = %e,
                    "a picture the cache lists could not be read"
                );
                if let Err(e) = st.engine.artwork_report(&key).await {
                    warn!(key = %key, error = %e, "the cache could not check the picture");
                }
                no_picture(StatusCode::NOT_FOUND, None)
            }
        },
        Err(e) => match e.code() {
            "invalid_input" | "not_found" => no_picture(StatusCode::NOT_FOUND, None),
            // offline or postponed: the picture may well come later
            _ => no_picture(StatusCode::SERVICE_UNAVAILABLE, Some("30")),
        },
    }
}

// ---------------------------------------------------------------------------
// The built frontend
// ---------------------------------------------------------------------------

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") | Some("webmanifest") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("map") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn static_file(State(st): State<AppState>, uri: Uri) -> Response {
    let rel = uri.path().trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    // plain relative paths only
    if rel
        .split('/')
        .any(|part| part == ".." || part.contains('\\') || part.contains('\0'))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut path = st.dist.join(rel);
    let has_extension = Path::new(rel).extension().is_some();
    if !path.is_file() {
        if has_extension || rel.starts_with("api/") {
            return StatusCode::NOT_FOUND.into_response();
        }
        // a route of the single-page app
        path = st.dist.join("index.html");
    }
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(&path)),
            );
            let cache = if rel.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            response
        }
        Err(_) => (
            StatusCode::NOT_FOUND,
            "The frontend has not been built yet (run `npm run build`).",
        )
            .into_response(),
    }
}
