//! Removing library items that are missing from the disk, for good.
//!
//! An item whose files are all gone stays in the library, marked "Files missing": a drive that is not
//! plugged in must not cost anybody their watch history. The Missing Media Manager is the deliberate end
//! of that. The person looks at the list, picks titles and confirms, and [`purge_missing`] removes each of
//! them completely - and nothing else.
//!
//! What goes, per title, in ONE transaction (all of it or none of it):
//!   * the media row with its seasons, episodes (titles included), file records, watch progress, watch
//!     history, favourite mark, queued refresh and discovery records;
//!   * the cached TMDB / AniList responses that were only there for that title (a response another title
//!     still uses stays);
//!   * the artwork records of pictures nothing else uses - and, once the transaction has committed, their
//!     files. A picture a remaining title, season, episode or stored provider list still shows stays.
//!
//! What never goes: video files and folders on the disk (nothing in this module deletes, moves or opens
//! one for writing), the rows of every other title, and anything shared.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use sqlx::{Row, SqliteConnection};
use tracing::{info, warn};

use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::metadata::artwork;
use crate::metadata::cache::keys;
use crate::models::{
    Category, MediaExtra, MissingMediaItem, PurgeReport, PurgeSkip, PurgeSkipReason,
};
use crate::util::normalize_title;

/// More titles than this in one request is a mistake, not a selection.
pub const MAX_BATCH: usize = 10_000;

/// How long the disk may take to say whether any of an item's files is there.
const DISK_CHECK_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a library folder may take to answer "can you be read?" (an unplugged network drive does not).
const ROOT_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// `true` when `path` is a folder that can be listed right now.
pub async fn dir_readable(path: &str) -> bool {
    let p = PathBuf::from(path);
    let probe = tokio::task::spawn_blocking(move || std::fs::read_dir(p).is_ok());
    matches!(
        tokio::time::timeout(ROOT_CHECK_TIMEOUT, probe).await,
        Ok(Ok(true))
    )
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

/// Every item marked "Files missing", in the order the manager shows them: anime, anime films, series, films,
/// each A-Z.
pub async fn list_missing(db: &Db) -> Result<Vec<MissingMediaItem>> {
    let rows = sqlx::query(
        "SELECT m.id, m.category, m.title, COALESCE(m.release_year, m.folder_year) AS year,
                m.poster_cache_key AS poster, m.folder_path, r.path AS library_folder, m.updated_at,
                (SELECT COUNT(*) FROM file_entries f WHERE f.media_item_id = m.id) AS files,
                (SELECT COUNT(*) FROM watch_progress w WHERE w.media_item_id = m.id AND w.watched = 1) AS watched,
                (SELECT MAX(f.missing_since) FROM file_entries f WHERE f.media_item_id = m.id) AS missing_since,
                (fav.media_item_id IS NOT NULL) AS favorite
           FROM media_items m
           JOIN library_roots r ON r.id = m.root_id
           LEFT JOIN favorites fav ON fav.media_item_id = m.id
          WHERE m.missing_on_disk = 1
          ORDER BY CASE m.category WHEN 'anime' THEN 0 WHEN 'anime-movie' THEN 1 WHEN 'series' THEN 2 ELSE 3 END,
                   m.normalized_title, m.id",
    )
    .fetch_all(db.pool())
    .await?;

    let mut readable: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let library_folder: String = r.get("library_folder");
        let available = match readable.get(&library_folder) {
            Some(known) => *known,
            None => {
                let now_readable = dir_readable(&library_folder).await;
                readable.insert(library_folder.clone(), now_readable);
                now_readable
            }
        };
        let updated_at: i64 = r.get("updated_at");
        let missing_since: Option<i64> = r.get("missing_since");
        out.push(MissingMediaItem {
            id: r.get("id"),
            category: r.get::<Category, _>("category"),
            title: r.get("title"),
            year: r.get::<Option<i64>, _>("year").map(|y| y as i32),
            poster: r.get("poster"),
            folder_path: r.get("folder_path"),
            library_folder,
            library_folder_available: available,
            files_on_record: r.get::<i64, _>("files").max(0) as u32,
            watched_episodes: r.get::<i64, _>("watched").max(0) as u32,
            favorite: r.get::<bool, _>("favorite"),
            missing_since: missing_since.or(Some(updated_at)),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The purge
// ---------------------------------------------------------------------------

/// What the disk says about an item's recorded files.
enum Disk {
    /// At least one of them can be opened: the item is not missing, the flag is out of date.
    Present,
    /// None can.
    Absent,
    /// The disk did not answer in time.
    Unknown,
}

async fn files_on_disk(paths: Vec<String>) -> Disk {
    if paths.is_empty() {
        return Disk::Absent;
    }
    let probe = tokio::task::spawn_blocking(move || {
        // "Present" is the scanner's own word for it: the file can be looked at. Any error - not found, a
        // vanished drive, no permission - is "not there", exactly as the scan that flagged the item saw it.
        paths.iter().any(|p| std::fs::metadata(p).is_ok())
    });
    match tokio::time::timeout(DISK_CHECK_TIMEOUT, probe).await {
        Ok(Ok(true)) => Disk::Present,
        Ok(Ok(false)) => Disk::Absent,
        _ => Disk::Unknown,
    }
}

fn skip(id: i64, title: Option<String>, reason: PurgeSkipReason) -> PurgeSkip {
    PurgeSkip { id, title, reason }
}

/// What the removed titles had that other titles may share. Collected while their rows still exist, judged
/// against what is left once they are gone.
#[derive(Default)]
struct Trail {
    artwork: BTreeSet<String>,
    /// `(provider, id)` pairs: `("tmdb", "1399")`.
    providers: BTreeSet<(String, String)>,
    titles: BTreeSet<String>,
}

/// Removes the given items - if, and only if, each is still marked missing, none of its files is on the
/// disk, and it is not in `busy` (playing). Items that fail those checks are reported in `skipped` and left
/// exactly as they were. `artwork_dir` is where the cached pictures live.
pub async fn purge_missing(
    db: &Db,
    artwork_dir: &Path,
    ids: &[i64],
    busy: &HashSet<i64>,
) -> Result<PurgeReport> {
    let mut wanted: Vec<i64> = Vec::with_capacity(ids.len());
    let mut seen = HashSet::new();
    for &id in ids {
        if seen.insert(id) {
            wanted.push(id);
        }
    }
    if wanted.is_empty() {
        return Err(NoirError::invalid("Nothing is selected."));
    }
    if wanted.len() > MAX_BATCH {
        return Err(NoirError::invalid(format!(
            "Select at most {MAX_BATCH} items at a time."
        )));
    }

    let mut report = PurgeReport::default();

    // 1. What the disk says. This happens before the transaction: it can be slow, and the write lock
    //    should not be held while waiting for a drive.
    let mut cleared: Vec<i64> = Vec::new();
    for id in wanted {
        let head: Option<(String, bool)> =
            sqlx::query_as("SELECT title, missing_on_disk FROM media_items WHERE id = ?")
                .bind(id)
                .fetch_optional(db.pool())
                .await?;
        let Some((title, missing)) = head else {
            report
                .skipped
                .push(skip(id, None, PurgeSkipReason::NotFound));
            continue;
        };
        if busy.contains(&id) {
            report
                .skipped
                .push(skip(id, Some(title), PurgeSkipReason::InUse));
            continue;
        }
        if !missing {
            report
                .skipped
                .push(skip(id, Some(title), PurgeSkipReason::NotMissing));
            continue;
        }
        let paths: Vec<(String,)> =
            sqlx::query_as("SELECT path FROM file_entries WHERE media_item_id = ?")
                .bind(id)
                .fetch_all(db.pool())
                .await?;
        match files_on_disk(paths.into_iter().map(|p| p.0).collect()).await {
            Disk::Absent => cleared.push(id),
            Disk::Present => report
                .skipped
                .push(skip(id, Some(title), PurgeSkipReason::FilesBack)),
            Disk::Unknown => {
                report
                    .skipped
                    .push(skip(id, Some(title), PurgeSkipReason::Unverified))
            }
        }
    }

    // 2. The transaction. It takes the write lock at once, so nothing can change under it, and anything
    //    that fails before `commit` rolls all of it back.
    let mut tx = db.begin().await?;
    let mut trail = Trail::default();
    for id in cleared {
        // The flag is read again under the lock: a scan may have found the files since step 1.
        let head: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT title, folder_path, missing_on_disk FROM media_items WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((title, folder_path, missing)) = head else {
            report
                .skipped
                .push(skip(id, None, PurgeSkipReason::NotFound));
            continue;
        };
        if !missing {
            report
                .skipped
                .push(skip(id, Some(title), PurgeSkipReason::NotMissing));
            continue;
        }
        remove_item(&mut tx, id, &folder_path, &mut trail, &mut report).await?;
        report.removed_ids.push(id);
    }
    report.removed = report.removed_ids.len() as u32;

    let mut doomed: Vec<(Option<String>, i64)> = Vec::new();
    if !report.removed_ids.is_empty() {
        report.metadata_entries_removed = forget_provider_responses(&mut tx, &trail).await?;
        doomed = forget_artwork(&mut tx, &trail.artwork).await?;
        report.artwork_removed = doomed.len() as u32;
    }
    tx.commit().await?;

    // 3. The files of the pictures that lost their record. The database is already consistent; a file that
    //    cannot be deleted now is a stray that the next cache check removes.
    for (local, bytes) in doomed {
        let Some(name) = local else { continue };
        if !plain_file_name(&name) {
            warn!(
                name,
                "artwork file name is not a plain file name; left alone"
            );
            report.artwork_files_left += 1;
            continue;
        }
        match tokio::fs::remove_file(artwork_dir.join(&name)).await {
            Ok(()) => report.artwork_bytes_freed += bytes.max(0) as u64,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                warn!(name, "could not delete a cached picture: {e}");
                report.artwork_files_left += 1;
            }
        }
    }

    info!(
        removed = report.removed,
        skipped = report.skipped.len(),
        episodes = report.episodes_removed,
        artwork = report.artwork_removed,
        "missing library items removed"
    );
    Ok(report)
}

/// Only ever a name inside the artwork folder: no separators, no `..`, no drive.
fn plain_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    )
}

async fn delete_where(conn: &mut SqliteConnection, sql: &str, id: i64) -> Result<u64> {
    Ok(sqlx::query(sql)
        .bind(id)
        .execute(&mut *conn)
        .await?
        .rows_affected())
}

/// Deletes one item and everything that hangs off it. The children go first and in an order that never
/// needs a cascade, so the result does not depend on `ON DELETE` rules; the final delete of the media row
/// is where the schema's cascades would catch anything a later migration adds.
async fn remove_item(
    conn: &mut SqliteConnection,
    id: i64,
    folder_path: &str,
    trail: &mut Trail,
    report: &mut PurgeReport,
) -> Result<()> {
    trail.artwork.extend(artwork_keys_of(conn, id).await?);
    trail.providers.extend(provider_pairs_of(conn, id).await?);
    trail.titles.extend(titles_of(conn, id).await?);

    report.watch_records_removed += delete_where(
        conn,
        "DELETE FROM watch_history WHERE media_item_id = ?",
        id,
    )
    .await? as u32;
    report.watch_records_removed += delete_where(
        conn,
        "DELETE FROM watch_progress WHERE media_item_id = ?",
        id,
    )
    .await? as u32;
    report.files_forgotten +=
        delete_where(conn, "DELETE FROM file_entries WHERE media_item_id = ?", id).await? as u32;
    report.episodes_removed +=
        delete_where(conn, "DELETE FROM episodes WHERE media_item_id = ?", id).await? as u32;
    delete_where(conn, "DELETE FROM seasons WHERE media_item_id = ?", id).await?;
    delete_where(conn, "DELETE FROM favorites WHERE media_item_id = ?", id).await?;
    delete_where(
        conn,
        "DELETE FROM refresh_queue WHERE media_item_id = ?",
        id,
    )
    .await?;
    delete_where(conn, "DELETE FROM discoveries WHERE media_item_id = ?", id).await?;
    // what was found or ignored about this very folder
    sqlx::query("DELETE FROM discoveries WHERE folder_path = ?")
        .bind(folder_path)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM ignored_discoveries WHERE folder_path = ?")
        .bind(folder_path)
        .execute(&mut *conn)
        .await?;
    delete_where(conn, "DELETE FROM media_items WHERE id = ?", id).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// What an item referred to
// ---------------------------------------------------------------------------

/// The 32-character artwork keys written anywhere in `text` (the provider lists stored as JSON on an item).
fn quoted_keys(text: &str) -> BTreeSet<String> {
    let bytes = text.as_bytes();
    let is_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if is_hex(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_hex(bytes[i]) {
                i += 1;
            }
            if i - start == artwork::KEY_LEN {
                out.insert(text[start..i].to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

async fn artwork_keys_of(conn: &mut SqliteConnection, id: i64) -> Result<BTreeSet<String>> {
    let mut keys: BTreeSet<String> = BTreeSet::new();
    let items: Vec<(Option<String>, Option<String>, String)> = sqlx::query_as(
        "SELECT poster_cache_key, backdrop_cache_key, extra FROM media_items WHERE id = ?",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for (poster, backdrop, extra) in items {
        keys.extend(poster);
        keys.extend(backdrop);
        keys.extend(quoted_keys(&extra));
    }
    let seasons: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT poster_cache_key, backdrop_cache_key FROM seasons WHERE media_item_id = ?",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for (poster, backdrop) in seasons {
        keys.extend(poster);
        keys.extend(backdrop);
    }
    let stills: Vec<(String,)> = sqlx::query_as(
        "SELECT still_cache_key FROM episodes WHERE media_item_id = ? AND still_cache_key IS NOT NULL",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    keys.extend(stills.into_iter().map(|s| s.0));
    keys.retain(|k| artwork::is_valid_key(k));
    Ok(keys)
}

/// The provider entries an item is tied to: its own match, the ids the providers gave for it, the provider
/// it takes episode data from, and the entry behind each of its seasons.
fn provider_pairs(
    provider: Option<&str>,
    external_id: Option<&str>,
    external_ids: &str,
    extra: &str,
) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let mut add = |provider: &str, id: &str| {
        let provider = provider.to_ascii_lowercase();
        // ids are numbers; anything else is not ours to build a search pattern from
        if matches!(provider.as_str(), "tmdb" | "anilist")
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            out.insert((provider, id.to_string()));
        }
    };
    if let (Some(p), Some(id)) = (provider, external_id) {
        add(p, id);
    }
    if let Ok(ids) = serde_json::from_str::<BTreeMap<String, String>>(external_ids) {
        for (p, id) in &ids {
            add(p, id);
        }
    }
    if let Ok(extra) = serde_json::from_str::<MediaExtra>(extra) {
        if let Some(fallback) = extra.fallback {
            add(fallback.provider.as_str(), &fallback.external_id);
        }
    }
    out
}

async fn provider_pairs_of(
    conn: &mut SqliteConnection,
    id: i64,
) -> Result<BTreeSet<(String, String)>> {
    let mut out = BTreeSet::new();
    let items: Vec<(Option<String>, Option<String>, String, String)> = sqlx::query_as(
        "SELECT metadata_provider, external_metadata_id, external_ids, extra FROM media_items WHERE id = ?",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for (p, ext, ids, extra) in items {
        out.extend(provider_pairs(p.as_deref(), ext.as_deref(), &ids, &extra));
    }
    let seasons: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT source, external_id FROM seasons WHERE media_item_id = ?")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    for (source, ext) in seasons {
        out.extend(provider_pairs(
            source.as_deref(),
            ext.as_deref(),
            "{}",
            "{}",
        ));
    }
    Ok(out)
}

/// The normalised titles a provider search may have been made with for this item.
async fn titles_of(conn: &mut SqliteConnection, id: i64) -> Result<BTreeSet<String>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT normalized_title, folder_title FROM media_items WHERE id = ?")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    let mut out = BTreeSet::new();
    for (normalized, folder_title) in rows {
        out.insert(normalized);
        out.insert(normalize_title(&folder_title));
    }
    out.retain(|t| !t.is_empty());
    Ok(out)
}

// ---------------------------------------------------------------------------
// Cleaning up what only the removed titles used
// ---------------------------------------------------------------------------

/// What a title that stays says about the provider answers it relies on.
#[derive(sqlx::FromRow)]
struct StayingTitle {
    metadata_provider: Option<String>,
    external_metadata_id: Option<String>,
    external_ids: String,
    extra: String,
    normalized_title: String,
    folder_title: String,
}

/// Deletes the cached provider responses that were made for the removed titles, unless a title that stays
/// uses them too. Returns how many entries went.
async fn forget_provider_responses(conn: &mut SqliteConnection, trail: &Trail) -> Result<u32> {
    if trail.providers.is_empty() && trail.titles.is_empty() {
        return Ok(0);
    }
    // what the titles that are left refer to, found the same way
    let mut still_ids: HashSet<(String, String)> = HashSet::new();
    let mut still_titles: HashSet<String> = HashSet::new();
    let items: Vec<StayingTitle> = sqlx::query_as(
        "SELECT metadata_provider, external_metadata_id, external_ids, extra, normalized_title, folder_title
           FROM media_items",
    )
    .fetch_all(&mut *conn)
    .await?;
    for item in items {
        still_ids.extend(provider_pairs(
            item.metadata_provider.as_deref(),
            item.external_metadata_id.as_deref(),
            &item.external_ids,
            &item.extra,
        ));
        still_titles.insert(item.normalized_title);
        still_titles.insert(normalize_title(&item.folder_title));
    }
    let seasons: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT source, external_id FROM seasons WHERE external_id IS NOT NULL")
            .fetch_all(&mut *conn)
            .await?;
    for (source, ext) in seasons {
        still_ids.extend(provider_pairs(
            source.as_deref(),
            ext.as_deref(),
            "{}",
            "{}",
        ));
    }

    let mut removed = 0u64;
    for (provider, id) in trail.providers.iter().filter(|p| !still_ids.contains(*p)) {
        let res = match provider.as_str() {
            "tmdb" => {
                let [tv, movie] = keys::tmdb_title_prefixes(id);
                sqlx::query(
                    "DELETE FROM metadata_cache
                      WHERE provider = 'tmdb' AND kind IN ('details', 'season')
                        AND (substr(cache_key, 1, length(?1)) = ?1 OR substr(cache_key, 1, length(?2)) = ?2)",
                )
                .bind(tv)
                .bind(movie)
                .execute(&mut *conn)
                .await?
            }
            _ => {
                let prefix = keys::anilist_title_prefix(id);
                sqlx::query(
                    "DELETE FROM metadata_cache
                      WHERE provider = 'anilist' AND kind = 'details' AND substr(cache_key, 1, length(?1)) = ?1",
                )
                .bind(prefix)
                .execute(&mut *conn)
                .await?
            }
        };
        removed += res.rows_affected();
    }
    for norm in trail.titles.iter().filter(|t| !still_titles.contains(*t)) {
        // a normalised title is letters, digits and single spaces; refuse anything that could act as a wildcard
        if norm.contains(['%', '_', '\\', '|']) {
            continue;
        }
        let [starts, inside] = keys::search_patterns(norm);
        let res = sqlx::query(
            "DELETE FROM metadata_cache WHERE kind = 'search' AND (cache_key LIKE ?1 OR cache_key LIKE ?2)",
        )
        .bind(starts)
        .bind(inside)
        .execute(&mut *conn)
        .await?;
        removed += res.rows_affected();
    }
    Ok(removed.min(u64::from(u32::MAX)) as u32)
}

/// Every artwork key that something in the library still shows.
async fn referenced_artwork(conn: &mut SqliteConnection) -> Result<HashSet<String>> {
    let mut used: HashSet<String> = HashSet::new();
    let items: Vec<(Option<String>, Option<String>, String)> =
        sqlx::query_as("SELECT poster_cache_key, backdrop_cache_key, extra FROM media_items")
            .fetch_all(&mut *conn)
            .await?;
    for (poster, backdrop, extra) in items {
        used.extend(poster);
        used.extend(backdrop);
        used.extend(quoted_keys(&extra));
    }
    let seasons: Vec<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT poster_cache_key, backdrop_cache_key FROM seasons")
            .fetch_all(&mut *conn)
            .await?;
    for (poster, backdrop) in seasons {
        used.extend(poster);
        used.extend(backdrop);
    }
    let stills: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT still_cache_key FROM episodes WHERE still_cache_key IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    used.extend(stills.into_iter().map(|s| s.0));
    Ok(used)
}

/// Deletes the artwork records of the pictures the removed titles used and nothing else shows. Returns
/// `(file name, bytes)` of each, for the files to be deleted after the commit.
///
/// Whether the picture is old or new makes no difference: this runs inside the write transaction that
/// removes the titles, so a title another job is attaching the same picture to either committed first (and
/// is seen here as a user of it) or commits after this one (and registers the picture again).
async fn forget_artwork(
    conn: &mut SqliteConnection,
    candidates: &BTreeSet<String>,
) -> Result<Vec<(Option<String>, i64)>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let used = referenced_artwork(conn).await?;
    let mut doomed = Vec::new();
    for key in candidates.iter().filter(|k| !used.contains(*k)) {
        let row: Option<(Option<String>, i64)> =
            sqlx::query_as("SELECT local_path, bytes FROM artwork_cache WHERE cache_key = ?")
                .bind(key)
                .fetch_optional(&mut *conn)
                .await?;
        let Some((local, bytes)) = row else {
            continue;
        };
        sqlx::query("DELETE FROM artwork_cache WHERE cache_key = ?")
            .bind(key)
            .execute(&mut *conn)
            .await?;
        doomed.push((local, bytes));
    }
    Ok(doomed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::cache::keys;
    use crate::testutil;

    fn key(n: u32) -> String {
        format!("{n:032x}")
    }

    struct Rig {
        db: Db,
        art: tempfile::TempDir,
    }

    impl Rig {
        async fn new() -> Self {
            Self {
                db: testutil::db().await,
                art: tempfile::tempdir().unwrap(),
            }
        }

        async fn run(&self, sql: &str) {
            sqlx::query(sql).execute(self.db.pool()).await.unwrap();
        }

        async fn count(&self, sql: &str) -> i64 {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(self.db.pool())
                .await
                .unwrap()
        }

        /// A downloaded picture: a record and a file of `bytes` bytes, registered long ago.
        async fn picture(&self, n: u32, bytes: usize) -> String {
            let k = key(n);
            let name = format!("{k}.jpg");
            std::fs::write(self.art.path().join(&name), vec![7u8; bytes]).unwrap();
            sqlx::query(
                "INSERT INTO artwork_cache(cache_key, provider, kind, variant, remote, status, local_path, content_type, bytes, created_at, fetched_at)
                 VALUES (?1, 'tmdb', 'poster', 'w500', ?2, 'ready', ?3, 'image/jpeg', ?4, 1000, 1000)",
            )
            .bind(&k)
            .bind(format!("https://image.example/{n}.jpg"))
            .bind(&name)
            .bind(bytes as i64)
            .execute(self.db.pool())
            .await
            .unwrap();
            k
        }

        fn picture_file(&self, k: &str) -> PathBuf {
            self.art.path().join(format!("{k}.jpg"))
        }

        async fn has_record(&self, k: &str) -> bool {
            self.count(&format!(
                "SELECT COUNT(*) FROM artwork_cache WHERE cache_key = '{k}'"
            ))
            .await
                == 1
        }

        async fn item(&self, title: &str, category: Category, missing: bool) -> i64 {
            let id = testutil::media(&self.db, title, Some(2020), category).await;
            if missing {
                self.run(&format!(
                    "UPDATE media_items SET missing_on_disk = 1 WHERE id = {id}"
                ))
                .await;
            }
            id
        }

        /// Gives an item a season, two episodes with titles and stills, files, progress, history, a
        /// favourite mark, a queued refresh and discovery records: a title with a life behind it.
        async fn life(&self, id: i64, tag: u32) {
            self.run(&format!(
                "INSERT INTO seasons(media_item_id, season_number, title, created_at, updated_at) VALUES ({id}, 1, 'Season 1', 1, 1)"
            ))
            .await;
            let e1 = testutil::episode(&self.db, id, 1, 1, true).await;
            let e2 = testutil::episode(&self.db, id, 1, 2, false).await;
            self.run(&format!(
                "UPDATE episodes SET title = 'Pilot {tag}', title_norm = 'pilot {tag}' WHERE id = {e1}"
            ))
            .await;
            self.run(&format!(
                "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, duration_seconds, watched, play_count, updated_at)
                 VALUES ({e2}, {id}, 300, 1200, 0, 0, 5)"
            ))
            .await;
            self.run(&format!(
                "INSERT INTO watch_history(episode_id, media_item_id, started_at, ended_at, completed) VALUES ({e1}, {id}, 1, 2, 1)"
            ))
            .await;
            self.run(&format!(
                "INSERT INTO favorites(media_item_id, added_at) VALUES ({id}, 3)"
            ))
            .await;
            self.run(&format!(
                "INSERT INTO refresh_queue(media_item_id, fields, requested_at) VALUES ({id}, '[]', 4)"
            ))
            .await;
            let folder: String =
                sqlx::query_scalar("SELECT folder_path FROM media_items WHERE id = ?")
                    .bind(id)
                    .fetch_one(self.db.pool())
                    .await
                    .unwrap();
            self.run(&format!(
                "INSERT INTO discoveries(kind, state, root_id, media_item_id, folder_path, folder_name, category, title, created_at, updated_at)
                 VALUES ('new_episodes', 'imported', 1, {id}, '{folder}', 'x', 'series', 't', 1, 1)"
            ))
            .await;
            self.run(&format!(
                "INSERT INTO ignored_discoveries(kind, folder_path, created_at) VALUES ('new_episodes', '{folder}', 1)"
            ))
            .await;
        }

        /// Every table that has a `media_item_id` column, found from the schema itself: a table a later
        /// migration adds is checked without anybody remembering to list it.
        async fn child_tables(&self) -> Vec<String> {
            sqlx::query_scalar(
                "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) p
                  WHERE m.type = 'table' AND p.name = 'media_item_id' ORDER BY m.name",
            )
            .fetch_all(self.db.pool())
            .await
            .unwrap()
        }

        /// Rows that belong to the item, per table.
        async fn footprint(&self, id: i64) -> Vec<(String, i64)> {
            let mut out = vec![(
                "media_items".to_string(),
                self.count(&format!("SELECT COUNT(*) FROM media_items WHERE id = {id}"))
                    .await,
            )];
            for t in self.child_tables().await {
                out.push((
                    t.clone(),
                    self.count(&format!(
                        "SELECT COUNT(*) FROM {t} WHERE media_item_id = {id}"
                    ))
                    .await,
                ));
            }
            out
        }

        async fn purge(&self, ids: &[i64]) -> Result<PurgeReport> {
            purge_missing(&self.db, self.art.path(), ids, &HashSet::new()).await
        }
    }

    #[tokio::test]
    async fn every_trace_of_the_chosen_titles_goes_and_the_others_are_untouched() {
        let rig = Rig::new().await;
        let a = rig.item("Gone Anime", Category::Anime, true).await;
        let b = rig.item("Gone Film", Category::Movie, true).await;
        let c = rig.item("Still Here", Category::Series, false).await;
        for (id, tag) in [(a, 1), (b, 2), (c, 3)] {
            rig.life(id, tag).await;
        }
        let tables = rig.child_tables().await;
        for t in [
            "seasons",
            "episodes",
            "file_entries",
            "watch_progress",
            "watch_history",
            "favorites",
            "refresh_queue",
            "discoveries",
        ] {
            assert!(
                tables.iter().any(|x| x == t),
                "{t} must be covered by the schema scan: {tables:?}"
            );
        }
        let a_before = rig.footprint(a).await;
        assert!(
            a_before.iter().all(|(_, n)| *n > 0),
            "the dressed title has rows everywhere: {a_before:?}"
        );
        let (b_before, c_before) = (rig.footprint(b).await, rig.footprint(c).await);

        let report = rig.purge(&[a]).await.unwrap();

        assert_eq!(report.removed, 1);
        assert_eq!(report.removed_ids, vec![a]);
        assert!(report.skipped.is_empty());
        assert_eq!(report.episodes_removed, 2);
        assert_eq!(report.files_forgotten, 2);
        assert_eq!(
            report.watch_records_removed, 3,
            "one progress row for each episode and one history row"
        );
        assert!(
            rig.footprint(a).await.iter().all(|(_, n)| *n == 0),
            "nothing of the title may be left in any table: {:?}",
            rig.footprint(a).await
        );
        assert_eq!(rig.footprint(b).await, b_before);
        assert_eq!(rig.footprint(c).await, c_before);
        // its folder's ignore record went with it; the others' stayed
        assert_eq!(
            rig.count("SELECT COUNT(*) FROM ignored_discoveries").await,
            2
        );
        // the schema's own check: no row points at a row that is gone
        let dangling = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(rig.db.pool())
            .await
            .unwrap();
        assert!(
            dangling.is_empty(),
            "{} dangling references",
            dangling.len()
        );
    }

    #[tokio::test]
    async fn a_picture_goes_only_when_no_other_title_shows_it() {
        let rig = Rig::new().await;
        let a = rig.item("Gone", Category::Anime, true).await;
        let c = rig.item("Stays", Category::Series, false).await;
        rig.life(a, 1).await;
        rig.life(c, 2).await;

        // used by the removed title alone
        let backdrop = rig.picture(1, 100).await;
        let season_poster = rig.picture(2, 200).await;
        let still = rig.picture(3, 300).await;
        let related = rig.picture(4, 400).await;
        let candidate = rig.picture(5, 500).await;
        // used by it AND by the title that stays, each in a different way
        let shared_poster = rig.picture(10, 1000).await;
        let shared_backdrop = rig.picture(11, 1100).await;
        let shared_still = rig.picture(12, 1200).await;
        let shared_listed = rig.picture(13, 1300).await;
        // used by nobody: say, the cover of a search result for some other title
        let bystander = rig.picture(20, 2000).await;
        // used by the removed title, and registered a moment ago: its age changes nothing
        let fresh = rig.picture(30, 3000).await;
        rig.run(&format!(
            "UPDATE artwork_cache SET created_at = {} WHERE cache_key = '{fresh}'",
            crate::util::now_secs()
        ))
        .await;

        let a_extra = format!(
            r#"{{"related":[{{"provider":"tmdb","externalId":"1","title":"r","relation":"sequel","poster":"{related}"}},{{"provider":"tmdb","externalId":"2","title":"q","relation":"x","poster":"{shared_listed}"}},{{"provider":"tmdb","externalId":"4","title":"f","relation":"x","poster":"{fresh}"}}],"candidates":[{{"provider":"tmdb","externalId":"3","title":"c","poster":"{candidate}"}}]}}"#
        );
        rig.run(&format!(
            "UPDATE media_items SET poster_cache_key = '{shared_poster}', backdrop_cache_key = '{backdrop}', extra = '{a_extra}' WHERE id = {a}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE seasons SET poster_cache_key = '{season_poster}', backdrop_cache_key = '{shared_backdrop}' WHERE media_item_id = {a}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE episodes SET still_cache_key = '{still}' WHERE media_item_id = {a} AND episode_number = 1"
        ))
        .await;
        rig.run(&format!(
            "UPDATE episodes SET still_cache_key = '{shared_still}' WHERE media_item_id = {a} AND episode_number = 2"
        ))
        .await;
        rig.run(&format!(
            "UPDATE media_items SET poster_cache_key = '{shared_poster}', extra = '{{\"related\":[{{\"provider\":\"tmdb\",\"externalId\":\"9\",\"title\":\"z\",\"relation\":\"x\",\"poster\":\"{shared_listed}\"}}]}}' WHERE id = {c}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE seasons SET poster_cache_key = '{shared_backdrop}' WHERE media_item_id = {c}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE episodes SET still_cache_key = '{shared_still}' WHERE media_item_id = {c} AND episode_number = 1"
        ))
        .await;

        let report = rig.purge(&[a]).await.unwrap();

        for k in [
            &backdrop,
            &season_poster,
            &still,
            &related,
            &candidate,
            &fresh,
        ] {
            assert!(
                !rig.has_record(k).await,
                "{k} was only the removed title's: its record must go"
            );
            assert!(
                !rig.picture_file(k).exists(),
                "{k} was only the removed title's: its file must go"
            );
        }
        for k in [
            &shared_poster,
            &shared_backdrop,
            &shared_still,
            &shared_listed,
            &bystander,
        ] {
            assert!(
                rig.has_record(k).await,
                "{k} is still wanted: its record must stay"
            );
            assert!(
                rig.picture_file(k).exists(),
                "{k} is still wanted: its file must stay"
            );
        }
        assert_eq!(report.artwork_removed, 6);
        assert_eq!(
            report.artwork_bytes_freed,
            100 + 200 + 300 + 400 + 500 + 3000
        );
        assert_eq!(report.artwork_files_left, 0);
    }

    #[tokio::test]
    async fn video_files_are_never_touched_and_a_title_whose_files_came_back_is_kept() {
        let rig = Rig::new().await;
        let lib = tempfile::tempdir().unwrap();
        let write = |rel: &str, bytes: &[u8]| {
            let p = testutil::join_rel(lib.path(), rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            p
        };
        // B's files really are gone; A's are back although the flag still says missing; C was never missing
        let a_file = write("A,anime/ep1.mkv", b"alpha-alpha-alpha");
        let c_file = write("C,series/ep1.mkv", b"gamma-gamma-gamma");
        let b_dir = lib.path().join("B,movie");
        let a = rig.item("A", Category::Anime, true).await;
        let b = rig.item("B", Category::Movie, true).await;
        let c = rig.item("C", Category::Series, false).await;
        for (id, tag) in [(a, 1), (b, 2), (c, 3)] {
            rig.life(id, tag).await;
        }
        rig.run(&format!(
            "UPDATE file_entries SET path = '{}' WHERE media_item_id = {a} AND file_name LIKE 'S01E01%'",
            a_file.to_string_lossy().replace('\'', "''")
        ))
        .await;
        rig.run(&format!(
            "UPDATE file_entries SET path = '{}' WHERE media_item_id = {c} AND file_name LIKE 'S01E01%'",
            c_file.to_string_lossy().replace('\'', "''")
        ))
        .await;
        assert!(!b_dir.exists());
        let listing = |root: &Path| {
            let mut all: Vec<(PathBuf, Vec<u8>)> = Vec::new();
            fn walk(dir: &Path, all: &mut Vec<(PathBuf, Vec<u8>)>) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, all);
                    } else {
                        all.push((p.clone(), std::fs::read(&p).unwrap()));
                    }
                }
            }
            walk(root, &mut all);
            all.sort();
            all
        };
        let before = listing(lib.path());
        assert_eq!(before.len(), 2);

        let report = rig.purge(&[a, b, c]).await.unwrap();

        assert_eq!(report.removed_ids, vec![b]);
        assert_eq!(
            report.skipped,
            vec![
                skip(a, Some("A".into()), PurgeSkipReason::FilesBack),
                skip(c, Some("C".into()), PurgeSkipReason::NotMissing),
            ]
        );
        assert_eq!(
            listing(lib.path()),
            before,
            "not one file on the disk may change"
        );
        assert!(
            rig.footprint(a).await.iter().all(|(_, n)| *n > 0),
            "the title whose files are back is kept whole"
        );
        assert!(rig.footprint(c).await.iter().all(|(_, n)| *n > 0));
        assert!(rig.footprint(b).await.iter().all(|(_, n)| *n == 0));
    }

    #[tokio::test]
    async fn unknown_items_are_reported_and_a_bad_request_changes_nothing() {
        let rig = Rig::new().await;
        let a = rig.item("A", Category::Anime, true).await;
        rig.life(a, 1).await;
        let before = rig.footprint(a).await;

        let report = rig.purge(&[424_242]).await.unwrap();
        assert_eq!(report.removed, 0);
        assert_eq!(
            report.skipped,
            vec![skip(424_242, None, PurgeSkipReason::NotFound)]
        );

        assert!(matches!(
            rig.purge(&[]).await,
            Err(NoirError::InvalidInput(_))
        ));
        let too_many: Vec<i64> = (1..=(MAX_BATCH as i64 + 1)).collect();
        assert!(matches!(
            rig.purge(&too_many).await,
            Err(NoirError::InvalidInput(_))
        ));
        assert_eq!(rig.footprint(a).await, before);

        // the same id twice is one removal; asking again afterwards finds nothing
        let first = rig.purge(&[a, a]).await.unwrap();
        assert_eq!(first.removed_ids, vec![a]);
        let again = rig.purge(&[a]).await.unwrap();
        assert_eq!(
            again.skipped,
            vec![skip(a, None, PurgeSkipReason::NotFound)]
        );
    }

    #[tokio::test]
    async fn the_title_that_is_playing_is_left_alone() {
        let rig = Rig::new().await;
        let a = rig.item("A", Category::Anime, true).await;
        let b = rig.item("B", Category::Anime, true).await;
        rig.life(a, 1).await;
        rig.life(b, 2).await;
        let busy: HashSet<i64> = [a].into_iter().collect();
        let report = purge_missing(&rig.db, rig.art.path(), &[a, b], &busy)
            .await
            .unwrap();
        assert_eq!(report.removed_ids, vec![b]);
        assert_eq!(
            report.skipped,
            vec![skip(a, Some("A".into()), PurgeSkipReason::InUse)]
        );
        assert!(rig.footprint(a).await.iter().all(|(_, n)| *n > 0));
    }

    #[tokio::test]
    async fn a_failure_halfway_undoes_everything_including_the_titles_already_done() {
        let rig = Rig::new().await;
        let a = rig.item("A", Category::Anime, true).await;
        let b = rig.item("B", Category::Movie, true).await;
        rig.life(a, 1).await;
        rig.life(b, 2).await;
        let pic = rig.picture(1, 100).await;
        rig.run(&format!(
            "UPDATE media_items SET poster_cache_key = '{pic}' WHERE id = {a}"
        ))
        .await;
        rig.run("INSERT INTO metadata_cache(provider, kind, cache_key, payload, fetched_at, expires_at) VALUES ('tmdb', 'details', 'tv:77:en-US', '{}', 1, 2)").await;
        rig.run(&format!("UPDATE media_items SET metadata_provider = 'tmdb', external_metadata_id = '77' WHERE id = {a}")).await;
        // the second title cannot be deleted
        rig.run(&format!(
            "CREATE TRIGGER refuse BEFORE DELETE ON media_items WHEN OLD.id = {b} BEGIN SELECT RAISE(ABORT, 'refused'); END"
        ))
        .await;
        let (a_before, b_before) = (rig.footprint(a).await, rig.footprint(b).await);

        let outcome = rig.purge(&[a, b]).await;

        assert!(outcome.is_err(), "the failure is reported, not swallowed");
        assert_eq!(
            rig.footprint(a).await,
            a_before,
            "the first title is whole again"
        );
        assert_eq!(rig.footprint(b).await, b_before);
        assert!(rig.has_record(&pic).await, "no artwork record was removed");
        assert!(
            rig.picture_file(&pic).exists(),
            "no artwork file was removed"
        );
        assert_eq!(
            rig.count("SELECT COUNT(*) FROM metadata_cache").await,
            1,
            "no provider response was removed"
        );
    }

    #[tokio::test]
    async fn cached_provider_responses_go_with_the_last_title_that_used_them() {
        let rig = Rig::new().await;
        let a = rig.item("Breaking Bad", Category::Series, true).await;
        let b = rig.item("Attack on Titan", Category::Anime, false).await;
        let b2 = rig
            .item("Attack on Titan Duplicate", Category::Anime, false)
            .await;
        rig.life(a, 1).await;
        // A: TMDB series 1399 with a season entry, and the AniList entry 16498 that B also uses
        rig.run(&format!(
            "UPDATE media_items SET metadata_provider = 'tmdb', external_metadata_id = '1399',
                    external_ids = '{{\"anilist\":\"16498\",\"imdb\":\"tt0903747\",\"tmdb\":\"1399\"}}' WHERE id = {a}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE seasons SET source = 'tmdb', external_id = '1399' WHERE media_item_id = {a}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE media_items SET metadata_provider = 'anilist', external_metadata_id = '16498',
                    external_ids = '{{\"anilist\":\"16498\"}}' WHERE id = {b}"
        ))
        .await;
        // b2 searched for the same words as A's folder: it keeps those search entries
        rig.run(&format!(
            "UPDATE media_items SET folder_title = 'Breaking Bad' WHERE id = {b2}"
        ))
        .await;

        let put = |provider: &'static str, kind: &'static str, key: String| {
            let db = rig.db.clone();
            async move {
                sqlx::query("INSERT INTO metadata_cache(provider, kind, cache_key, payload, fetched_at, expires_at) VALUES (?, ?, ?, '{}', 1, 2)")
                    .bind(provider)
                    .bind(kind)
                    .bind(key)
                    .execute(db.pool())
                    .await
                    .unwrap();
            }
        };
        use crate::config::settings::TitleLanguage as L;
        put("tmdb", "details", keys::tmdb_details("tv", "1399", "en-US")).await;
        put("tmdb", "details", keys::tmdb_details("tv", "1399", "ar")).await;
        put("tmdb", "season", keys::tmdb_season("1399", 1, "en-US")).await;
        put(
            "tmdb",
            "details",
            keys::tmdb_details("movie", "1399", "en-US"),
        )
        .await;
        put(
            "anilist",
            "details",
            keys::anilist_details("16498", &L::English, false),
        )
        .await;
        put(
            "tmdb",
            "details",
            keys::tmdb_details("tv", "13990", "en-US"),
        )
        .await;
        put("tmdb", "details", keys::tmdb_details("tv", "550", "en-US")).await;
        put(
            "tmdb",
            "search",
            keys::tmdb_search("tv", "breaking bad", &Some(2008), "en-US", false),
        )
        .await;
        put(
            "anilist",
            "search",
            keys::anilist_search("breaking bad", "series", false, &L::English, false),
        )
        .await;
        put(
            "tmdb",
            "search",
            keys::tmdb_search("tv", "something else", &None::<i32>, "en-US", false),
        )
        .await;
        put("tmdb", "trending", "week".to_string()).await;
        let total = rig.count("SELECT COUNT(*) FROM metadata_cache").await;

        // while another title searched for the same words, only the entries tied to A's own ids go
        let first = rig.purge(&[a]).await.unwrap();
        assert_eq!(
            first.metadata_entries_removed, 4,
            "tv 1399 in two languages, its season, and the film namespace's 1399"
        );
        assert_eq!(
            rig.count("SELECT COUNT(*) FROM metadata_cache").await,
            total - 4
        );
        for gone in [
            "tv:1399:en-US",
            "tv:1399:ar",
            "tv:1399:s1:en-US",
            "movie:1399:en-US",
        ] {
            assert_eq!(
                rig.count(&format!(
                    "SELECT COUNT(*) FROM metadata_cache WHERE cache_key = '{gone}'"
                ))
                .await,
                0,
                "{gone}"
            );
        }
        for stays in [
            "16498:English:false",
            "tv:13990:en-US",
            "tv:550:en-US",
            "week",
        ] {
            assert_eq!(
                rig.count(&format!(
                    "SELECT COUNT(*) FROM metadata_cache WHERE cache_key = '{stays}'"
                ))
                .await,
                1,
                "{stays}"
            );
        }
        assert_eq!(
            rig.count("SELECT COUNT(*) FROM metadata_cache WHERE kind = 'search'")
                .await,
            3,
            "the search entries stay: another title has the same name"
        );
    }

    #[tokio::test]
    async fn search_entries_of_a_title_nobody_else_has_go_too() {
        let rig = Rig::new().await;
        let a = rig.item("Lonely Show", Category::Series, true).await;
        rig.item("Other Show", Category::Series, false).await;
        for (p, k, key) in [
            (
                "tmdb",
                "search",
                keys::tmdb_search("tv", "lonely show", &None::<i32>, "en-US", false),
            ),
            (
                "anilist",
                "search",
                keys::anilist_search(
                    "lonely show",
                    "series",
                    false,
                    &crate::config::settings::TitleLanguage::English,
                    false,
                ),
            ),
            (
                "tmdb",
                "search",
                keys::tmdb_search("tv", "other show", &None::<i32>, "en-US", false),
            ),
        ] {
            sqlx::query("INSERT INTO metadata_cache(provider, kind, cache_key, payload, fetched_at, expires_at) VALUES (?, ?, ?, '{}', 1, 2)")
                .bind(p)
                .bind(k)
                .bind(key)
                .execute(rig.db.pool())
                .await
                .unwrap();
        }
        let report = rig.purge(&[a]).await.unwrap();
        assert_eq!(report.metadata_entries_removed, 2);
        assert_eq!(rig.count("SELECT COUNT(*) FROM metadata_cache").await, 1);
    }

    #[tokio::test]
    async fn the_list_tells_what_would_be_lost_in_the_order_the_manager_shows() {
        let rig = Rig::new().await;
        let up = tempfile::tempdir().unwrap();
        let unplugged = up.path().join("unplugged-drive");
        // root 1 can be read, a second root cannot
        rig.run(&format!(
            "UPDATE library_roots SET path = '{}' WHERE id = 1",
            up.path().to_string_lossy().replace('\'', "''")
        ))
        .await;
        rig.run(&format!(
            "INSERT INTO library_roots(path, created_at) VALUES ('{}', 1)",
            unplugged.to_string_lossy().replace('\'', "''")
        ))
        .await;
        let movie = rig.item("Zed Film", Category::Movie, true).await;
        let series = rig.item("Beta Series", Category::Series, true).await;
        let anime_b = rig.item("Bleach", Category::Anime, true).await;
        let anime_a = rig.item("Akira Show", Category::Anime, true).await;
        let anime_movie = rig.item("Akira Film", Category::AnimeMovie, true).await;
        let present = rig.item("Fine", Category::Movie, false).await;
        rig.life(anime_a, 1).await;
        rig.run(&format!(
            "UPDATE media_items SET root_id = 2 WHERE id = {series}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE file_entries SET status = 'missing', missing_since = 5000 WHERE media_item_id = {anime_a}"
        ))
        .await;
        rig.run(&format!(
            "UPDATE media_items SET poster_cache_key = '{}' WHERE id = {anime_a}",
            key(1)
        ))
        .await;

        let list = list_missing(&rig.db).await.unwrap();

        assert_eq!(
            list.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![anime_a, anime_b, anime_movie, series, movie],
            "anime, anime films, series, films, each A-Z; the title that is not missing is not listed"
        );
        assert!(!list.iter().any(|i| i.id == present));
        let a = &list[0];
        assert_eq!(a.title, "Akira Show");
        assert_eq!(a.category, Category::Anime);
        assert_eq!(a.year, Some(2020));
        assert_eq!(a.poster.as_deref(), Some(key(1).as_str()));
        assert_eq!(a.files_on_record, 2);
        assert_eq!(a.watched_episodes, 1);
        assert!(a.favorite);
        assert_eq!(a.missing_since, Some(5000));
        assert!(a.library_folder_available);
        assert!(
            !list
                .iter()
                .find(|i| i.id == series)
                .unwrap()
                .library_folder_available,
            "an unreadable library folder is flagged: that is the unplugged drive"
        );
        assert!(!list.iter().find(|i| i.id == movie).unwrap().favorite);
    }

    #[test]
    fn only_keys_of_exactly_the_right_shape_are_found_in_stored_json() {
        let k = key(0xabc);
        let text = format!(
            r#"{{"poster":"{k}","x":"{}0","y":"{}","z":["{k}"]}}"#,
            key(1),
            &key(2)[..31]
        );
        let found = quoted_keys(&text);
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            vec![k],
            "33 and 31 digit runs are not keys, a repeat counts once"
        );
        assert!(quoted_keys("").is_empty());
        assert!(quoted_keys("ünïcödé ✓ and nothing else").is_empty());
    }

    #[test]
    fn artwork_file_names_cannot_leave_the_artwork_folder() {
        assert!(plain_file_name("0123456789abcdef0123456789abcdef.jpg"));
        for bad in [
            "",
            "..",
            "../x.jpg",
            "a/b.jpg",
            "/etc/passwd",
            "a\\..\\b.jpg",
            "C:\\x.jpg",
        ] {
            // on Windows a backslash is a separator; on Unix it is a letter of the name, which is harmless
            // inside the folder - the Windows spellings must be refused there
            if cfg!(windows) || !bad.contains('\\') && !bad.starts_with("C:") {
                assert!(!plain_file_name(bad), "{bad:?}");
            }
        }
    }

    #[test]
    fn provider_ids_come_from_every_place_an_item_keeps_them() {
        let got = provider_pairs(
            Some("TMDB"),
            Some("1399"),
            r#"{"anilist":"16498","imdb":"tt0903747","mal":"5114","tmdb":"1399"}"#,
            r#"{"fallback":{"provider":"anilist","externalId":"777","title":"x"}}"#,
        );
        let want: BTreeSet<(String, String)> =
            [("tmdb", "1399"), ("anilist", "16498"), ("anilist", "777")]
                .into_iter()
                .map(|(p, i)| (p.to_string(), i.to_string()))
                .collect();
        assert_eq!(got, want);
        // anything that is not a number is not turned into a pattern
        assert!(provider_pairs(Some("tmdb"), Some("12%"), "not json", "{}").is_empty());
        assert!(provider_pairs(Some("kitsu"), Some("12"), "{}", "{}").is_empty());
    }
}
