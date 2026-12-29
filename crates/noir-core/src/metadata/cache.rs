//! The metadata cache: normalised provider responses stored in SQLite.
//!
//! * A fresh entry is served without any network traffic.
//! * An expired entry is revalidated (`If-None-Match` when the provider sent an
//!   `ETag`), and when the provider cannot be reached the old data is served
//!   instead of an error - "if a metadata request fails, retain previously cached
//!   information".
//! * Concurrent requests for the same key share one fetch.
//! * A forced refresh bypasses freshness but never destroys the old entry: it is
//!   only replaced after a successful response.

use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tracing::debug;

use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::models::Provider;
use crate::util::{now_secs, KeyedLocks};

/// What a fetch closure returns.
pub enum Fresh<T> {
    Modified {
        value: T,
        etag: Option<String>,
    },
    /// The provider confirmed that the cached copy is still current.
    NotModified,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fetched<T> {
    pub value: T,
    /// Served from the cache without asking the provider.
    pub from_cache: bool,
    /// The entry was expired and the provider could not be reached, so the old
    /// data is shown. The UI may label it as such.
    pub stale: bool,
    pub fetched_at: i64,
}

#[derive(Clone)]
pub struct MetaCache {
    db: Db,
    locks: KeyedLocks,
}

struct Row {
    payload: String,
    etag: Option<String>,
    fetched_at: i64,
    expires_at: i64,
}

impl MetaCache {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            locks: KeyedLocks::default(),
        }
    }

    async fn read(&self, provider: Provider, kind: &str, key: &str) -> Result<Option<Row>> {
        let row: Option<(String, Option<String>, i64, i64)> = sqlx::query_as(
            "SELECT payload, etag, fetched_at, expires_at FROM metadata_cache WHERE provider = ? AND kind = ? AND cache_key = ?",
        )
        .bind(provider.as_str())
        .bind(kind)
        .bind(key)
        .fetch_optional(self.db.pool())
        .await?;
        Ok(row.map(|(payload, etag, fetched_at, expires_at)| Row {
            payload,
            etag,
            fetched_at,
            expires_at,
        }))
    }

    /// Returns the entry whatever its age.
    pub async fn peek<T: DeserializeOwned>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
    ) -> Result<Option<Fetched<T>>> {
        let Some(row) = self.read(provider, kind, key).await? else {
            return Ok(None);
        };
        // An entry written by an incompatible version is treated as absent.
        let Ok(value) = serde_json::from_str::<T>(&row.payload) else {
            return Ok(None);
        };
        Ok(Some(Fetched {
            value,
            from_cache: true,
            stale: row.expires_at <= now_secs(),
            fetched_at: row.fetched_at,
        }))
    }

    pub async fn put<T: Serialize>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
        value: &T,
        ttl: Duration,
        etag: Option<&str>,
    ) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "INSERT INTO metadata_cache(provider, kind, cache_key, payload, etag, fetched_at, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(provider, kind, cache_key) DO UPDATE SET
                payload = excluded.payload, etag = excluded.etag,
                fetched_at = excluded.fetched_at, expires_at = excluded.expires_at",
        )
        .bind(provider.as_str())
        .bind(kind)
        .bind(key)
        .bind(serde_json::to_string(value)?)
        .bind(etag)
        .bind(now)
        .bind(now + ttl.as_secs() as i64)
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    async fn extend(&self, provider: Provider, kind: &str, key: &str, ttl: Duration) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "UPDATE metadata_cache SET fetched_at = ?, expires_at = ? WHERE provider = ? AND kind = ? AND cache_key = ?",
        )
        .bind(now)
        .bind(now + ttl.as_secs() as i64)
        .bind(provider.as_str())
        .bind(kind)
        .bind(key)
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Marks matching entries as expired without deleting them (they remain
    /// available as a fallback while offline).
    pub async fn invalidate(&self, provider: Option<Provider>) -> Result<u64> {
        let res = match provider {
            Some(p) => {
                sqlx::query("UPDATE metadata_cache SET expires_at = 0 WHERE provider = ?")
                    .bind(p.as_str())
                    .execute(self.db.pool())
                    .await?
            }
            None => {
                sqlx::query("UPDATE metadata_cache SET expires_at = 0")
                    .execute(self.db.pool())
                    .await?
            }
        };
        Ok(res.rows_affected())
    }

    /// Deletes cached provider responses ("Clear metadata cache"). Library items
    /// keep the metadata that was copied into them.
    pub async fn clear(&self) -> Result<u64> {
        let res = sqlx::query("DELETE FROM metadata_cache")
            .execute(self.db.pool())
            .await?;
        Ok(res.rows_affected())
    }

    /// `(entries, payload bytes)`
    pub async fn stats(&self) -> Result<(u32, u64)> {
        let (n, bytes): (i64, Option<i64>) =
            sqlx::query_as("SELECT COUNT(*), SUM(LENGTH(payload)) FROM metadata_cache")
                .fetch_one(self.db.pool())
                .await?;
        Ok((n.max(0) as u32, bytes.unwrap_or(0).max(0) as u64))
    }

    /// Housekeeping: drops entries that expired long ago (search results mostly).
    pub async fn purge_older_than(&self, age: Duration) -> Result<u64> {
        let cutoff = now_secs() - age.as_secs() as i64;
        let res = sqlx::query("DELETE FROM metadata_cache WHERE expires_at < ?")
            .bind(cutoff)
            .execute(self.db.pool())
            .await?;
        Ok(res.rows_affected())
    }

    /// The caching policy described in the module documentation.
    ///
    /// `fetch` receives the stored `ETag` (if any) and performs the real request.
    pub async fn fetch<T, F, Fut>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
        ttl: Duration,
        force: bool,
        fetch: F,
    ) -> Result<Fetched<T>>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(Option<String>) -> Fut,
        Fut: Future<Output = Result<Fresh<T>>>,
    {
        // Whoever comes second waits here and then finds a fresh entry.
        let _guard = self
            .locks
            .lock(&format!("{}:{kind}:{key}", provider.as_str()))
            .await;
        self.fetch_locked(provider, kind, key, ttl, force, fetch)
            .await
    }

    async fn fetch_locked<T, F, Fut>(
        &self,
        provider: Provider,
        kind: &str,
        key: &str,
        ttl: Duration,
        force: bool,
        fetch: F,
    ) -> Result<Fetched<T>>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(Option<String>) -> Fut,
        Fut: Future<Output = Result<Fresh<T>>>,
    {
        let existing = self.read(provider, kind, key).await?;
        let parsed: Option<(T, &Row)> = existing
            .as_ref()
            .and_then(|r| serde_json::from_str::<T>(&r.payload).ok().map(|v| (v, r)));
        if let Some((value, row)) = &parsed {
            if !force && row.expires_at > now_secs() {
                return Ok(Fetched {
                    value: serde_json::from_str(&row.payload)?,
                    from_cache: true,
                    stale: false,
                    fetched_at: row.fetched_at,
                });
            }
            let _ = value;
        }
        let etag = parsed.as_ref().and_then(|(_, r)| r.etag.clone());
        match fetch(etag).await {
            Ok(Fresh::Modified { value, etag }) => {
                self.put(provider, kind, key, &value, ttl, etag.as_deref())
                    .await?;
                Ok(Fetched {
                    value,
                    from_cache: false,
                    stale: false,
                    fetched_at: now_secs(),
                })
            }
            Ok(Fresh::NotModified) => match parsed {
                Some((value, row)) => {
                    let fetched_at = row.fetched_at;
                    self.extend(provider, kind, key, ttl).await?;
                    debug!(
                        provider = provider.as_str(),
                        kind, "cache entry revalidated"
                    );
                    Ok(Fetched {
                        value,
                        from_cache: true,
                        stale: false,
                        fetched_at,
                    })
                }
                None => Err(NoirError::Provider {
                    provider: provider.as_str().to_string(),
                    detail:
                        "the server reported 'not modified' for something that was never cached"
                            .into(),
                }),
            },
            Err(e) => {
                let transient = matches!(
                    e,
                    NoirError::Offline { .. }
                        | NoirError::Network { .. }
                        | NoirError::RateLimited { .. }
                        | NoirError::Provider { .. }
                );
                match parsed {
                    Some((value, row)) if transient && !force => {
                        debug!(
                            provider = provider.as_str(),
                            kind, "serving stale cache entry: {e}"
                        );
                        Ok(Fetched {
                            value,
                            from_cache: true,
                            stale: true,
                            fetched_at: row.fetched_at,
                        })
                    }
                    _ => Err(e),
                }
            }
        }
    }
}

/// The keys of the cached provider responses, built in one place.
///
/// The metadata service writes entries under these keys, and the Missing Media Manager looks for the entries
/// that belong to a title it removes by the same words. Keeping both on the same functions means the one cannot
/// drift away from the other, and the exact text is pinned by a test below: a cache written by an older version
/// must stay readable, so these strings must never change.
pub mod keys {
    use std::fmt::Debug;

    pub fn tmdb_search(
        kind: &str,
        norm: &str,
        year: &dyn Debug,
        language: &str,
        adult: bool,
    ) -> String {
        format!("{kind}|{norm}|{year:?}|{language}|{adult}")
    }

    pub fn anilist_search(
        norm: &str,
        category: &str,
        all_formats: bool,
        title_language: &dyn Debug,
        adult: bool,
    ) -> String {
        format!("{norm}|{category}|{all_formats}|{title_language:?}|{adult}")
    }

    pub fn tmdb_details(kind: &str, id: &str, language: &str) -> String {
        format!("{kind}:{id}:{language}")
    }

    pub fn tmdb_season(id: &str, season: i32, language: &str) -> String {
        format!("tv:{id}:s{season}:{language}")
    }

    pub fn anilist_details(id: &str, title_language: &dyn Debug, adult: bool) -> String {
        format!("{id}:{title_language:?}:{adult}")
    }

    /// Every `details` and `season` key of one TMDB title starts with one of these (a film and a series
    /// can share a number, so both namespaces are named).
    pub fn tmdb_title_prefixes(id: &str) -> [String; 2] {
        [format!("tv:{id}:"), format!("movie:{id}:")]
    }

    /// Every `details` key of one AniList entry starts with this.
    pub fn anilist_title_prefix(id: &str) -> String {
        format!("{id}:")
    }

    /// `LIKE` patterns for the `search` keys that were made for the normalised title `norm`: it is the first
    /// field of an AniList key and an inner field of a TMDB key.
    pub fn search_patterns(norm: &str) -> [String; 2] {
        [format!("{norm}|%"), format!("%|{norm}|%")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings::TitleLanguage;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    async fn cache() -> MetaCache {
        MetaCache::new(Db::open_in_memory().await.unwrap())
    }

    const TTL: Duration = Duration::from_secs(3600);

    async fn fetch_value(
        c: &MetaCache,
        key: &str,
        force: bool,
        calls: &AtomicU32,
        result: Result<Fresh<String>>,
    ) -> Result<Fetched<String>> {
        c.fetch(Provider::Tmdb, "details", key, TTL, force, |_etag| async {
            calls.fetch_add(1, Ordering::SeqCst);
            result
        })
        .await
    }

    fn modified(v: &str, etag: Option<&str>) -> Result<Fresh<String>> {
        Ok(Fresh::Modified {
            value: v.to_string(),
            etag: etag.map(str::to_string),
        })
    }

    #[tokio::test]
    async fn fresh_entries_are_served_without_a_request() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        let a = fetch_value(&c, "1", false, &calls, modified("first", None))
            .await
            .unwrap();
        assert!(!a.from_cache && !a.stale);
        let b = fetch_value(&c, "1", false, &calls, modified("second", None))
            .await
            .unwrap();
        assert_eq!(b.value, "first");
        assert!(b.from_cache && !b.stale);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // a different key is a different entry
        let other = fetch_value(&c, "2", false, &calls, modified("other", None))
            .await
            .unwrap();
        assert_eq!(other.value, "other");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn expired_entries_are_refetched_and_replaced() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        fetch_value(&c, "1", false, &calls, modified("old", None))
            .await
            .unwrap();
        c.invalidate(None).await.unwrap();
        let r = fetch_value(&c, "1", false, &calls, modified("new", None))
            .await
            .unwrap();
        assert_eq!((r.value.as_str(), r.from_cache), ("new", false));
        assert_eq!(
            c.peek::<String>(Provider::Tmdb, "details", "1")
                .await
                .unwrap()
                .unwrap()
                .value,
            "new"
        );
    }

    #[tokio::test]
    async fn a_failing_provider_falls_back_to_the_stale_entry() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        fetch_value(&c, "1", false, &calls, modified("kept", None))
            .await
            .unwrap();
        c.invalidate(None).await.unwrap();
        for err in [
            NoirError::Offline {
                provider: "TMDB".into(),
            },
            NoirError::Network {
                provider: "TMDB".into(),
                detail: "x".into(),
            },
            NoirError::RateLimited {
                provider: "TMDB".into(),
                retry_after_secs: 5,
            },
            NoirError::Provider {
                provider: "TMDB".into(),
                detail: "HTTP 500".into(),
            },
        ] {
            let r = fetch_value(&c, "1", false, &calls, Err(err)).await.unwrap();
            assert_eq!(r.value, "kept");
            assert!(r.stale && r.from_cache);
        }
        // credentials errors are not "the provider is down": the user has to fix them
        let err = fetch_value(
            &c,
            "1",
            false,
            &calls,
            Err(NoirError::InvalidCredentials {
                provider: "TMDB".into(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, NoirError::InvalidCredentials { .. }));
    }

    #[tokio::test]
    async fn without_any_cached_data_the_error_is_reported() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        let err = fetch_value(
            &c,
            "1",
            false,
            &calls,
            Err(NoirError::Offline {
                provider: "TMDB".into(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, NoirError::Offline { .. }));
    }

    #[tokio::test]
    async fn a_forced_refresh_reports_failures_but_keeps_the_old_entry() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        fetch_value(&c, "1", false, &calls, modified("kept", None))
            .await
            .unwrap();
        let err = fetch_value(
            &c,
            "1",
            true,
            &calls,
            Err(NoirError::Offline {
                provider: "TMDB".into(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, NoirError::Offline { .. }));
        let still = c
            .peek::<String>(Provider::Tmdb, "details", "1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            still.value, "kept",
            "a failed refresh must not destroy cached data"
        );
        // and a successful forced refresh replaces it even though the entry was fresh
        let r = fetch_value(&c, "1", true, &calls, modified("renewed", None))
            .await
            .unwrap();
        assert_eq!(r.value, "renewed");
    }

    #[tokio::test]
    async fn etags_are_sent_and_not_modified_extends_the_entry() {
        let c = cache().await;
        c.fetch(
            Provider::Anilist,
            "details",
            "7",
            TTL,
            false,
            |etag| async move {
                assert_eq!(etag, None);
                modified("v1", Some("\"abc\""))
            },
        )
        .await
        .unwrap();
        c.invalidate(Some(Provider::Anilist)).await.unwrap();
        let seen = Arc::new(Mutex::new(None));
        let seen2 = seen.clone();
        let r = c
            .fetch::<String, _, _>(
                Provider::Anilist,
                "details",
                "7",
                TTL,
                false,
                |etag| async move {
                    *seen2.lock().unwrap() = etag;
                    Ok(Fresh::NotModified)
                },
            )
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap().as_deref(), Some("\"abc\""));
        assert_eq!(r.value, "v1");
        assert!(r.from_cache && !r.stale);
        // revalidated: fresh again, so no further request is made
        let calls = AtomicU32::new(0);
        let again = c
            .fetch::<String, _, _>(Provider::Anilist, "details", "7", TTL, false, |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                modified("v2", None)
            })
            .await
            .unwrap();
        assert_eq!(again.value, "v1");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn concurrent_requests_for_one_key_share_a_single_fetch() {
        let c = cache().await;
        let calls = Arc::new(AtomicU32::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = c.clone();
            let calls = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.fetch(Provider::Tmdb, "details", "same", TTL, false, |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    modified("shared", None)
                })
                .await
                .unwrap()
                .value
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), "shared");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(c.locks.is_empty(), "locks must not accumulate");
    }

    #[tokio::test]
    async fn incompatible_payloads_are_ignored_and_replaced() {
        let c = cache().await;
        c.put(
            Provider::Tmdb,
            "details",
            "1",
            &serde_json::json!({"unexpected": true}),
            TTL,
            None,
        )
        .await
        .unwrap();
        let calls = AtomicU32::new(0);
        let r = fetch_value(&c, "1", false, &calls, modified("fresh", None))
            .await
            .unwrap();
        assert_eq!(r.value, "fresh");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn clearing_and_stats() {
        let c = cache().await;
        let calls = AtomicU32::new(0);
        fetch_value(&c, "1", false, &calls, modified("abc", None))
            .await
            .unwrap();
        fetch_value(&c, "2", false, &calls, modified("defg", None))
            .await
            .unwrap();
        let (n, bytes) = c.stats().await.unwrap();
        assert_eq!(n, 2);
        assert!(bytes >= 9);
        assert_eq!(c.clear().await.unwrap(), 2);
        assert_eq!(c.stats().await.unwrap(), (0, 0));
        assert_eq!(c.purge_older_than(Duration::from_secs(1)).await.unwrap(), 0);
    }
    #[test]
    fn the_keys_keep_the_exact_text_older_caches_were_written_with() {
        assert_eq!(keys::tmdb_details("tv", "1399", "en-US"), "tv:1399:en-US");
        assert_eq!(keys::tmdb_details("movie", "550", "ar"), "movie:550:ar");
        assert_eq!(keys::tmdb_season("1399", 2, "en-US"), "tv:1399:s2:en-US");
        assert_eq!(
            keys::anilist_details("16498", &TitleLanguage::English, false),
            "16498:English:false"
        );
        assert_eq!(
            keys::tmdb_search("tv", "breaking bad", &Some(2008), "en-US", false),
            "tv|breaking bad|Some(2008)|en-US|false"
        );
        assert_eq!(
            keys::tmdb_search("movie", "heat", &None::<i32>, "en-US", true),
            "movie|heat|None|en-US|true"
        );
        assert_eq!(
            keys::anilist_search(
                "attack on titan",
                "anime",
                false,
                &TitleLanguage::Romaji,
                false
            ),
            "attack on titan|anime|false|Romaji|false"
        );
    }

    #[test]
    fn a_titles_prefixes_cover_its_details_and_seasons_and_nothing_of_another_title() {
        let [tv, movie] = keys::tmdb_title_prefixes("1399");
        assert!(keys::tmdb_details("tv", "1399", "en-US").starts_with(&tv));
        assert!(keys::tmdb_season("1399", 3, "en-US").starts_with(&tv));
        assert!(keys::tmdb_details("movie", "1399", "en-US").starts_with(&movie));
        assert!(!keys::tmdb_details("tv", "13990", "en-US").starts_with(&tv));
        assert!(!keys::tmdb_details("tv", "139", "en-US").starts_with(&tv));
        let ani = keys::anilist_title_prefix("16498");
        assert!(keys::anilist_details("16498", &TitleLanguage::English, false).starts_with(&ani));
        assert!(!keys::anilist_details("164980", &TitleLanguage::English, false).starts_with(&ani));
    }
}
