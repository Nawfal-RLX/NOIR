//! Discoveries: content that exists on disk but is not (fully) part of the
//! library yet.
//!
//! A discovery is either a brand-new media folder ([`DiscoveryKind::NewMedia`])
//! or new episodes for an item the library already knows
//! ([`DiscoveryKind::NewEpisodes`]). This module is deliberately free of any
//! network or UI concern:
//!
//! * [`detect`] compares a scanned folder with the database (read-only);
//! * [`decide`] maps a detection and the user's settings to an [`Action`];
//! * [`record`] persists a pending discovery so it survives restarts and can be
//!   reviewed later;
//! * [`ignore`] persists "don't ask again" decisions, which [`detect`] honours.
//!
//! What counts as "meaningful change" for an ignored discovery:
//!
//! * an ignored **new show/movie** stays ignored until the user resets it - more
//!   files appearing in an unwanted folder are not a reason to ask again;
//! * ignored **new episodes** cover exactly the files that were pending. A file that
//!   was not part of that decision starts a fresh discovery containing only it.
//!
//! Housekeeping is not a discovery: renamed and moved files, a vanished or
//! returning file, a replacement encode of a known episode and bonus material are
//! all reconciled silently (see [`super::organizer::plan_folder`]).

use std::collections::HashSet;

use sqlx::{Row, SqliteConnection};

use super::organizer::{self, FolderPlan};
use super::scanner::{ScannedFile, ScannedFolder};
use crate::config::settings::Settings;
use crate::database::repo::media;
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::models::{Category, DiscoveryDto, DiscoveryFile, DiscoveryKind, IgnoredDiscoveryDto};
use crate::util::now_secs;

/// More files than this are summarised by `file_count` alone.
const MAX_STORED_FILES: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub kind: DiscoveryKind,
    pub root_id: i64,
    pub media_id: Option<i64>,
    pub folder_path: String,
    pub folder_name: String,
    pub category: Category,
    pub title: String,
    pub year: Option<i32>,
    /// `NewMedia`: every video file in the folder. `NewEpisodes`: only the files
    /// that create new episodes.
    pub files: Vec<DiscoveryFile>,
    /// Total number of matching files (may exceed `files.len()`).
    pub file_count: u32,
}

impl Detection {
    pub fn episode_count(&self) -> u32 {
        episode_count(&self.files)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Detected {
    /// Nothing the user needs to hear about.
    Nothing,
    /// New, but covered by an ignore decision.
    Ignored,
    Found(Detection),
}

fn episode_count(files: &[DiscoveryFile]) -> u32 {
    files
        .iter()
        .filter_map(|f| f.season.zip(f.episode))
        .collect::<HashSet<_>>()
        .len() as u32
}

fn discovery_file(f: &ScannedFile, category: Category) -> DiscoveryFile {
    let assoc = organizer::plan_association(category, &f.parsed);
    DiscoveryFile {
        name: f.file_name.clone(),
        rel_path: f.rel_path.clone(),
        size: f.size,
        season: if assoc.role == "episode" {
            assoc.season.map(|s| s as i32)
        } else {
            None
        },
        episode: if assoc.role == "episode" {
            assoc.episode.map(|e| e as i32)
        } else {
            None
        },
    }
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Read-only: decides whether `folder` holds something the library does not
/// know about. `unstable` lists files that are still being written; they are
/// left out and picked up once they settle.
pub async fn detect(
    conn: &mut SqliteConnection,
    root_id: i64,
    folder: &ScannedFolder,
    unstable: &HashSet<String>,
) -> Result<Detected> {
    let plan = organizer::plan_folder(&mut *conn, root_id, folder).await?;
    detect_with_plan(conn, root_id, folder, &plan, unstable).await
}

/// Like [`detect`] for callers that already computed the plan.
pub async fn detect_with_plan(
    conn: &mut SqliteConnection,
    root_id: i64,
    folder: &ScannedFolder,
    plan: &FolderPlan,
    unstable: &HashSet<String>,
) -> Result<Detected> {
    let category = folder.parsed.category;
    match plan.media_id {
        None => {
            if ignored_files(&mut *conn, DiscoveryKind::NewMedia, &folder.path)
                .await?
                .is_some()
            {
                return Ok(Detected::Ignored);
            }
            let all: Vec<&ScannedFile> = folder.files.iter().collect();
            let files: Vec<DiscoveryFile> = all
                .iter()
                .take(MAX_STORED_FILES)
                .map(|f| discovery_file(f, category))
                .collect();
            Ok(Detected::Found(Detection {
                kind: DiscoveryKind::NewMedia,
                root_id,
                media_id: None,
                folder_path: folder.path.clone(),
                folder_name: folder.name.clone(),
                category,
                title: folder.parsed.title.clone(),
                year: folder.parsed.year.map(i32::from),
                file_count: all.len() as u32,
                files,
            }))
        }
        Some(media_id) => {
            let candidates: Vec<&ScannedFile> = plan
                .new_episode_files
                .iter()
                .map(|&i| &folder.files[i])
                .filter(|f| !unstable.contains(&f.path))
                .collect();
            if candidates.is_empty() {
                return Ok(Detected::Nothing);
            }
            let ignored = ignored_files(&mut *conn, DiscoveryKind::NewEpisodes, &folder.path)
                .await?
                .unwrap_or_default();
            let fresh: Vec<&ScannedFile> = candidates
                .iter()
                .copied()
                .filter(|f| !ignored.contains(&f.rel_path))
                .collect();
            if fresh.is_empty() {
                return Ok(Detected::Ignored);
            }
            let item = media::get(&mut *conn, media_id)
                .await?
                .ok_or_else(|| NoirError::not_found("media item"))?;
            let files: Vec<DiscoveryFile> = fresh
                .iter()
                .take(MAX_STORED_FILES)
                .map(|f| discovery_file(f, category))
                .collect();
            Ok(Detected::Found(Detection {
                kind: DiscoveryKind::NewEpisodes,
                root_id,
                media_id: Some(media_id),
                folder_path: folder.path.clone(),
                folder_name: folder.name.clone(),
                category: item.category,
                title: item.title.clone(),
                year: item.year(),
                file_count: fresh.len() as u32,
                files,
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// What automatic monitoring does with a discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The matching "Update …" setting is off: automatic monitoring leaves it alone.
    /// (An explicit scan or synchronisation still picks it up.)
    Skip,
    /// Remember it and ask: toast with Import / Ignore / Review Details.
    Ask { notify: bool },
    /// Import it right away ("Automatic import" is on).
    Import { notify: bool },
}

impl Action {
    pub fn notify(self) -> bool {
        matches!(
            self,
            Action::Ask { notify: true } | Action::Import { notify: true }
        )
    }
}

pub fn decide(kind: DiscoveryKind, settings: &Settings) -> Action {
    let enabled = match kind {
        DiscoveryKind::NewMedia => settings.sync.update_new_shows,
        DiscoveryKind::NewEpisodes => settings.sync.update_new_episodes,
    };
    if !enabled {
        return Action::Skip;
    }
    let notify = settings.notifications.enabled;
    if settings.library.auto_import {
        Action::Import { notify }
    } else {
        Action::Ask { notify }
    }
}

// ---------------------------------------------------------------------------
// Persistence of pending discoveries
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub id: i64,
    /// A new row was created (as opposed to refreshing an existing pending one).
    pub created: bool,
    /// More files than at the previous notification.
    pub grew: bool,
    pub file_count: u32,
}

/// Stores `d` as a pending discovery, refreshing the pending one for the same
/// folder when it exists. Never creates two pending rows for one folder and kind.
pub async fn record(db: &Db, d: &Detection) -> Result<Recorded> {
    let mut tx = db.begin().await?;
    let now = now_secs();
    let files_json = serde_json::to_string(&d.files)?;
    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, file_count FROM discoveries WHERE kind = ? AND folder_path = ? AND state = 'pending'",
    )
    .bind(d.kind.as_str())
    .bind(&d.folder_path)
    .fetch_optional(&mut *tx)
    .await?;
    let out = match existing {
        Some((id, previous)) => {
            sqlx::query(
                "UPDATE discoveries SET media_item_id = ?, folder_name = ?, category = ?, title = ?, year = ?,
                        file_count = ?, files = ?, updated_at = ? WHERE id = ?",
            )
            .bind(d.media_id)
            .bind(&d.folder_name)
            .bind(d.category)
            .bind(&d.title)
            .bind(d.year)
            .bind(d.file_count as i64)
            .bind(&files_json)
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            Recorded {
                id,
                created: false,
                grew: (d.file_count as i64) > previous,
                file_count: d.file_count,
            }
        }
        None => {
            let res = sqlx::query(
                "INSERT INTO discoveries(kind, state, root_id, media_item_id, folder_path, folder_name, category, title,
                                         year, file_count, files, created_at, updated_at)
                 VALUES (?, 'pending', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(d.kind.as_str())
            .bind(d.root_id)
            .bind(d.media_id)
            .bind(&d.folder_path)
            .bind(&d.folder_name)
            .bind(d.category)
            .bind(&d.title)
            .bind(d.year)
            .bind(d.file_count as i64)
            .bind(&files_json)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            Recorded {
                id: res.last_insert_rowid(),
                created: true,
                grew: false,
                file_count: d.file_count,
            }
        }
    };
    tx.commit().await?;
    Ok(out)
}

pub async fn mark_notified(db: &Db, id: i64) -> Result<()> {
    sqlx::query("UPDATE discoveries SET notified_at = ? WHERE id = ?")
        .bind(now_secs())
        .bind(id)
        .execute(db.pool())
        .await?;
    Ok(())
}

const DISCOVERY_SELECT: &str =
    "SELECT d.id, d.kind, d.state, d.root_id, d.media_item_id, d.folder_path, d.folder_name,
        d.category, d.title, d.year, d.file_count, d.files, d.created_at, m.poster_cache_key
     FROM discoveries d LEFT JOIN media_items m ON m.id = d.media_item_id";

fn row_to_dto(r: &sqlx::sqlite::SqliteRow) -> Result<DiscoveryDto> {
    let files: Vec<DiscoveryFile> =
        serde_json::from_str(&r.get::<String, _>("files")).unwrap_or_default();
    let category: Category = r.get("category");
    Ok(DiscoveryDto {
        id: r.get("id"),
        kind: DiscoveryKind::parse(&r.get::<String, _>("kind")),
        state: r.get("state"),
        root_id: r.get("root_id"),
        media_id: r.get("media_item_id"),
        folder_path: r.get("folder_path"),
        folder_name: r.get("folder_name"),
        category,
        title: r.get("title"),
        year: r.get::<Option<i64>, _>("year").map(|y| y as i32),
        file_count: r.get::<i64, _>("file_count").max(0) as u32,
        episode_count: episode_count(&files),
        files,
        poster: r.get("poster_cache_key"),
        created_at: r.get("created_at"),
    })
}

pub async fn get(db: &Db, id: i64) -> Result<DiscoveryDto> {
    let row = sqlx::query(&format!("{DISCOVERY_SELECT} WHERE d.id = ?"))
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or_else(|| NoirError::not_found("discovery"))?;
    row_to_dto(&row)
}

/// Newest first. `state = None` lists every state.
pub async fn list(db: &Db, state: Option<&str>) -> Result<Vec<DiscoveryDto>> {
    let rows = match state {
        Some(state) => {
            sqlx::query(&format!(
                "{DISCOVERY_SELECT} WHERE d.state = ? ORDER BY d.updated_at DESC, d.id DESC"
            ))
            .bind(state)
            .fetch_all(db.pool())
            .await?
        }
        None => {
            sqlx::query(&format!(
                "{DISCOVERY_SELECT} ORDER BY d.updated_at DESC, d.id DESC LIMIT 500"
            ))
            .fetch_all(db.pool())
            .await?
        }
    };
    rows.iter().map(row_to_dto).collect()
}

pub async fn pending_count(db: &Db) -> Result<u32> {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM discoveries WHERE state = 'pending'")
        .fetch_one(db.pool())
        .await?;
    Ok(n.max(0) as u32)
}

pub async fn set_state(db: &Db, id: i64, state: &str) -> Result<()> {
    debug_assert!(matches!(
        state,
        "pending" | "imported" | "ignored" | "obsolete"
    ));
    sqlx::query("UPDATE discoveries SET state = ?, resolved_at = ?, updated_at = ? WHERE id = ?")
        .bind(state)
        .bind(now_secs())
        .bind(now_secs())
        .bind(id)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// After a folder was imported by any route, whatever was pending for it is settled.
pub async fn resolve_folder(db: &Db, folder_path: &str, state: &str) -> Result<u64> {
    let now = now_secs();
    let res = sqlx::query(
        "UPDATE discoveries SET state = ?, resolved_at = ?, updated_at = ? WHERE folder_path = ? AND state = 'pending'",
    )
    .bind(state)
    .bind(now)
    .bind(now)
    .bind(folder_path)
    .execute(db.pool())
    .await?;
    Ok(res.rows_affected())
}

/// After a scan: pending discoveries whose folder has gone, or that no longer hold
/// anything new, are marked obsolete (and surviving ones get their file list
/// refreshed). Returns the number of discoveries that became obsolete.
pub async fn revalidate_pending(db: &Db, root_id: i64, folders: &[ScannedFolder]) -> Result<u32> {
    let pending: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, kind, folder_path FROM discoveries WHERE state = 'pending' AND root_id = ?",
    )
    .bind(root_id)
    .fetch_all(db.pool())
    .await?;
    let mut obsolete = 0;
    for (id, kind, path) in pending {
        let Some(folder) = folders.iter().find(|f| f.path == path) else {
            set_state(db, id, "obsolete").await?;
            obsolete += 1;
            continue;
        };
        let mut conn = db.pool().acquire().await?;
        let found = detect(&mut conn, root_id, folder, &HashSet::new()).await?;
        drop(conn);
        match found {
            Detected::Found(d) if d.kind.as_str() == kind => {
                record(db, &d).await?;
            }
            _ => {
                set_state(db, id, "obsolete").await?;
                obsolete += 1;
            }
        }
    }
    Ok(obsolete)
}

// ---------------------------------------------------------------------------
// Ignoring
// ---------------------------------------------------------------------------

/// Files covered by an ignore decision, or `None` when there is none.
pub(crate) async fn ignored_files(
    conn: &mut SqliteConnection,
    kind: DiscoveryKind,
    folder_path: &str,
) -> Result<Option<HashSet<String>>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT detail FROM ignored_discoveries WHERE kind = ? AND folder_path = ?")
            .bind(kind.as_str())
            .bind(folder_path)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.map(|(detail,)| {
        serde_json::from_str::<Vec<String>>(&detail)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }))
}

/// Records the user's decision to ignore a pending discovery.
pub async fn ignore(db: &Db, id: i64) -> Result<()> {
    let d = get(db, id).await?;
    let mut tx = db.begin().await?;
    let now = now_secs();
    // New episodes accumulate: ignoring more files later extends the decision.
    let mut covered: Vec<String> = Vec::new();
    if d.kind == DiscoveryKind::NewEpisodes {
        if let Some(prev) = ignored_files(&mut tx, d.kind, &d.folder_path).await? {
            covered.extend(prev);
        }
        covered.extend(d.files.iter().map(|f| f.rel_path.clone()));
        covered.sort();
        covered.dedup();
    }
    sqlx::query(
        "INSERT INTO ignored_discoveries(kind, folder_path, title, detail, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(kind, folder_path) DO UPDATE SET title = excluded.title, detail = excluded.detail, created_at = excluded.created_at",
    )
    .bind(d.kind.as_str())
    .bind(&d.folder_path)
    .bind(&d.title)
    .bind(serde_json::to_string(&covered)?)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE discoveries SET state = 'ignored', resolved_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_ignored(db: &Db) -> Result<Vec<IgnoredDiscoveryDto>> {
    let rows: Vec<(i64, String, String, Option<String>, String, i64)> = sqlx::query_as(
        "SELECT id, kind, folder_path, title, detail, created_at FROM ignored_discoveries ORDER BY created_at DESC, id DESC",
    )
    .fetch_all(db.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, kind, folder_path, title, detail, created_at)| IgnoredDiscoveryDto {
                id,
                kind: DiscoveryKind::parse(&kind),
                folder_path,
                title,
                file_count: serde_json::from_str::<Vec<String>>(&detail)
                    .map(|v| v.len() as u32)
                    .unwrap_or(0),
                ignored_at: created_at,
            },
        )
        .collect())
}

/// Removes one ignore decision so the content can be discovered again.
pub async fn unignore(db: &Db, id: i64) -> Result<()> {
    sqlx::query("DELETE FROM ignored_discoveries WHERE id = ?")
        .bind(id)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// "Reset ignored discoveries".
pub async fn reset_ignored(db: &Db) -> Result<u32> {
    let res = sqlx::query("DELETE FROM ignored_discoveries")
        .execute(db.pool())
        .await?;
    Ok(res.rows_affected() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::organizer::{apply_folder, ApplyOptions};
    use crate::library::scanner::tests::touch;
    use crate::library::scanner::{scan_media_folder, ScanOptions};
    use std::path::Path;

    async fn setup() -> (Db, tempfile::TempDir, i64) {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        let root =
            crate::database::repo::roots::insert(&mut conn, dir.path().to_str().unwrap(), None, 1)
                .await
                .unwrap();
        (db, dir, root)
    }

    fn scan(root: &Path, folder: &str) -> ScannedFolder {
        scan_media_folder(&root.join(folder), &ScanOptions::default())
            .unwrap()
            .0
    }

    async fn detect_in(db: &Db, root: i64, folder: &ScannedFolder) -> Detected {
        let mut conn = db.pool().acquire().await.unwrap();
        detect(&mut conn, root, folder, &HashSet::new())
            .await
            .unwrap()
    }

    fn found(d: Detected) -> Detection {
        match d {
            Detected::Found(d) => d,
            other => panic!("expected a discovery, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_unknown_folder_is_a_new_media_discovery_even_without_files() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Fresh Show,series/S01E01.mkv");
        touch(dir.path(), "Fresh Show,series/S01E02.mkv");
        std::fs::create_dir_all(dir.path().join("Empty Show,anime")).unwrap();

        let d = found(detect_in(&db, root, &scan(dir.path(), "Fresh Show,series")).await);
        assert_eq!(d.kind, DiscoveryKind::NewMedia);
        assert_eq!(
            (d.title.as_str(), d.category, d.file_count),
            ("Fresh Show", Category::Series, 2)
        );
        assert_eq!(d.episode_count(), 2);

        let d = found(detect_in(&db, root, &scan(dir.path(), "Empty Show,anime")).await);
        assert_eq!(
            (d.kind, d.file_count),
            (DiscoveryKind::NewMedia, 0),
            "an empty show must still be importable"
        );
    }

    #[tokio::test]
    async fn new_episodes_of_a_known_show_are_not_a_new_show() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        let folder = scan(dir.path(), "Show,series");
        apply_folder(&db, root, &folder, &ApplyOptions::full())
            .await
            .unwrap();
        assert_eq!(detect_in(&db, root, &folder).await, Detected::Nothing);

        touch(dir.path(), "Show,series/S01E02.mkv");
        touch(dir.path(), "Show,series/S01E03.mkv");
        let d = found(detect_in(&db, root, &scan(dir.path(), "Show,series")).await);
        assert_eq!(d.kind, DiscoveryKind::NewEpisodes);
        assert!(d.media_id.is_some());
        assert_eq!((d.file_count, d.episode_count()), (2, 2));
        assert_eq!(d.title, "Show");
    }

    #[tokio::test]
    async fn unstable_files_are_left_out_until_they_settle() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        let folder = scan(dir.path(), "Show,series");
        apply_folder(&db, root, &folder, &ApplyOptions::full())
            .await
            .unwrap();
        touch(dir.path(), "Show,series/S01E02.mkv");
        let folder = scan(dir.path(), "Show,series");
        let mut unstable = HashSet::new();
        unstable.insert(
            crate::testutil::join_rel(dir.path(), "Show,series/S01E02.mkv")
                .to_string_lossy()
                .into_owned(),
        );
        let mut conn = db.pool().acquire().await.unwrap();
        assert_eq!(
            detect(&mut conn, root, &folder, &unstable).await.unwrap(),
            Detected::Nothing
        );
        assert!(matches!(
            detect(&mut conn, root, &folder, &HashSet::new())
                .await
                .unwrap(),
            Detected::Found(_)
        ));
    }

    #[tokio::test]
    async fn recording_twice_updates_the_same_pending_row() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Fresh,series/S01E01.mkv");
        let a = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Fresh,series")).await),
        )
        .await
        .unwrap();
        assert!(a.created && !a.grew);
        // the same content again: no duplicate, no growth
        let b = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Fresh,series")).await),
        )
        .await
        .unwrap();
        assert_eq!((b.id, b.created, b.grew), (a.id, false, false));
        // more files: same row, flagged as grown
        touch(dir.path(), "Fresh,series/S01E02.mkv");
        let c = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Fresh,series")).await),
        )
        .await
        .unwrap();
        assert_eq!(
            (c.id, c.created, c.grew, c.file_count),
            (a.id, false, true, 2)
        );
        assert_eq!(pending_count(&db).await.unwrap(), 1);
        let listed = list(&db, Some("pending")).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].file_count, listed[0].episode_count), (2, 2));
    }

    #[tokio::test]
    async fn ignoring_a_new_show_persists_until_reset() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Unwanted,series/S01E01.mkv");
        let rec = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Unwanted,series")).await),
        )
        .await
        .unwrap();
        ignore(&db, rec.id).await.unwrap();
        assert_eq!(pending_count(&db).await.unwrap(), 0);
        assert_eq!(get(&db, rec.id).await.unwrap().state, "ignored");

        // detected again (e.g. after a restart) - still ignored, also when more files arrive
        assert_eq!(
            detect_in(&db, root, &scan(dir.path(), "Unwanted,series")).await,
            Detected::Ignored
        );
        touch(dir.path(), "Unwanted,series/S01E02.mkv");
        assert_eq!(
            detect_in(&db, root, &scan(dir.path(), "Unwanted,series")).await,
            Detected::Ignored
        );
        let ignored = list_ignored(&db).await.unwrap();
        assert_eq!(ignored.len(), 1);
        assert_eq!(ignored[0].title.as_deref(), Some("Unwanted"));

        // the user resets ignored discoveries
        assert_eq!(reset_ignored(&db).await.unwrap(), 1);
        assert!(matches!(
            detect_in(&db, root, &scan(dir.path(), "Unwanted,series")).await,
            Detected::Found(_)
        ));
    }

    #[tokio::test]
    async fn ignored_new_episodes_cover_only_those_files() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        apply_folder(
            &db,
            root,
            &scan(dir.path(), "Show,series"),
            &ApplyOptions::full(),
        )
        .await
        .unwrap();

        touch(dir.path(), "Show,series/S01E02.mkv");
        touch(dir.path(), "Show,series/S01E03.mkv");
        let rec = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Show,series")).await),
        )
        .await
        .unwrap();
        ignore(&db, rec.id).await.unwrap();
        assert_eq!(
            detect_in(&db, root, &scan(dir.path(), "Show,series")).await,
            Detected::Ignored
        );

        // a file that was not part of the decision is a meaningful change
        touch(dir.path(), "Show,series/S01E04.mkv");
        let d = found(detect_in(&db, root, &scan(dir.path(), "Show,series")).await);
        assert_eq!(d.kind, DiscoveryKind::NewEpisodes);
        assert_eq!(
            d.file_count, 1,
            "only the episode the user has not decided about"
        );
        assert_eq!(d.files[0].episode, Some(4));

        // ignoring that one as well extends the decision instead of replacing it
        let rec = record(&db, &d).await.unwrap();
        ignore(&db, rec.id).await.unwrap();
        assert_eq!(
            detect_in(&db, root, &scan(dir.path(), "Show,series")).await,
            Detected::Ignored
        );
        assert_eq!(list_ignored(&db).await.unwrap()[0].file_count, 3);
    }

    #[tokio::test]
    async fn unignoring_one_decision_makes_it_discoverable_again() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "A,movie/A.2020.mkv");
        touch(dir.path(), "B,movie/B.2021.mkv");
        for f in ["A,movie", "B,movie"] {
            let rec = record(
                &db,
                &found(detect_in(&db, root, &scan(dir.path(), f)).await),
            )
            .await
            .unwrap();
            ignore(&db, rec.id).await.unwrap();
        }
        let ignored = list_ignored(&db).await.unwrap();
        assert_eq!(ignored.len(), 2);
        let a = ignored
            .iter()
            .find(|i| i.title.as_deref() == Some("A"))
            .unwrap();
        unignore(&db, a.id).await.unwrap();
        assert!(matches!(
            detect_in(&db, root, &scan(dir.path(), "A,movie")).await,
            Detected::Found(_)
        ));
        assert_eq!(
            detect_in(&db, root, &scan(dir.path(), "B,movie")).await,
            Detected::Ignored
        );
    }

    #[tokio::test]
    async fn pending_discoveries_become_obsolete_when_resolved_elsewhere() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "One,series/S01E01.mkv");
        touch(dir.path(), "Two,series/S01E01.mkv");
        let one = scan(dir.path(), "One,series");
        let two = scan(dir.path(), "Two,series");
        for f in [&one, &two] {
            record(&db, &found(detect_in(&db, root, f).await))
                .await
                .unwrap();
        }
        assert_eq!(pending_count(&db).await.unwrap(), 2);

        // "One" is imported by a manual rescan; "Two" is deleted from disk.
        apply_folder(&db, root, &one, &ApplyOptions::full())
            .await
            .unwrap();
        std::fs::remove_dir_all(dir.path().join("Two,series")).unwrap();
        let obsolete = revalidate_pending(&db, root, &[scan(dir.path(), "One,series")])
            .await
            .unwrap();
        assert_eq!(obsolete, 2);
        assert_eq!(pending_count(&db).await.unwrap(), 0);
        assert!(list(&db, Some("obsolete")).await.unwrap().len() == 2);
    }

    #[tokio::test]
    async fn revalidation_keeps_and_refreshes_a_still_valid_discovery() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Fresh,series/S01E01.mkv");
        let rec = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Fresh,series")).await),
        )
        .await
        .unwrap();
        touch(dir.path(), "Fresh,series/S01E02.mkv");
        let obsolete = revalidate_pending(&db, root, &[scan(dir.path(), "Fresh,series")])
            .await
            .unwrap();
        assert_eq!(obsolete, 0);
        let d = get(&db, rec.id).await.unwrap();
        assert_eq!((d.state.as_str(), d.file_count), ("pending", 2));
    }

    #[tokio::test]
    async fn resolving_a_folder_settles_everything_pending_for_it() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Fresh,series/S01E01.mkv");
        let rec = record(
            &db,
            &found(detect_in(&db, root, &scan(dir.path(), "Fresh,series")).await),
        )
        .await
        .unwrap();
        let folder = dir
            .path()
            .join("Fresh,series")
            .to_string_lossy()
            .into_owned();
        assert_eq!(resolve_folder(&db, &folder, "imported").await.unwrap(), 1);
        assert_eq!(get(&db, rec.id).await.unwrap().state, "imported");
        assert_eq!(resolve_folder(&db, &folder, "imported").await.unwrap(), 0);
    }

    #[test]
    fn policy_follows_the_settings_matrix() {
        let mut s = Settings::default();
        // defaults: both update toggles on, no auto import, notifications on
        assert_eq!(
            decide(DiscoveryKind::NewMedia, &s),
            Action::Ask { notify: true }
        );
        assert_eq!(
            decide(DiscoveryKind::NewEpisodes, &s),
            Action::Ask { notify: true }
        );

        s.library.auto_import = true;
        assert_eq!(
            decide(DiscoveryKind::NewMedia, &s),
            Action::Import { notify: true }
        );

        s.sync.update_new_shows = false;
        assert_eq!(
            decide(DiscoveryKind::NewMedia, &s),
            Action::Skip,
            "toggle off beats auto import"
        );
        assert_eq!(
            decide(DiscoveryKind::NewEpisodes, &s),
            Action::Import { notify: true },
            "toggles are independent"
        );

        s.sync.update_new_episodes = false;
        assert_eq!(decide(DiscoveryKind::NewEpisodes, &s), Action::Skip);

        s.sync.update_new_shows = true;
        s.library.auto_import = false;
        s.notifications.enabled = false;
        let a = decide(DiscoveryKind::NewMedia, &s);
        assert_eq!(a, Action::Ask { notify: false });
        assert!(!a.notify(), "still recorded for review, but no toast");
    }
}
