//! The artwork cache: posters, backdrops and episode stills stored on disk.
//!
//! * Bytes live in `<cache>/artwork/<key>.<ext>`; SQLite only keeps bookkeeping
//!   (`artwork_cache`). The key is the SHA-256 of the remote URL, so the same
//!   image is never stored twice and a key can be handed to the frontend freely.
//! * An image becomes a row (`pending`) the moment something *references* it.
//!   It is downloaded lazily - when the artwork protocol is asked for it, or by
//!   the background prefetcher - and then served from disk forever, offline too.
//! * Downloads are single-flight per key, size-capped and **sniffed**: the bytes
//!   must be a real raster image regardless of what the server claims.
//! * Failures back off (1 min, 5 min, 30 min, 2 h, then daily; a 404, which for a
//!   brand-new image is often only the CDN being late, 10 min, 1 h, then daily). Being
//!   offline or rate limited is not the image's fault and is never counted against it.
//!   Every failure is stored and logged with its [`FailureKind`], so "the provider has no
//!   picture", "the server said 404", "the network failed" and "the file on disk is bad"
//!   can be told apart. A refresh the viewer asks for tries failed images again at once.
//! * What is on disk is checked before it is served: a file whose size is not the one
//!   recorded (a write cut short by a crash or a full disk), or whose first bytes are not
//!   an image any more, is deleted and downloaded again instead of showing as a broken
//!   picture forever. A new download replaces the old file only when it is complete.
//! * `evicted` rows (cache limit, "Clear cache") are fetched again on demand but
//!   are not prefetched, so the limit does not thrash.
//! * Nothing is ever fabricated: when no image exists the UI shows its own
//!   neutral placeholder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::stream::{self, StreamExt};
use reqwest::header::ACCEPT;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use super::http::{HttpCore, Reachability};
use super::models::{clean_image_url, ImageRef};
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::models::Provider;
use crate::util::{now_secs, KeyedLocks};

pub(crate) const KEY_LEN: usize = 32;
const MIN_IMAGE_BYTES: usize = 32;
/// `last_access_at` is refreshed at most this often per image.
const TOUCH_EVERY_SECS: i64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtKind {
    Poster,
    Backdrop,
    Still,
    /// Posters shown in the manual selection screen; fetched on demand only.
    Candidate,
}

impl ArtKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtKind::Poster => "poster",
            ArtKind::Backdrop => "backdrop",
            ArtKind::Still => "still",
            ArtKind::Candidate => "candidate",
        }
    }
}

/// An image that is on disk right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtFile {
    pub key: String,
    pub path: PathBuf,
    pub content_type: String,
    pub bytes: u64,
}

/// Why an image is not there. Stored with the failure (`last_error` starts with the code) and
/// written to the log, so that a missing picture can be explained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The provider named no image for the item at all (nothing is ever registered for it).
    NoImage,
    /// The provider's address for the image is not a usable URL.
    InvalidUrl,
    /// The request did not get through (timeout, refused, DNS, TLS) while the provider is
    /// otherwise reachable: a problem of this image or its host.
    Network,
    /// The server answered with an error status (404, 403, 5xx ...).
    Http,
    /// The server answered 200, but not with a picture (an error page, a truncated file).
    NotAnImage,
    /// The image arrived and could not be stored.
    CacheWrite,
    /// The stored file is missing, cut short or damaged.
    CacheRead,
    /// The cache holds a good file and the interface still could not draw it.
    Render,
}

impl FailureKind {
    pub fn code(self) -> &'static str {
        match self {
            FailureKind::NoImage => "no_image",
            FailureKind::InvalidUrl => "invalid_url",
            FailureKind::Network => "network",
            FailureKind::Http => "http_error",
            FailureKind::NotAnImage => "not_an_image",
            FailureKind::CacheWrite => "cache_write",
            FailureKind::CacheRead => "cache_read",
            FailureKind::Render => "render",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtworkStats {
    pub files: u32,
    pub bytes: u64,
    pub pending: u32,
    pub failed: u32,
    /// The failed images by [`FailureKind`] code, most numerous first.
    pub failures: Vec<(String, u32)>,
}

/// What the cache knows about an image the interface reported it could not show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtDiagnosis {
    /// `file_ok` (the cache holds a good file: the fault is on the drawing side), `repaired`
    /// (the file was damaged and is fetched again), `failed` (the download failed, see `detail`),
    /// `pending` (not downloaded yet) or `unknown` (no such image).
    pub verdict: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefetchReport {
    pub downloaded: u32,
    pub failed: u32,
    /// Not attempted: cancelled, offline or rate limited part-way.
    pub skipped: u32,
    pub offline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvictReport {
    pub files: u32,
    pub bytes: u64,
}

/// SHA-256 of the remote URL, truncated to 128 bits.
pub fn cache_key(remote: &str) -> String {
    hex::encode(Sha256::digest(remote.as_bytes()))[..KEY_LEN].to_string()
}

/// Keys are lower-case hex and nothing else - which also rules out path tricks.
pub fn is_valid_key(key: &str) -> bool {
    key.len() == KEY_LEN && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `(extension, MIME type)` of a supported raster image, judged by its bytes.
/// SVG is deliberately not accepted: it is a document that can carry scripts.
fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() < MIN_IMAGE_BYTES {
        return None;
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpg", "image/jpeg"))
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("png", "image/png"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", "image/gif"))
    } else if &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else if &bytes[4..8] == b"ftyp" && matches!(&bytes[8..12], b"avif" | b"avis") {
        Some(("avif", "image/avif"))
    } else {
        None
    }
}

fn retry_delay_secs(attempts: i64) -> i64 {
    match attempts {
        ..=1 => 60,
        2 => 300,
        3 => 1_800,
        4 => 7_200,
        _ => 86_400,
    }
}

/// The host an image is fetched from, for the log (never the path: it can say what the picture shows).
fn host_of(remote: &str) -> String {
    reqwest::Url::parse(remote)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?.to_string();
            Some(match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| "?".into())
}

/// A 404 is often a new image that has not reached the CDN yet: look again soon, then rarely.
fn not_found_delay_secs(attempts: i64) -> i64 {
    match attempts {
        ..=1 => 600,
        2 => 3_600,
        _ => 86_400,
    }
}

/// A request of this image that did not get through while the provider answers otherwise. Short
/// on purpose and capped at ten minutes: a network that comes back must not find every picture
/// waiting for hours.
fn network_delay_secs(attempts: i64) -> i64 {
    match attempts {
        ..=1 => 30,
        2 => 120,
        _ => 600,
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    cache_key: String,
    remote: String,
    status: String,
    local_path: Option<String>,
    content_type: Option<String>,
    bytes: i64,
    attempts: i64,
    last_error: Option<String>,
    next_attempt_at: Option<i64>,
    last_access_at: Option<i64>,
}

const ROW_COLS: &str = "cache_key, remote, status, local_path, content_type, bytes, attempts, last_error, next_attempt_at, last_access_at";

#[derive(Clone)]
pub struct ArtworkCache {
    db: Db,
    dir: PathBuf,
    http: Arc<HttpCore>,
    locks: KeyedLocks,
    /// Images whose first bytes were looked at since the app started (see [`Self::damage`]).
    verified: Arc<Mutex<HashSet<String>>>,
}

impl ArtworkCache {
    pub fn new(db: Db, dir: PathBuf, http: Arc<HttpCore>) -> Self {
        Self {
            db,
            dir,
            http,
            locks: KeyedLocks::default(),
            verified: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn http(&self) -> &Arc<HttpCore> {
        &self.http
    }

    // ---- referencing images ------------------------------------------------

    /// Records that `image` is wanted and returns its cache key. Idempotent; usable
    /// inside the transaction that stores the key next to the media item.
    pub async fn register(
        conn: &mut SqliteConnection,
        provider: Provider,
        kind: ArtKind,
        image: &ImageRef,
    ) -> Result<String> {
        let remote = clean_image_url(&image.url)
            .ok_or_else(|| NoirError::invalid("not a valid image URL"))?;
        let key = cache_key(&remote);
        sqlx::query(
            "INSERT INTO artwork_cache(cache_key, provider, kind, variant, remote, status, created_at)
             VALUES (?, ?, ?, ?, ?, 'pending', ?)
             ON CONFLICT(cache_key) DO NOTHING",
        )
        .bind(&key)
        .bind(provider.as_str())
        .bind(kind.as_str())
        .bind(&image.variant)
        .bind(&remote)
        .bind(now_secs())
        .execute(&mut *conn)
        .await?;
        Ok(key)
    }

    pub async fn register_one(
        &self,
        provider: Provider,
        kind: ArtKind,
        image: &ImageRef,
    ) -> Result<String> {
        let mut conn = self.db.pool().acquire().await?;
        Self::register(&mut conn, provider, kind, image).await
    }

    // ---- reading ------------------------------------------------------------

    async fn row(&self, key: &str) -> Result<Option<Row>> {
        Ok(sqlx::query_as::<_, Row>(&format!(
            "SELECT {ROW_COLS} FROM artwork_cache WHERE cache_key = ?"
        ))
        .bind(key)
        .fetch_optional(self.db.pool())
        .await?)
    }

    /// The file for `key` if it is on disk right now (no network).
    pub async fn lookup(&self, key: &str) -> Result<Option<ArtFile>> {
        if !is_valid_key(key) {
            return Ok(None);
        }
        let Some(row) = self.row(key).await? else {
            return Ok(None);
        };
        self.file_of(&row).await
    }

    async fn file_of(&self, row: &Row) -> Result<Option<ArtFile>> {
        if row.status != "ready" {
            return Ok(None);
        }
        let Some(name) = row.local_path.as_deref() else {
            return Ok(None);
        };
        let path = self.dir.join(name);
        match tokio::fs::metadata(&path).await {
            Ok(m) if m.is_file() => {
                if let Some(why) = self.damage(row, &path, m.len()).await {
                    self.invalidate(row, &path, &why).await?;
                    return Ok(None);
                }
                let now = now_secs();
                if row
                    .last_access_at
                    .map(|t| now - t >= TOUCH_EVERY_SECS)
                    .unwrap_or(true)
                {
                    sqlx::query("UPDATE artwork_cache SET last_access_at = ? WHERE cache_key = ?")
                        .bind(now)
                        .bind(&row.cache_key)
                        .execute(self.db.pool())
                        .await?;
                }
                Ok(Some(ArtFile {
                    key: row.cache_key.clone(),
                    path,
                    content_type: row
                        .content_type
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    bytes: m.len(),
                }))
            }
            Ok(_) => {
                self.invalidate(row, &path, "the cache entry is not a file")
                    .await?;
                Ok(None)
            }
            Err(e) => {
                self.invalidate(row, &path, &format!("the file cannot be read ({e})"))
                    .await?;
                Ok(None)
            }
        }
    }

    /// Why the file of a `ready` image cannot be trusted, if it cannot: a size other than the
    /// one stored (a write cut short by a crash or a full disk), or - checked once per run and
    /// image - first bytes that are not an image.
    async fn damage(&self, row: &Row, path: &Path, len: u64) -> Option<String> {
        if len < MIN_IMAGE_BYTES as u64 {
            return Some(format!("the file is only {len} bytes long"));
        }
        if row.bytes > 0 && len != row.bytes as u64 {
            return Some(format!(
                "the file has {len} bytes where {} were stored",
                row.bytes
            ));
        }
        if self.verified.lock().unwrap().contains(&row.cache_key) {
            return None;
        }
        let mut head = [0u8; 64];
        let read = async {
            let mut file = tokio::fs::File::open(path).await?;
            let mut filled = 0;
            while filled < head.len() {
                let n = file.read(&mut head[filled..]).await?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            std::io::Result::Ok(filled)
        };
        match read.await {
            Ok(n) if sniff(&head[..n]).is_some() => {
                self.verified.lock().unwrap().insert(row.cache_key.clone());
                None
            }
            Ok(_) => Some("the file does not start like an image".to_string()),
            Err(e) => Some(format!("the file cannot be read ({e})")),
        }
    }

    /// A `ready` image whose file is gone or damaged: the file is removed and the image is
    /// wanted again (a download follows at once for whoever asked, and the prefetcher picks it up
    /// otherwise), instead of the interface showing a broken picture until the cache is cleared.
    async fn invalidate(&self, row: &Row, path: &Path, why: &str) -> Result<()> {
        let _ = tokio::fs::remove_file(path).await;
        self.verified.lock().unwrap().remove(&row.cache_key);
        // only while it is still `ready`: an eviction that got there first stays an eviction
        let res = sqlx::query(
            "UPDATE artwork_cache
                SET status = 'pending', local_path = NULL, bytes = 0, attempts = 0,
                    next_attempt_at = NULL, last_error = ?
              WHERE cache_key = ? AND status = 'ready'",
        )
        .bind(format!("{}: {why}", FailureKind::CacheRead.code()))
        .bind(&row.cache_key)
        .execute(self.db.pool())
        .await?;
        if res.rows_affected() > 0 {
            warn!(
                kind = FailureKind::CacheRead.code(),
                key = %row.cache_key,
                host = %host_of(&row.remote),
                "a cached image is unusable ({why}); it is downloaded again"
            );
        }
        Ok(())
    }

    /// The image for `key`, downloading it when it is not on disk yet.
    pub async fn ensure(&self, key: &str) -> Result<ArtFile> {
        if !is_valid_key(key) {
            return Err(NoirError::invalid("invalid artwork key"));
        }
        if let Some(file) = self.lookup(key).await? {
            return Ok(file);
        }
        let _guard = self.locks.lock(key).await;
        // somebody else may have finished while this call was waiting
        let row = self
            .row(key)
            .await?
            .ok_or_else(|| NoirError::not_found("this artwork"))?;
        if let Some(file) = self.file_of(&row).await? {
            return Ok(file);
        }
        if row.status == "failed" {
            if let Some(next) = row.next_attempt_at.filter(|t| *t > now_secs()) {
                return Err(NoirError::Provider {
                    provider: self.http.provider().to_string(),
                    detail: format!(
                        "the download is postponed for {} s after an earlier failure ({})",
                        next - now_secs(),
                        row.last_error.as_deref().unwrap_or("unknown error")
                    ),
                });
            }
        }
        self.download(&row).await
    }

    async fn download(&self, row: &Row) -> Result<ArtFile> {
        let remote = row.remote.clone();
        let response = match self
            .http
            .execute(|c| c.get(&remote).header(ACCEPT, "image/*"))
            .await
        {
            Ok(r) => r,
            Err(e) => return Err(self.download_failed(row, e).await?),
        };
        if response.is_not_found() {
            let msg = "the image does not exist on the server (HTTP 404)";
            let delay = not_found_delay_secs(row.attempts + 1);
            self.record_failure(row, FailureKind::Http, msg, Some(delay))
                .await?;
            return Err(NoirError::not_found("this artwork"));
        }
        let Some((ext, mime)) = sniff(&response.body) else {
            let msg = format!(
                "the server answered {} with {} bytes of {}, which is not a supported image",
                response.status.as_u16(),
                response.body.len(),
                response
                    .content_type
                    .as_deref()
                    .unwrap_or("an unknown type")
            );
            self.record_failure(row, FailureKind::NotAnImage, &msg, None)
                .await?;
            return Err(NoirError::Provider {
                provider: self.http.provider().to_string(),
                detail: msg,
            });
        };

        let file_name = format!("{}.{ext}", row.cache_key);
        let final_path = self.dir.join(&file_name);
        let tmp_path = self.dir.join(format!("{file_name}.part"));
        // Written next to the destination and renamed, so a reader never sees half an image and
        // a working image is only ever replaced by a complete one.
        let stored = async {
            tokio::fs::create_dir_all(&self.dir).await?;
            tokio::fs::write(&tmp_path, &response.body).await?;
            tokio::fs::rename(&tmp_path, &final_path).await
        }
        .await;
        if let Err(e) = stored {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            // retried after a while rather than on every request: a full or read-only disk does
            // not heal in a second
            let msg = format!("the image could not be stored ({e})");
            self.record_failure(row, FailureKind::CacheWrite, &msg, Some(300))
                .await?;
            return Err(e.into());
        }
        if let Some(old) = row.local_path.as_deref().filter(|old| *old != file_name) {
            let _ = tokio::fs::remove_file(self.dir.join(old)).await;
        }

        let now = now_secs();
        let bytes = response.body.len() as i64;
        sqlx::query(
            "UPDATE artwork_cache
                SET status = 'ready', local_path = ?, content_type = ?, bytes = ?, attempts = 0,
                    last_error = NULL, next_attempt_at = NULL, fetched_at = ?, last_access_at = ?
              WHERE cache_key = ?",
        )
        .bind(&file_name)
        .bind(mime)
        .bind(bytes)
        .bind(now)
        .bind(now)
        .bind(&row.cache_key)
        .execute(self.db.pool())
        .await?;
        self.verified.lock().unwrap().insert(row.cache_key.clone());
        debug!(key = %row.cache_key, host = %host_of(&row.remote), bytes, "artwork downloaded");
        Ok(ArtFile {
            key: row.cache_key.clone(),
            path: final_path,
            content_type: mime.to_string(),
            bytes: bytes as u64,
        })
    }

    /// Books a failed request and hands the error back to the caller. Offline and rate limits
    /// say nothing about the image; a request that did not get through while the provider
    /// answers otherwise (one host down, one image timing out) is this image's trouble, and is
    /// tried again on a short backoff instead of on every pass of the prefetcher.
    async fn download_failed(&self, row: &Row, e: NoirError) -> Result<NoirError> {
        match &e {
            NoirError::Offline { .. } | NoirError::RateLimited { .. } => {}
            NoirError::Network { detail, .. } => {
                if self.http.reachability() != Reachability::Offline {
                    let delay = network_delay_secs(row.attempts + 1);
                    self.record_failure(row, FailureKind::Network, detail, Some(delay))
                        .await?;
                } else {
                    debug!(
                        kind = FailureKind::Network.code(),
                        key = %row.cache_key,
                        host = %host_of(&row.remote),
                        "not downloaded: {detail}"
                    );
                }
            }
            other => {
                self.record_failure(row, FailureKind::Http, &other.to_string(), None)
                    .await?;
            }
        }
        Ok(e)
    }

    async fn record_failure(
        &self,
        row: &Row,
        kind: FailureKind,
        message: &str,
        delay: Option<i64>,
    ) -> Result<()> {
        let attempts = row.attempts + 1;
        let delay = delay.unwrap_or_else(|| retry_delay_secs(attempts));
        let message: String = message.chars().take(200).collect();
        sqlx::query(
            "UPDATE artwork_cache SET status = 'failed', attempts = ?, last_error = ?, next_attempt_at = ? WHERE cache_key = ?",
        )
        .bind(attempts)
        .bind(format!("{}: {message}", kind.code()))
        .bind(now_secs() + delay)
        .bind(&row.cache_key)
        .execute(self.db.pool())
        .await?;
        // the first failure of an image is worth a line at the default log level; its repeats are not
        if attempts == 1 {
            warn!(
                kind = kind.code(),
                key = %row.cache_key,
                host = %host_of(&row.remote),
                retry_in_secs = delay,
                "an image could not be loaded: {message}"
            );
        } else {
            debug!(
                kind = kind.code(),
                key = %row.cache_key,
                host = %host_of(&row.remote),
                attempts,
                retry_in_secs = delay,
                "an image could not be loaded: {message}"
            );
        }
        Ok(())
    }

    // ---- background work -----------------------------------------------------

    /// Downloads up to `limit` images that are referenced but not on disk. Candidate
    /// posters and evicted images are only ever fetched on demand.
    pub async fn prefetch_pending(
        &self,
        limit: u32,
        concurrency: usize,
        cancel: &CancellationToken,
    ) -> Result<PrefetchReport> {
        let keys: Vec<(String,)> = sqlx::query_as(
            "SELECT cache_key FROM artwork_cache
              WHERE kind != 'candidate'
                AND (status = 'pending' OR (status = 'failed' AND next_attempt_at IS NOT NULL AND next_attempt_at <= ?))
              ORDER BY created_at DESC, cache_key
              LIMIT ?",
        )
        .bind(now_secs())
        .bind(i64::from(limit))
        .fetch_all(self.db.pool())
        .await?;

        #[derive(PartialEq)]
        enum Outcome {
            Downloaded,
            Failed,
            Skipped,
        }
        let stop = Arc::new(AtomicBool::new(false));
        let offline = Arc::new(AtomicBool::new(false));
        let outcomes: Vec<Outcome> = stream::iter(keys)
            .map(|(key,)| {
                let (stop, offline) = (stop.clone(), offline.clone());
                async move {
                    if cancel.is_cancelled() || stop.load(Ordering::Relaxed) {
                        return Outcome::Skipped;
                    }
                    match self.ensure(&key).await {
                        Ok(_) => Outcome::Downloaded,
                        Err(NoirError::Offline { .. }) => {
                            stop.store(true, Ordering::Relaxed);
                            offline.store(true, Ordering::Relaxed);
                            Outcome::Skipped
                        }
                        Err(NoirError::RateLimited { .. }) => {
                            stop.store(true, Ordering::Relaxed);
                            Outcome::Skipped
                        }
                        Err(NoirError::Network { .. }) => Outcome::Skipped,
                        Err(e) => {
                            debug!(%key, "prefetch failed: {e}");
                            Outcome::Failed
                        }
                    }
                }
            })
            .buffer_unordered(concurrency.max(1))
            .collect()
            .await;

        let count = |o: Outcome| outcomes.iter().filter(|x| **x == o).count() as u32;
        Ok(PrefetchReport {
            downloaded: count(Outcome::Downloaded),
            failed: count(Outcome::Failed),
            skipped: count(Outcome::Skipped),
            // an image server that does not answer fails fast from then on and does not stop the
            // others; when nothing answers at all the round is reported as an offline one
            offline: offline.load(Ordering::Relaxed)
                || self.http.reachability() == Reachability::Offline,
        })
    }

    /// Forgets earlier failures so the next prefetch tries again ("Retry failed").
    pub async fn reset_failed(&self) -> Result<u32> {
        let res = sqlx::query(
            "UPDATE artwork_cache SET status = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL
              WHERE status = 'failed'",
        )
        .execute(self.db.pool())
        .await?;
        Ok(res.rows_affected() as u32)
    }

    /// Forgets the failures of the pictures one title shows (its poster and backdrop, its seasons'
    /// posters and backdrops, its episodes' stills): what a refresh the viewer asked for is for.
    /// They are downloaded again by the next prefetch, or on the spot when something asks for
    /// them.
    pub async fn retry_failed_for_media(&self, media_id: i64) -> Result<u32> {
        let res = sqlx::query(
            "UPDATE artwork_cache SET status = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL
              WHERE status = 'failed' AND cache_key IN (
                    SELECT poster_cache_key FROM media_items WHERE id = ?1
                    UNION SELECT backdrop_cache_key FROM media_items WHERE id = ?1
                    UNION SELECT poster_cache_key FROM seasons WHERE media_item_id = ?1
                    UNION SELECT backdrop_cache_key FROM seasons WHERE media_item_id = ?1
                    UNION SELECT still_cache_key FROM episodes WHERE media_item_id = ?1)",
        )
        .bind(media_id)
        .execute(self.db.pool())
        .await?;
        Ok(res.rows_affected() as u32)
    }

    /// The interface could not show an image: says what the cache knows about it. A good file on
    /// disk means the fault is on the drawing side (logged as [`FailureKind::Render`]); a damaged
    /// one is thrown away so that it is fetched again.
    pub async fn diagnose(&self, key: &str) -> Result<ArtDiagnosis> {
        if !is_valid_key(key) {
            return Ok(ArtDiagnosis {
                verdict: "unknown",
                detail: "not an image key".into(),
            });
        }
        let Some(row) = self.row(key).await? else {
            return Ok(ArtDiagnosis {
                verdict: "unknown",
                detail: "no such image is referenced".into(),
            });
        };
        let diagnosis = match row.status.as_str() {
            "ready" => match self.file_of(&row).await? {
                Some(file) => {
                    warn!(
                        kind = FailureKind::Render.code(),
                        key,
                        host = %host_of(&row.remote),
                        bytes = file.bytes,
                        content_type = %file.content_type,
                        "the interface could not draw an image whose cached file is intact"
                    );
                    ArtDiagnosis {
                        verdict: "file_ok",
                        detail: format!("{} bytes of {}", file.bytes, file.content_type),
                    }
                }
                None => ArtDiagnosis {
                    verdict: "repaired",
                    detail: "the cached file was unusable and will be downloaded again".into(),
                },
            },
            "failed" => ArtDiagnosis {
                verdict: "failed",
                detail: row.last_error.clone().unwrap_or_else(|| "unknown".into()),
            },
            _ => ArtDiagnosis {
                verdict: "pending",
                detail: "not downloaded yet".into(),
            },
        };
        Ok(diagnosis)
    }

    // ---- housekeeping -------------------------------------------------------

    pub async fn stats(&self) -> Result<ArtworkStats> {
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT status, COUNT(*), COALESCE(SUM(bytes), 0) FROM artwork_cache GROUP BY status",
        )
        .fetch_all(self.db.pool())
        .await?;
        let mut s = ArtworkStats::default();
        // the failed images by the reason stored with them (the text before the first colon)
        let reasons: Vec<(Option<String>, i64)> = sqlx::query_as(
            "SELECT last_error, COUNT(*) FROM artwork_cache WHERE status = 'failed' GROUP BY last_error",
        )
        .fetch_all(self.db.pool())
        .await?;
        let mut by_kind: std::collections::BTreeMap<String, u32> = Default::default();
        for (error, count) in reasons {
            let code = error
                .as_deref()
                .and_then(|e| e.split_once(':'))
                .map(|(code, _)| code.trim())
                .filter(|code| code.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
                .unwrap_or("unknown");
            *by_kind.entry(code.to_string()).or_default() += count as u32;
        }
        let mut failures: Vec<(String, u32)> = by_kind.into_iter().collect();
        failures.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        s.failures = failures;
        for (status, count, bytes) in rows {
            match status.as_str() {
                "ready" => {
                    s.files = count as u32;
                    s.bytes = bytes.max(0) as u64;
                }
                "pending" => s.pending = count as u32,
                "failed" => s.failed = count as u32,
                _ => {}
            }
        }
        Ok(s)
    }

    async fn evict_rows(&self, rows: Vec<(String, Option<String>, i64)>) -> Result<EvictReport> {
        let mut report = EvictReport::default();
        for (key, local, bytes) in rows {
            if let Some(name) = local {
                match tokio::fs::remove_file(self.dir.join(name)).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        warn!(%key, "could not remove cached artwork: {e}");
                        continue;
                    }
                }
            }
            sqlx::query(
                "UPDATE artwork_cache SET status = 'evicted', local_path = NULL, content_type = NULL, bytes = 0, attempts = 0
                  WHERE cache_key = ?",
            )
            .bind(&key)
            .execute(self.db.pool())
            .await?;
            report.files += 1;
            report.bytes += bytes.max(0) as u64;
        }
        Ok(report)
    }

    /// Removes the least recently used images until the cache fits `max_bytes`
    /// (with a little headroom so it does not run on every download).
    pub async fn enforce_limit(&self, max_bytes: u64) -> Result<EvictReport> {
        let (total,): (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(bytes), 0) FROM artwork_cache WHERE status = 'ready'",
        )
        .fetch_one(self.db.pool())
        .await?;
        let mut total = total.max(0) as u64;
        if total <= max_bytes {
            return Ok(EvictReport::default());
        }
        let target = max_bytes / 10 * 9;
        let candidates: Vec<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT cache_key, local_path, bytes FROM artwork_cache WHERE status = 'ready'
              ORDER BY COALESCE(last_access_at, fetched_at, 0), cache_key",
        )
        .fetch_all(self.db.pool())
        .await?;
        let mut chosen = Vec::new();
        for c in candidates {
            if total <= target {
                break;
            }
            total = total.saturating_sub(c.2.max(0) as u64);
            chosen.push(c);
        }
        self.evict_rows(chosen).await
    }

    /// "Clear artwork cache": every file goes, every reference stays, so images
    /// come back the next time they are looked at.
    pub async fn clear(&self) -> Result<EvictReport> {
        let rows: Vec<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT cache_key, local_path, bytes FROM artwork_cache WHERE status = 'ready'",
        )
        .fetch_all(self.db.pool())
        .await?;
        let report = self.evict_rows(rows).await?;
        self.reset_failed().await?;
        self.remove_stray_files().await?;
        Ok(report)
    }

    /// Deletes cache files (and half-written downloads) no row accounts for.
    async fn remove_stray_files(&self) -> Result<u32> {
        let mut known: std::collections::HashSet<String> = sqlx::query_as::<_, (String,)>(
            "SELECT local_path FROM artwork_cache WHERE status = 'ready' AND local_path IS NOT NULL",
        )
        .fetch_all(self.db.pool())
        .await?
        .into_iter()
        .map(|r| r.0)
        .collect();
        let mut removed = 0;
        let mut dir = match tokio::fs::read_dir(&self.dir).await {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        while let Some(entry) = dir.next_entry().await? {
            let name = entry.file_name().to_string_lossy().to_string();
            let looks_ours = name.split('.').next().is_some_and(is_valid_key);
            if looks_ours
                && !known.remove(&name)
                && entry
                    .file_type()
                    .await
                    .map(|t| t.is_file())
                    .unwrap_or(false)
                && tokio::fs::remove_file(entry.path()).await.is_ok()
            {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Start-up check: rows whose file vanished become `evicted`, files without a
    /// row are removed. Returns `(rows repaired, files removed)`.
    pub async fn repair(&self) -> Result<(u32, u32)> {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT cache_key, local_path FROM artwork_cache WHERE status = 'ready'",
        )
        .fetch_all(self.db.pool())
        .await?;
        let mut repaired = 0;
        for (key, local) in rows {
            let present = match &local {
                Some(name) => tokio::fs::metadata(self.dir.join(name))
                    .await
                    .map(|m| m.is_file())
                    .unwrap_or(false),
                None => false,
            };
            if !present {
                sqlx::query(
                    "UPDATE artwork_cache SET status = 'evicted', local_path = NULL, content_type = NULL, bytes = 0 WHERE cache_key = ?",
                )
                .bind(&key)
                .execute(self.db.pool())
                .await?;
                repaired += 1;
            }
        }
        let stray = self.remove_stray_files().await?;
        Ok((repaired, stray))
    }

    /// Forgets images nothing refers to any more (old search results ...), files
    /// included. A reference is a media item, a season, an episode or a key quoted
    /// in a media item's stored provider data. Rows younger than `min_age_secs`
    /// are kept because a screen may be about to use them.
    pub async fn purge_unreferenced(&self, min_age_secs: i64) -> Result<u32> {
        let doomed: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT a.cache_key, a.local_path FROM artwork_cache a
              WHERE a.created_at < ?
                AND NOT EXISTS (SELECT 1 FROM media_items m WHERE m.poster_cache_key = a.cache_key
                                   OR m.backdrop_cache_key = a.cache_key OR instr(m.extra, a.cache_key) > 0)
                AND NOT EXISTS (SELECT 1 FROM seasons s WHERE s.poster_cache_key = a.cache_key
                                   OR s.backdrop_cache_key = a.cache_key)
                AND NOT EXISTS (SELECT 1 FROM episodes e WHERE e.still_cache_key = a.cache_key)",
        )
        .bind(now_secs() - min_age_secs)
        .fetch_all(self.db.pool())
        .await?;
        let mut removed = 0;
        for (key, local) in doomed {
            if let Some(name) = local {
                let _ = tokio::fs::remove_file(self.dir.join(name)).await;
            }
            sqlx::query("DELETE FROM artwork_cache WHERE cache_key = ?")
                .bind(&key)
                .execute(self.db.pool())
                .await?;
            removed += 1;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::http::{HttpConfig, Reachability};
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn png(extra: usize) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.extend(std::iter::repeat(0x42).take(64 + extra));
        b
    }

    fn jpeg() -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10];
        b.extend(std::iter::repeat(0x11).take(80));
        b
    }

    fn http() -> Arc<HttpCore> {
        Arc::new(
            HttpCore::new(HttpConfig {
                requests_per_second: 0.0,
                max_attempts: 2,
                base_backoff: Duration::from_millis(2),
                max_backoff: Duration::from_millis(5),
                max_body_bytes: 256 * 1024,
                offline_after_failures: 2,
                offline_cooldown: Duration::from_millis(100),
                connect_timeout: Duration::from_millis(300),
                ..HttpConfig::images(4)
            })
            .unwrap(),
        )
    }

    struct Fixture {
        cache: ArtworkCache,
        db: Db,
        server: MockServer,
        _dir: tempfile::TempDir,
    }

    async fn fixture() -> Fixture {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        Fixture {
            cache: ArtworkCache::new(db.clone(), dir.path().join("artwork"), http()),
            db,
            server: MockServer::start().await,
            _dir: dir,
        }
    }

    impl Fixture {
        fn image(&self, p: &str) -> ImageRef {
            ImageRef {
                url: format!("{}{p}", self.server.uri()),
                variant: "w500".into(),
            }
        }

        async fn register(&self, p: &str, kind: ArtKind) -> String {
            self.cache
                .register_one(Provider::Tmdb, kind, &self.image(p))
                .await
                .unwrap()
        }

        async fn serve(&self, p: &str, response: ResponseTemplate) {
            Mock::given(method("GET"))
                .and(path(p))
                .respond_with(response)
                .mount(&self.server)
                .await;
        }

        async fn status(&self, key: &str) -> (String, i64, Option<String>) {
            sqlx::query_as(
                "SELECT status, attempts, last_error FROM artwork_cache WHERE cache_key = ?",
            )
            .bind(key)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
        }
    }

    #[test]
    fn keys_are_stable_hex_and_validated() {
        let k = cache_key("https://image.tmdb.org/t/p/w500/a.jpg");
        assert_eq!(k.len(), 32);
        assert!(is_valid_key(&k));
        assert_eq!(k, cache_key("https://image.tmdb.org/t/p/w500/a.jpg"));
        assert_ne!(k, cache_key("https://image.tmdb.org/t/p/w500/b.jpg"));
        for bad in [
            "",
            "abc",
            "../../etc/passwd",
            &k.to_uppercase(),
            &format!("{k}0"),
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            assert!(!is_valid_key(bad), "{bad}");
        }
    }

    #[test]
    fn only_real_raster_images_are_recognised() {
        assert_eq!(sniff(&png(0)), Some(("png", "image/png")));
        assert_eq!(sniff(&jpeg()), Some(("jpg", "image/jpeg")));
        let mut gif = b"GIF89a".to_vec();
        gif.extend([0u8; 40]);
        assert_eq!(sniff(&gif), Some(("gif", "image/gif")));
        let mut webp = b"RIFF\x10\0\0\0WEBPVP8 ".to_vec();
        webp.extend([0u8; 40]);
        assert_eq!(sniff(&webp), Some(("webp", "image/webp")));
        let mut avif = b"\0\0\0\x20ftypavif".to_vec();
        avif.extend([0u8; 40]);
        assert_eq!(sniff(&avif), Some(("avif", "image/avif")));
        assert_eq!(
            sniff(b"<html>not an image, but long enough to pass the length check</html>"),
            None
        );
        assert_eq!(sniff(b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'><script>1</script></svg>"), None);
        assert_eq!(sniff(&png(0)[..10]), None, "truncated files are not images");
    }

    #[tokio::test]
    async fn registering_is_idempotent_and_keeps_the_first_kind() {
        let f = fixture().await;
        let a = f.register("/a.png", ArtKind::Poster).await;
        let b = f.register("/a.png", ArtKind::Candidate).await;
        assert_eq!(a, b);
        let (n, kind): (i64, String) =
            sqlx::query_as("SELECT COUNT(*), MIN(kind) FROM artwork_cache")
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        assert_eq!((n, kind.as_str()), (1, "poster"));
        assert_eq!(f.status(&a).await.0, "pending");
        // junk URLs are refused before they reach the table
        let bad = ImageRef {
            url: "file:///etc/passwd".into(),
            variant: "x".into(),
        };
        assert!(f
            .cache
            .register_one(Provider::Tmdb, ArtKind::Poster, &bad)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn downloads_once_stores_by_content_and_serves_from_disk_afterwards() {
        let f = fixture().await;
        // the server lies about the type: the bytes decide
        f.serve(
            "/p.png",
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/plain")
                .set_body_bytes(jpeg()),
        )
        .await;
        let key = f.register("/p.png", ArtKind::Poster).await;
        assert!(
            f.cache.lookup(&key).await.unwrap().is_none(),
            "nothing is downloaded by registering"
        );

        // many simultaneous viewers share one download
        let results = futures::future::join_all((0..8).map(|_| f.cache.ensure(&key))).await;
        for r in &results {
            let file = r.as_ref().unwrap();
            assert_eq!(file.content_type, "image/jpeg");
            assert!(file.path.ends_with(format!("{key}.jpg")));
            assert_eq!(file.bytes, jpeg().len() as u64);
        }
        assert_eq!(
            f.server.received_requests().await.unwrap().len(),
            1,
            "single flight"
        );
        assert_eq!(
            tokio::fs::read(&results[0].as_ref().unwrap().path)
                .await
                .unwrap(),
            jpeg()
        );

        // and from now on without any network traffic
        f.cache.ensure(&key).await.unwrap();
        assert_eq!(f.server.received_requests().await.unwrap().len(), 1);
        assert_eq!(f.status(&key).await.0, "ready");
        assert_eq!(
            f.cache.stats().await.unwrap(),
            ArtworkStats {
                files: 1,
                bytes: jpeg().len() as u64,
                pending: 0,
                failed: 0,
                failures: vec![],
            }
        );
        assert!(f.cache.locks.is_empty());
        // no half-written files are left behind
        let names: Vec<String> = std::fs::read_dir(f.cache.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec![format!("{key}.jpg")]);
    }

    #[tokio::test]
    async fn things_that_are_not_images_are_rejected_and_not_stored() {
        let f = fixture().await;
        f.serve(
            "/page",
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_string(
                    "<html><body>Sign in to the hotel wifi to continue browsing</body></html>",
                ),
        )
        .await;
        let key = f.register("/page", ArtKind::Poster).await;
        let err = f.cache.ensure(&key).await.unwrap_err();
        assert!(matches!(err, NoirError::Provider { .. }), "{err:?}");
        let (status, attempts, last) = f.status(&key).await;
        assert_eq!((status.as_str(), attempts), ("failed", 1));
        assert!(last.unwrap().contains("supported image"));
        assert!(
            !f.cache.dir().exists() || std::fs::read_dir(f.cache.dir()).unwrap().next().is_none()
        );
    }

    #[tokio::test]
    async fn oversized_downloads_are_refused() {
        let f = fixture().await;
        f.serve(
            "/huge.png",
            ResponseTemplate::new(200).set_body_bytes(png(300 * 1024)),
        )
        .await;
        let key = f.register("/huge.png", ArtKind::Poster).await;
        let err = f.cache.ensure(&key).await.unwrap_err();
        assert!(format!("{err}").contains("larger"), "{err}");
        assert_eq!(f.status(&key).await.0, "failed");
    }

    #[tokio::test]
    async fn failures_back_off_and_a_reset_allows_another_try() {
        let f = fixture().await;
        Mock::given(method("GET"))
            .and(path("/gone.png"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&f.server)
            .await;
        let key = f.register("/gone.png", ArtKind::Poster).await;
        assert!(matches!(
            f.cache.ensure(&key).await.unwrap_err(),
            NoirError::NotFound(_)
        ));
        // within the back-off window the network is not touched again
        let again = f.cache.ensure(&key).await.unwrap_err();
        assert!(format!("{again}").contains("postponed"), "{again}");
        assert_eq!(f.server.received_requests().await.unwrap().len(), 1);

        // the image shows up later; "retry failed" makes it eligible immediately
        f.server.reset().await;
        f.serve(
            "/gone.png",
            ResponseTemplate::new(200).set_body_bytes(png(0)),
        )
        .await;
        assert_eq!(f.cache.reset_failed().await.unwrap(), 1);
        assert_eq!(
            f.cache.ensure(&key).await.unwrap().content_type,
            "image/png"
        );
        let (status, attempts, last) = f.status(&key).await;
        assert_eq!((status.as_str(), attempts, last), ("ready", 0, None));
    }

    #[tokio::test]
    async fn the_backoff_expires_by_itself() {
        let f = fixture().await;
        f.serve("/flaky.png", ResponseTemplate::new(500)).await;
        let key = f.register("/flaky.png", ArtKind::Poster).await;
        assert!(f.cache.ensure(&key).await.is_err());
        assert_eq!(f.status(&key).await.1, 1);
        f.server.reset().await;
        f.serve(
            "/flaky.png",
            ResponseTemplate::new(200).set_body_bytes(png(0)),
        )
        .await;
        assert!(
            f.cache.ensure(&key).await.is_err(),
            "still inside the one minute window"
        );
        sqlx::query("UPDATE artwork_cache SET next_attempt_at = 1")
            .execute(f.db.pool())
            .await
            .unwrap();
        f.cache.ensure(&key).await.unwrap();
        assert_eq!(f.status(&key).await.0, "ready");
        assert_eq!(retry_delay_secs(1), 60);
        assert_eq!(retry_delay_secs(3), 1_800);
        assert_eq!(retry_delay_secs(9), 86_400);
    }

    #[tokio::test]
    async fn being_offline_is_not_the_images_fault() {
        let f = fixture().await;
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            drop(l);
            ImageRef {
                url: format!("http://127.0.0.1:{port}/x.png"),
                variant: "w500".into(),
            }
        };
        let key = f
            .cache
            .register_one(Provider::Tmdb, ArtKind::Poster, &dead)
            .await
            .unwrap();
        for _ in 0..3 {
            let err = f.cache.ensure(&key).await.unwrap_err();
            assert!(
                matches!(err, NoirError::Network { .. } | NoirError::Offline { .. }),
                "{err:?}"
            );
        }
        let (status, attempts, _) = f.status(&key).await;
        assert_eq!(
            (status.as_str(), attempts),
            ("pending", 0),
            "no failure is recorded while offline"
        );
        assert_eq!(f.cache.http().reachability(), Reachability::Offline);
    }

    #[tokio::test]
    async fn a_deleted_file_is_downloaded_again() {
        let f = fixture().await;
        f.serve("/p.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        let key = f.register("/p.png", ArtKind::Poster).await;
        let file = f.cache.ensure(&key).await.unwrap();
        std::fs::remove_file(&file.path).unwrap();
        assert!(f.cache.lookup(&key).await.unwrap().is_none());
        f.cache.ensure(&key).await.unwrap();
        assert_eq!(f.server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn invalid_and_unknown_keys_fail_before_any_work() {
        let f = fixture().await;
        assert!(matches!(
            f.cache.ensure("../../etc/passwd").await.unwrap_err(),
            NoirError::InvalidInput(_)
        ));
        assert!(matches!(
            f.cache.ensure(&"a".repeat(32)).await.unwrap_err(),
            NoirError::NotFound(_)
        ));
        assert!(f.cache.lookup("nope").await.unwrap().is_none());
        assert!(f.server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn prefetch_downloads_referenced_images_but_not_candidates() {
        let f = fixture().await;
        for p in ["/1.png", "/2.png", "/3.png", "/cand.png"] {
            f.serve(p, ResponseTemplate::new(200).set_body_bytes(png(p.len())))
                .await;
        }
        f.serve(
            "/broken.png",
            ResponseTemplate::new(200)
                .set_body_string("not an image at all, sorry about that, really"),
        )
        .await;
        for p in ["/1.png", "/2.png", "/3.png", "/broken.png"] {
            f.register(p, ArtKind::Poster).await;
        }
        let cand = f.register("/cand.png", ArtKind::Candidate).await;
        let report = f
            .cache
            .prefetch_pending(100, 3, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            report,
            PrefetchReport {
                downloaded: 3,
                failed: 1,
                skipped: 0,
                offline: false
            }
        );
        assert_eq!(
            f.status(&cand).await.0,
            "pending",
            "candidate posters are fetched when shown"
        );
        // a second run has nothing left to do (the broken one is backing off)
        let again = f
            .cache
            .prefetch_pending(100, 3, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(again, PrefetchReport::default());
    }

    #[tokio::test]
    async fn prefetch_stops_when_cancelled_and_when_offline() {
        let f = fixture().await;
        f.serve("/a.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        f.register("/a.png", ArtKind::Poster).await;
        let token = CancellationToken::new();
        token.cancel();
        let r = f.cache.prefetch_pending(10, 2, &token).await.unwrap();
        assert_eq!((r.downloaded, r.skipped), (0, 1));
        assert!(f.server.received_requests().await.unwrap().is_empty());

        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            drop(l);
            port
        };
        let f2 = fixture().await;
        for i in 0..6 {
            let img = ImageRef {
                url: format!("http://127.0.0.1:{dead}/{i}.png"),
                variant: "w500".into(),
            };
            f2.cache
                .register_one(Provider::Tmdb, ArtKind::Poster, &img)
                .await
                .unwrap();
        }
        let r = f2
            .cache
            .prefetch_pending(10, 1, &CancellationToken::new())
            .await
            .unwrap();
        assert!(r.offline, "{r:?}");
        assert_eq!(r.downloaded + r.failed, 0);
        assert_eq!(r.skipped, 6);
        assert_eq!(f2.cache.stats().await.unwrap().failed, 0);
    }

    fn dead_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        port
    }

    /// The image servers are many and independent (TMDB's CDN, AniList's, the streaming sites
    /// behind AniList's thumbnails). One breaker for all of them meant that a single host that
    /// did not answer shut every other picture out for as long as it stayed silent.
    #[tokio::test]
    async fn a_host_that_does_not_answer_does_not_hold_back_the_images_of_the_others() {
        let f = fixture().await;
        f.serve(
            "/good1.png",
            ResponseTemplate::new(200).set_body_bytes(png(0)),
        )
        .await;
        f.serve(
            "/good2.png",
            ResponseTemplate::new(200).set_body_bytes(png(1)),
        )
        .await;
        let good1 = f.register("/good1.png", ArtKind::Still).await;
        let good2 = f.register("/good2.png", ArtKind::Still).await;
        let dead_url = ImageRef {
            url: format!("http://127.0.0.1:{}/gone.png", dead_port()),
            variant: "w300".into(),
        };
        let dead = f
            .cache
            .register_one(Provider::Anilist, ArtKind::Still, &dead_url)
            .await
            .unwrap();

        f.cache.ensure(&good1).await.unwrap();
        // the dead host: its own attempts open its own breaker ...
        let err = f.cache.ensure(&dead).await.unwrap_err();
        assert!(matches!(err, NoirError::Network { .. }), "{err:?}");
        // ... which keeps this one's pictures out of nobody else's way
        f.cache.ensure(&good2).await.unwrap();
        assert_eq!(f.cache.http().reachability(), Reachability::Online);

        // the picture that could not be fetched is booked, with the reason, and backs off
        let (status, attempts, error) = f.status(&dead).await;
        assert_eq!((status.as_str(), attempts), ("failed", 1));
        assert!(
            error.as_deref().unwrap_or("").starts_with("network: "),
            "{error:?}"
        );
        let stats = f.cache.stats().await.unwrap();
        assert_eq!(stats.failures, vec![("network".to_string(), 1)]);
        // and the next ask is answered without another try of the dead host
        let again = f.cache.ensure(&dead).await.unwrap_err();
        assert!(
            again.to_string().contains("postponed"),
            "asked again at once: {again}"
        );
    }

    #[tokio::test]
    async fn failures_are_stored_with_their_reason_and_a_404_is_given_a_second_chance() {
        let f = fixture().await;
        f.serve("/missing.png", ResponseTemplate::new(404)).await;
        f.serve(
            "/page.png",
            ResponseTemplate::new(200)
                .set_body_bytes(b"<html>blocked in your region, please log in</html>".to_vec())
                .insert_header("content-type", "text/html"),
        )
        .await;
        let missing = f.register("/missing.png", ArtKind::Still).await;
        let page = f.register("/page.png", ArtKind::Still).await;

        assert!(matches!(
            f.cache.ensure(&missing).await,
            Err(NoirError::NotFound { .. })
        ));
        let (status, attempts, error) = f.status(&missing).await;
        assert_eq!((status.as_str(), attempts), ("failed", 1));
        assert!(
            error.as_deref().unwrap().starts_with("http_error: "),
            "{error:?}"
        );
        // a brand-new still is often a 404 only because the CDN is late: ten minutes, not a day
        let (next,): (i64,) =
            sqlx::query_as("SELECT next_attempt_at FROM artwork_cache WHERE cache_key = ?")
                .bind(&missing)
                .fetch_one(f.db.pool())
                .await
                .unwrap();
        let wait = next - now_secs();
        assert!((590..=600).contains(&wait), "{wait}");

        assert!(f.cache.ensure(&page).await.is_err());
        let (_, _, error) = f.status(&page).await;
        let error = error.unwrap();
        assert!(error.starts_with("not_an_image: "), "{error}");
        assert!(
            error.contains("text/html") && error.contains("200"),
            "the log says what came back instead: {error}"
        );

        let stats = f.cache.stats().await.unwrap();
        assert_eq!(stats.failed, 2);
        assert_eq!(
            stats.failures,
            vec![
                ("http_error".to_string(), 1),
                ("not_an_image".to_string(), 1)
            ]
        );
    }

    /// A write cut short (power loss, a full disk) or a file that something else touched must
    /// not stay in the cache as a picture that never shows.
    #[tokio::test]
    async fn a_damaged_cache_file_is_thrown_away_and_downloaded_again() {
        let f = fixture().await;
        f.serve(
            "/a.png",
            ResponseTemplate::new(200).set_body_bytes(png(500)),
        )
        .await;
        let key = f.register("/a.png", ArtKind::Still).await;
        let good = f.cache.ensure(&key).await.unwrap();
        let requests = || async { f.server.received_requests().await.unwrap().len() };
        assert_eq!(requests().await, 1);

        // cut short: the size no longer is the one stored
        std::fs::write(&good.path, &png(500)[..40]).unwrap();
        assert!(f.cache.lookup(&key).await.unwrap().is_none());
        let (status, _, error) = f.status(&key).await;
        assert_eq!(status, "pending");
        assert!(error.unwrap().starts_with("cache_read: "));
        assert!(!good.path.exists(), "the damaged file is gone");
        let fresh = f.cache.ensure(&key).await.unwrap();
        assert_eq!(fresh.bytes, png(500).len() as u64);
        assert_eq!(std::fs::read(&fresh.path).unwrap(), png(500));
        assert_eq!(requests().await, 2);

        // right size, wrong content: found when the image is first served in a new run
        let junk = vec![b'x'; png(500).len()];
        std::fs::write(&fresh.path, &junk).unwrap();
        let restarted = ArtworkCache::new(f.db.clone(), f.cache.dir().to_path_buf(), http());
        assert!(restarted.lookup(&key).await.unwrap().is_none());
        assert_eq!(f.status(&key).await.0, "pending");
        let healed = restarted.ensure(&key).await.unwrap();
        assert_eq!(std::fs::read(&healed.path).unwrap(), png(500));

        // a file that vanished from the disk
        std::fs::remove_file(&healed.path).unwrap();
        let again = restarted.ensure(&key).await.unwrap();
        assert_eq!(std::fs::read(&again.path).unwrap(), png(500));
        assert!(f.status(&key).await.2.is_none(), "a clean entry again");
    }

    #[tokio::test]
    async fn an_eviction_is_not_mistaken_for_damage() {
        let f = fixture().await;
        f.serve("/a.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        let key = f.register("/a.png", ArtKind::Poster).await;
        f.cache.ensure(&key).await.unwrap();
        f.cache.clear().await.unwrap();
        assert_eq!(f.status(&key).await.0, "evicted");
        assert!(f.cache.lookup(&key).await.unwrap().is_none());
        assert_eq!(
            f.status(&key).await.0,
            "evicted",
            "evicted images are fetched on demand only, never prefetched"
        );
    }

    /// What a refresh the viewer asked for is for: pictures that failed are tried again now.
    #[tokio::test]
    async fn refreshing_a_title_gives_its_failed_pictures_another_try() {
        let f = fixture().await;
        sqlx::query("INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)")
            .execute(f.db.pool())
            .await
            .unwrap();
        let mut keys = Vec::new();
        for p in ["/poster.png", "/still1.png", "/other.png"] {
            f.serve(p, ResponseTemplate::new(404)).await;
            let key = f.register(p, ArtKind::Still).await;
            assert!(f.cache.ensure(&key).await.is_err());
            keys.push(key);
        }
        for (i, (title, poster)) in [("Mine", Some(&keys[0])), ("Other", Some(&keys[2]))]
            .into_iter()
            .enumerate()
        {
            sqlx::query(
                "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, title, normalized_title, poster_cache_key, created_at, updated_at)
                 VALUES (1, ?1, ?1, 'series', ?2, ?2, ?2, ?3, 1, 1)",
            )
            .bind(format!("/lib/{i}"))
            .bind(title)
            .bind(poster)
            .execute(f.db.pool())
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO episodes(media_item_id, season_number, episode_number, still_cache_key, created_at, updated_at)
             VALUES (1, 1, 1, ?, 1, 1)",
        )
        .bind(&keys[1])
        .execute(f.db.pool())
        .await
        .unwrap();

        assert_eq!(f.cache.retry_failed_for_media(1).await.unwrap(), 2);
        assert_eq!(f.status(&keys[0]).await.0, "pending");
        assert_eq!(f.status(&keys[1]).await.0, "pending");
        assert_eq!(
            f.status(&keys[2]).await.0,
            "failed",
            "another title's pictures are left alone"
        );
    }

    #[tokio::test]
    async fn the_interface_reporting_a_broken_picture_gets_a_diagnosis() {
        let f = fixture().await;
        f.serve("/a.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        f.serve("/gone.png", ResponseTemplate::new(404)).await;
        let ok = f.register("/a.png", ArtKind::Still).await;
        let gone = f.register("/gone.png", ArtKind::Still).await;
        f.cache.ensure(&ok).await.unwrap();
        let _ = f.cache.ensure(&gone).await;

        let d = f.cache.diagnose(&ok).await.unwrap();
        assert_eq!(
            d.verdict, "file_ok",
            "{d:?}: the cache is fine, the drawing is not"
        );
        let d = f.cache.diagnose(&gone).await.unwrap();
        assert_eq!(d.verdict, "failed");
        assert!(d.detail.starts_with("http_error"), "{d:?}");
        assert_eq!(
            f.cache.diagnose(&"0".repeat(32)).await.unwrap().verdict,
            "unknown"
        );
        assert_eq!(f.cache.diagnose("../etc").await.unwrap().verdict, "unknown");

        // a file that rotted in the meantime is repaired by the question itself
        let file = f.cache.lookup(&ok).await.unwrap().unwrap();
        std::fs::write(&file.path, b"nope").unwrap();
        assert_eq!(f.cache.diagnose(&ok).await.unwrap().verdict, "repaired");
        assert_eq!(f.status(&ok).await.0, "pending");
    }

    #[tokio::test]
    async fn the_size_limit_evicts_the_least_recently_used_and_images_come_back_on_demand() {
        let f = fixture().await;
        let mut keys = Vec::new();
        for i in 0..4 {
            let p = format!("/img{i}.png");
            f.serve(
                &p,
                ResponseTemplate::new(200).set_body_bytes(png(1000 - 72 + i)),
            )
            .await;
            keys.push(f.register(&p, ArtKind::Poster).await);
        }
        for (i, k) in keys.iter().enumerate() {
            f.cache.ensure(k).await.unwrap();
            // oldest first, deterministic order
            sqlx::query("UPDATE artwork_cache SET last_access_at = ? WHERE cache_key = ?")
                .bind(1_000 + i as i64)
                .bind(k)
                .execute(f.db.pool())
                .await
                .unwrap();
        }
        let before = f.cache.stats().await.unwrap();
        assert_eq!(before.files, 4);
        // room for ~2.5 images: the two oldest must go
        let report = f.cache.enforce_limit(2_500).await.unwrap();
        assert_eq!(report.files, 2, "{report:?}");
        assert_eq!(f.status(&keys[0]).await.0, "evicted");
        assert_eq!(f.status(&keys[1]).await.0, "evicted");
        assert_eq!(f.status(&keys[3]).await.0, "ready");
        assert!(f.cache.stats().await.unwrap().bytes <= 2_500);
        // under the limit nothing happens
        assert_eq!(
            f.cache.enforce_limit(1 << 30).await.unwrap(),
            EvictReport::default()
        );

        // evicted images are not prefetched but are fetched when somebody looks
        let r = f
            .cache
            .prefetch_pending(10, 2, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(r, PrefetchReport::default());
        assert_eq!(
            f.cache.ensure(&keys[0]).await.unwrap().content_type,
            "image/png"
        );
        assert_eq!(f.status(&keys[0]).await.0, "ready");
    }

    #[tokio::test]
    async fn clearing_the_cache_removes_files_but_keeps_every_reference() {
        let f = fixture().await;
        f.serve("/a.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        f.serve("/b.png", ResponseTemplate::new(404)).await;
        let a = f.register("/a.png", ArtKind::Poster).await;
        let b = f.register("/b.png", ArtKind::Poster).await;
        f.cache.ensure(&a).await.unwrap();
        assert!(f.cache.ensure(&b).await.is_err());
        // a stray file and a half-written download are cleaned up as well
        std::fs::write(f.cache.dir().join(format!("{}.png", "c".repeat(32))), b"x").unwrap();
        std::fs::write(
            f.cache.dir().join(format!("{}.jpg.part", "d".repeat(32))),
            b"x",
        )
        .unwrap();
        std::fs::write(f.cache.dir().join("notes.txt"), b"not ours").unwrap();

        let report = f.cache.clear().await.unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(f.status(&a).await.0, "evicted");
        assert_eq!(
            f.status(&b).await.0,
            "pending",
            "failure history is forgotten"
        );
        let names: Vec<String> = std::fs::read_dir(f.cache.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec!["notes.txt"],
            "only files that are not ours remain"
        );
        assert_eq!(f.cache.stats().await.unwrap().files, 0);
    }

    #[tokio::test]
    async fn repair_reconciles_rows_and_files_after_outside_changes() {
        let f = fixture().await;
        f.serve("/a.png", ResponseTemplate::new(200).set_body_bytes(png(0)))
            .await;
        f.serve("/b.png", ResponseTemplate::new(200).set_body_bytes(png(1)))
            .await;
        let a = f.register("/a.png", ArtKind::Poster).await;
        let b = f.register("/b.png", ArtKind::Poster).await;
        let fa = f.cache.ensure(&a).await.unwrap();
        f.cache.ensure(&b).await.unwrap();
        std::fs::remove_file(&fa.path).unwrap();
        std::fs::write(
            f.cache.dir().join(format!("{}.webp", "e".repeat(32))),
            b"orphan",
        )
        .unwrap();
        assert_eq!(f.cache.repair().await.unwrap(), (1, 1));
        assert_eq!(f.status(&a).await.0, "evicted");
        assert_eq!(f.status(&b).await.0, "ready");
    }

    #[tokio::test]
    async fn only_unreferenced_and_old_images_are_purged() {
        let f = fixture().await;
        let on_poster = f.register("/poster.png", ArtKind::Poster).await;
        let in_extra = f.register("/cand.png", ArtKind::Candidate).await;
        let orphan = f.register("/orphan.png", ArtKind::Candidate).await;
        let fresh = f.register("/fresh.png", ArtKind::Candidate).await;
        f.serve(
            "/orphan.png",
            ResponseTemplate::new(200).set_body_bytes(png(0)),
        )
        .await;
        f.cache.ensure(&orphan).await.unwrap();
        sqlx::query("UPDATE artwork_cache SET created_at = 100 WHERE cache_key != ?")
            .bind(&fresh)
            .execute(f.db.pool())
            .await
            .unwrap();

        sqlx::query("INSERT INTO library_roots(path, created_at) VALUES ('/lib', 1)")
            .execute(f.db.pool())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO media_items(root_id, folder_path, folder_name, category, folder_title, title, normalized_title, poster_cache_key, extra, created_at, updated_at)
             VALUES (1, '/lib/A,movie', 'A,movie', 'movie', 'A', 'A', 'a', ?, ?, 1, 1)",
        )
        .bind(&on_poster)
        .bind(format!(r#"{{"candidates":[{{"poster":"{in_extra}"}}]}}"#))
        .execute(f.db.pool())
        .await
        .unwrap();

        assert_eq!(
            f.cache.purge_unreferenced(3600).await.unwrap(),
            1,
            "only the old orphan goes"
        );
        assert_eq!(f.status(&on_poster).await.0, "pending");
        assert_eq!(f.status(&in_extra).await.0, "pending");
        assert_eq!(f.status(&fresh).await.0, "pending");
        let gone: Option<(String,)> =
            sqlx::query_as("SELECT status FROM artwork_cache WHERE cache_key = ?")
                .bind(&orphan)
                .fetch_optional(f.db.pool())
                .await
                .unwrap();
        assert!(gone.is_none());
        assert!(
            std::fs::read_dir(f.cache.dir()).unwrap().next().is_none(),
            "its file is deleted too"
        );
    }
}
