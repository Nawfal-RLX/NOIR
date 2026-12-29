//! Applies scan results to the database.
//!
//! Every media folder is reconciled inside one transaction, so the library is
//! never observable in a half-updated state and repeated scans are idempotent:
//!
//! * files are identified by path first and by filesystem identity second, so a
//!   renamed or moved file keeps its episode link and watch history;
//! * files that disappear are *marked missing*, never deleted;
//! * logical episodes are keyed by `(media item, season, episode)`, so two files
//!   for the same episode never create two episodes;
//! * denormalised counters are recomputed in the same transaction.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use sqlx::SqliteConnection;

use super::parser::{Numbering, ParsedEpisode};
use super::scanner::{ScannedFile, ScannedFolder};
use crate::database::repo::episodes;
use crate::database::repo::files::{self, FileRow, NewFile};
use crate::database::repo::media::{self, MediaRow, NewMedia};
use crate::database::{counters, Db};
use crate::errors::{NoirError, Result};
use crate::models::Category;
use crate::util::now_secs;

#[derive(Debug, Clone)]
pub struct ApplyOptions {
    /// Create a media item for folders the library has never seen.
    pub create_items: bool,
    /// Import files that are not known yet into *existing* items.
    pub add_new_files: bool,
    /// Flag episodes added to existing items as "new".
    pub flag_new_episodes: bool,
    /// New files that are still being written; they are left alone this round.
    pub skip_paths: HashSet<String>,
    pub now: i64,
}

impl ApplyOptions {
    /// Explicit user action (first scan, "Rescan"): import everything.
    pub fn full() -> Self {
        Self {
            create_items: true,
            add_new_files: true,
            flag_new_episodes: true,
            skip_paths: HashSet::new(),
            now: now_secs(),
        }
    }

    /// Housekeeping only: follow renames and moves, mark vanished files missing and
    /// restore returning ones. Nothing new enters the library.
    pub fn reconcile_only() -> Self {
        Self {
            create_items: false,
            add_new_files: false,
            flag_new_episodes: false,
            skip_paths: HashSet::new(),
            now: now_secs(),
        }
    }

    /// Housekeeping plus files that add no new content to a known item (a
    /// replacement encode of an existing episode, bonus material). Files in
    /// `hold_back` - genuinely new episodes awaiting a decision - stay out.
    pub fn quiet(hold_back: HashSet<String>) -> Self {
        Self {
            create_items: false,
            add_new_files: true,
            flag_new_episodes: false,
            skip_paths: hold_back,
            now: now_secs(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FolderApply {
    pub media_id: i64,
    pub created: bool,
    pub renamed_from: Option<String>,
    pub new_files: u32,
    pub new_episodes: u32,
    pub new_episode_ids: Vec<i64>,
    pub moved_files: u32,
    pub restored_files: u32,
    pub missing_files: u32,
    /// Files kept in the library but not tied to an episode (needs the user).
    pub unassigned_files: u32,
    /// New files that were left out because the options did not allow importing them.
    pub deferred_files: u32,
}

impl FolderApply {
    pub fn changed(&self) -> bool {
        self.created
            || self.renamed_from.is_some()
            || self.new_files > 0
            || self.moved_files > 0
            || self.restored_files > 0
            || self.missing_files > 0
    }
}

/// How one file is attached to the logical episode list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Association {
    pub role: &'static str,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub episode_end: Option<i64>,
    pub numbering: Numbering,
}

/// Decides, from the parse result and the folder category, what a file *is*.
pub fn plan_association(category: Category, parsed: &ParsedEpisode) -> Association {
    if parsed.is_extra {
        return Association {
            role: "extra",
            season: None,
            episode: None,
            episode_end: None,
            numbering: Numbering::None,
        };
    }
    if category.is_movie() {
        // A movie is one playable unit; every non-extra file belongs to it.
        return Association {
            role: "episode",
            season: Some(1),
            episode: Some(1),
            episode_end: None,
            numbering: Numbering::Movie,
        };
    }
    match parsed.episode {
        Some(ep) => Association {
            role: "episode",
            season: Some(parsed.season.unwrap_or(1) as i64),
            episode: Some(ep as i64),
            episode_end: parsed.episode_end.map(|e| e as i64),
            numbering: parsed.numbering,
        },
        None => Association {
            role: "episode",
            season: parsed.season.map(|s| s as i64),
            episode: None,
            episode_end: None,
            numbering: Numbering::None,
        },
    }
}

fn parse_info<'a>(assoc: &'a Association, parsed: &'a ParsedEpisode) -> files::ParseInfo<'a> {
    files::ParseInfo {
        role: assoc.role,
        season: assoc.season,
        episode: assoc.episode,
        episode_end: assoc.episode_end,
        numbering: assoc.numbering.as_str(),
        source: parsed.source.as_str(),
        title: parsed.title.as_deref(),
    }
}

fn utf8_path(p: &str) -> &Path {
    Path::new(p)
}

/// If `folder` is a renamed/moved copy of an item whose old folder is gone,
/// returns that item. Matching uses filesystem identities of the files.
async fn find_relocated_item(
    conn: &mut SqliteConnection,
    root_id: i64,
    folder: &ScannedFolder,
) -> Result<Option<MediaRow>> {
    // (identity, size, mtime): a renamed folder keeps all three for every file, whereas a
    // recycled inode number would not.
    let probes: Vec<(&str, i64, i64)> = folder
        .files
        .iter()
        .filter_map(|f| f.file_key.as_deref().map(|k| (k, f.size, f.mtime_ms)))
        .take(400)
        .collect();
    if probes.is_empty() {
        return Ok(None);
    }
    let mut counts: HashMap<i64, u32> = HashMap::new();
    for chunk in probes.chunks(150) {
        let clause = vec!["(file_key = ? AND size = ? AND mtime_ms = ?)"; chunk.len()].join(" OR ");
        let sql = format!("SELECT media_item_id, COUNT(*) FROM file_entries WHERE {clause} GROUP BY media_item_id");
        let mut q = sqlx::query_as::<_, (i64, i64)>(&sql);
        for (k, size, mtime) in chunk {
            q = q.bind(*k).bind(*size).bind(*mtime);
        }
        for (id, n) in q.fetch_all(&mut *conn).await? {
            *counts.entry(id).or_default() += n as u32;
        }
    }
    let mut best: Option<(MediaRow, u32)> = None;
    for (id, n) in counts {
        let Some(row) = media::get(&mut *conn, id).await? else {
            continue;
        };
        if row.root_id != root_id || row.folder_path == folder.path {
            continue;
        }
        // The old folder must really be gone, otherwise this is a copy / hard link.
        if utf8_path(&row.folder_path).exists() {
            continue;
        }
        let needed = (folder.files.len().min(probes.len()) as u32 / 2).max(1);
        if n >= needed && best.as_ref().map(|(_, b)| n > *b).unwrap_or(true) {
            best = Some((row, n));
        }
    }
    Ok(best.map(|(r, _)| r))
}

/// Finds the database entry a newly seen file really is: the same file after a
/// rename or move.
///
/// A matching filesystem identity alone is *not* enough, because filesystems
/// recycle inode numbers: delete one episode, copy a different one and the new
/// file may well inherit the old inode. A genuine rename keeps size and
/// modification time, so those must match as well. Without a usable identity
/// (other filesystem, Windows), the same name and size of a file that has gone
/// missing is accepted when it is unambiguous.
async fn find_move_candidate(
    conn: &mut SqliteConnection,
    sf: &ScannedFile,
) -> Result<Option<FileRow>> {
    // A row that points at this very path is not a move.
    let mut rows: Vec<FileRow> = Vec::new();
    if let Some(key) = &sf.file_key {
        rows = sqlx::query_as::<_, FileRow>(&format!(
            "SELECT {} FROM file_entries WHERE file_key = ? AND size = ? AND mtime_ms = ? AND path != ?
             ORDER BY last_seen_at DESC LIMIT 8",
            files::FILE_COLS
        ))
        .bind(key)
        .bind(sf.size)
        .bind(sf.mtime_ms)
        .bind(&sf.path)
        .fetch_all(&mut *conn)
        .await?;
    }
    if rows.is_empty() {
        rows = sqlx::query_as::<_, FileRow>(&format!(
            "SELECT {} FROM file_entries WHERE status = 'missing' AND size = ? AND file_name = ? AND path != ? LIMIT 3",
            files::FILE_COLS
        ))
        .bind(sf.size)
        .bind(&sf.file_name)
        .bind(&sf.path)
        .fetch_all(&mut *conn)
        .await?;
        if rows.len() != 1 {
            return Ok(None);
        }
    }
    // Only entries whose old location is really gone qualify.
    Ok(rows.into_iter().find(|r| !utf8_path(&r.path).exists()))
}

async fn attach_episode(
    conn: &mut SqliteConnection,
    media_id: i64,
    file_id: i64,
    assoc: &Association,
    now: i64,
    new_since: Option<i64>,
    out: &mut FolderApply,
) -> Result<()> {
    match (assoc.role, assoc.season, assoc.episode) {
        ("episode", Some(season), Some(episode)) => {
            let (ep_id, created) =
                episodes::ensure(conn, media_id, season, episode, now, new_since).await?;
            if created {
                out.new_episodes += 1;
                out.new_episode_ids.push(ep_id);
            }
            files::set_episode(conn, file_id, Some(ep_id)).await?;
        }
        ("episode", _, _) => {
            files::set_episode(conn, file_id, None).await?;
            out.unassigned_files += 1;
        }
        _ => files::set_episode(conn, file_id, None).await?,
    }
    Ok(())
}

/// Reconciles one scanned media folder with the database.
///
/// Returns `None` when the folder is unknown and `opts.create_items` is false.
pub async fn apply_folder(
    db: &Db,
    root_id: i64,
    folder: &ScannedFolder,
    opts: &ApplyOptions,
) -> Result<Option<FolderApply>> {
    let mut tx = db.begin().await?;
    let now = opts.now;
    let mut out = FolderApply::default();
    // Nothing is written (and no counter recomputed) for a folder that did not change.
    let mut dirty = false;

    let existing = media::find_by_folder(&mut *tx, &folder.path).await?;
    let media_id = match existing {
        Some(row) => row.id,
        None => {
            if let Some(old) = find_relocated_item(&mut tx, root_id, folder).await? {
                media::relocate(
                    &mut tx,
                    old.id,
                    &folder.path,
                    &folder.name,
                    folder.parsed.category,
                    &folder.parsed.title,
                    folder.parsed.year,
                )
                .await?;
                if old.category != folder.parsed.category {
                    // A different category means a different provider: forget the
                    // old match (and everything that came with it) but keep every
                    // bit of user data.
                    media::reset_provider_data(&mut tx, old.id).await?;
                }
                out.renamed_from = Some(old.folder_path.clone());
                dirty = true;
                old.id
            } else if opts.create_items {
                out.created = true;
                dirty = true;
                media::insert(
                    &mut tx,
                    &NewMedia {
                        root_id,
                        folder_path: &folder.path,
                        folder_name: &folder.name,
                        category: folder.parsed.category,
                        folder_title: &folder.parsed.title,
                        folder_year: folder.parsed.year,
                        now,
                    },
                )
                .await?
            } else {
                return Ok(None);
            }
        }
    };
    out.media_id = media_id;
    let category = folder.parsed.category;
    let is_movie = category.is_movie();
    // Episodes added to a pre-existing item are "new"; the first import is not.
    let new_since = (!out.created && opts.flag_new_episodes && !is_movie).then_some(now);

    let known = files::list_for_media(&mut *tx, media_id).await?;
    let by_path: HashMap<&str, &FileRow> = known.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    // Rows that were relocated to a new path during this pass: the stale snapshot in
    // `known` still carries their old path and must not be mistaken for vanished files.
    let mut relocated: HashSet<i64> = HashSet::new();

    for sf in &folder.files {
        seen.insert(sf.path.as_str());
        let assoc = plan_association(category, &sf.parsed);

        if let Some(row) = by_path.get(sf.path.as_str()) {
            let was_missing = !row.is_present();
            let unchanged = !was_missing
                && row.size == sf.size
                && row.mtime_ms == sf.mtime_ms
                && (sf.file_key.is_none() || row.file_key == sf.file_key);
            if !unchanged {
                files::touch_present(
                    &mut tx,
                    row.id,
                    sf.size,
                    sf.mtime_ms,
                    sf.file_key.as_deref(),
                    now,
                )
                .await?;
                dirty = true;
            }
            if was_missing {
                out.restored_files += 1;
            }
            if !row.manual_override {
                let changed_parse = row.role != assoc.role
                    || row.parsed_season != assoc.season
                    || row.parsed_episode != assoc.episode
                    || row.parsed_episode_end != assoc.episode_end
                    || row.numbering != assoc.numbering.as_str();
                if changed_parse || row.episode_id.is_none() && assoc.episode.is_some() {
                    dirty = true;
                    files::set_parse(&mut tx, row.id, &parse_info(&assoc, &sf.parsed)).await?;
                    attach_episode(&mut tx, media_id, row.id, &assoc, now, None, &mut out).await?;
                } else if row.role == "episode"
                    && row.episode_id.is_none()
                    && assoc.episode.is_none()
                {
                    out.unassigned_files += 1;
                }
            } else if row.episode_id.is_none() {
                out.unassigned_files += 1;
            }
            continue;
        }

        // Not known by path.
        if opts.skip_paths.contains(&sf.path) {
            continue;
        }
        if let Some(old) = find_move_candidate(&mut tx, sf).await? {
            let moved_between_items = old.media_item_id != media_id;
            files::relocate(
                &mut tx,
                old.id,
                media_id,
                &sf.path,
                &sf.rel_path,
                &sf.file_name,
            )
            .await?;
            files::touch_present(
                &mut tx,
                old.id,
                sf.size,
                sf.mtime_ms,
                sf.file_key.as_deref(),
                now,
            )
            .await?;
            relocated.insert(old.id);
            out.moved_files += 1;
            dirty = true;
            if moved_between_items {
                files::set_parse(&mut tx, old.id, &parse_info(&assoc, &sf.parsed)).await?;
                sqlx::query("UPDATE file_entries SET manual_override = 0 WHERE id = ?")
                    .bind(old.id)
                    .execute(&mut *tx)
                    .await?;
                attach_episode(&mut tx, media_id, old.id, &assoc, now, None, &mut out).await?;
                // The item the file came from may now hold an empty episode.
                episodes::prune_orphans(&mut tx, old.media_item_id).await?;
                counters::recompute_media(&mut tx, old.media_item_id).await?;
            }
            continue;
        }

        if !(opts.add_new_files || out.created) {
            out.deferred_files += 1;
            continue;
        }
        let file_id = files::insert(
            &mut tx,
            &NewFile {
                media_item_id: media_id,
                path: &sf.path,
                rel_path: &sf.rel_path,
                file_name: &sf.file_name,
                size: sf.size,
                mtime_ms: sf.mtime_ms,
                file_key: sf.file_key.as_deref(),
                role: assoc.role,
                parsed_season: assoc.season,
                parsed_episode: assoc.episode,
                parsed_episode_end: assoc.episode_end,
                numbering: assoc.numbering.as_str(),
                parse_source: sf.parsed.source.as_str(),
                file_title: sf.parsed.title.as_deref(),
                discovered_incrementally: !out.created,
                now,
            },
        )
        .await?;
        out.new_files += 1;
        dirty = true;
        attach_episode(&mut tx, media_id, file_id, &assoc, now, new_since, &mut out).await?;
    }

    // Anything previously present that was not listed this time has vanished.
    for row in &known {
        if row.is_present()
            && !relocated.contains(&row.id)
            && !seen.contains(row.path.as_str())
            && !opts.skip_paths.contains(&row.path)
        {
            files::mark_missing(&mut tx, row.id, now).await?;
            out.missing_files += 1;
            dirty = true;
        }
    }

    if dirty {
        episodes::prune_orphans(&mut tx, media_id).await?;
        refresh_missing_flag(&mut tx, media_id).await?;
        counters::recompute_media(&mut tx, media_id).await?;
    }
    tx.commit().await?;
    Ok(Some(out))
}

/// What [`apply_folder`] *would* do with a scanned folder, computed without
/// writing anything. Discovery uses it to decide whether there is anything new
/// to tell the user about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderPlan {
    /// The item the folder belongs to (by path, or by identity after a rename).
    pub media_id: Option<i64>,
    pub relocated_from: Option<String>,
    /// Indices into `ScannedFolder::files` of files the library has never seen.
    pub new_files: Vec<usize>,
    /// The subset of `new_files` that would create a *new logical episode*. The rest
    /// are replacements of known episodes, bonus material or unparsed files and add
    /// no new content.
    pub new_episode_files: Vec<usize>,
    /// Distinct `(season, episode)` pairs behind `new_episode_files`.
    pub new_episode_count: u32,
    pub moved_files: u32,
    pub restored_files: u32,
    pub missing_files: u32,
}

pub async fn plan_folder(
    conn: &mut SqliteConnection,
    root_id: i64,
    folder: &ScannedFolder,
) -> Result<FolderPlan> {
    let mut plan = FolderPlan::default();
    let existing = media::find_by_folder(&mut *conn, &folder.path).await?;
    match existing {
        Some(row) => plan.media_id = Some(row.id),
        None => {
            if let Some(old) = find_relocated_item(conn, root_id, folder).await? {
                plan.media_id = Some(old.id);
                plan.relocated_from = Some(old.folder_path);
            }
        }
    }
    let category = folder.parsed.category;
    let Some(media_id) = plan.media_id else {
        plan.new_files = (0..folder.files.len()).collect();
        let mut keys = HashSet::new();
        for (i, sf) in folder.files.iter().enumerate() {
            let a = plan_association(category, &sf.parsed);
            if let ("episode", Some(s), Some(e)) = (a.role, a.season, a.episode) {
                plan.new_episode_files.push(i);
                keys.insert((s, e));
            }
        }
        plan.new_episode_count = keys.len() as u32;
        return Ok(plan);
    };
    let known_keys: HashSet<(i64, i64)> = sqlx::query_as::<_, (i64, i64)>(
        "SELECT season_number, episode_number FROM episodes WHERE media_item_id = ?",
    )
    .bind(media_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let mut new_keys: HashSet<(i64, i64)> = HashSet::new();
    let known = files::list_for_media(&mut *conn, media_id).await?;
    let by_path: HashMap<&str, &FileRow> = known.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut relocated: HashSet<i64> = HashSet::new();
    for (i, sf) in folder.files.iter().enumerate() {
        seen.insert(sf.path.as_str());
        if let Some(row) = by_path.get(sf.path.as_str()) {
            if !row.is_present() {
                plan.restored_files += 1;
            }
            continue;
        }
        match find_move_candidate(conn, sf).await? {
            Some(old) if !relocated.contains(&old.id) => {
                relocated.insert(old.id);
                plan.moved_files += 1;
            }
            _ => {
                plan.new_files.push(i);
                let a = plan_association(category, &sf.parsed);
                if let ("episode", Some(s), Some(e)) = (a.role, a.season, a.episode) {
                    if !known_keys.contains(&(s, e)) {
                        plan.new_episode_files.push(i);
                        new_keys.insert((s, e));
                    }
                }
            }
        }
    }
    plan.new_episode_count = new_keys.len() as u32;
    plan.missing_files = known
        .iter()
        .filter(|r| r.is_present() && !relocated.contains(&r.id) && !seen.contains(r.path.as_str()))
        .count() as u32;
    Ok(plan)
}

/// `missing_on_disk`: the item once had files and none of them is present.
async fn refresh_missing_flag(conn: &mut SqliteConnection, media_id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE media_items SET missing_on_disk =
            CASE WHEN EXISTS (SELECT 1 FROM file_entries f WHERE f.media_item_id = media_items.id)
                  AND NOT EXISTS (SELECT 1 FROM file_entries f WHERE f.media_item_id = media_items.id AND f.status = 'present')
                 THEN 1 ELSE 0 END
         WHERE id = ?",
    )
    .bind(media_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The folder (or its whole library root) is no longer accessible. History,
/// favourites and metadata stay; the files are flagged as missing.
pub async fn apply_missing_folder(db: &Db, media_id: i64) -> Result<u64> {
    let mut tx = db.begin().await?;
    let changed = files::mark_all_missing_for_media(&mut tx, media_id, now_secs()).await?;
    media::set_missing(&mut tx, media_id, true).await?;
    counters::recompute_media(&mut tx, media_id).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Marks every item of `root_id` whose folder was *not* part of `seen` as missing.
pub async fn mark_unseen_folders(db: &Db, root_id: i64, seen: &HashSet<String>) -> Result<u32> {
    let items = media::list_by_root(db.pool(), root_id).await?;
    let mut n = 0;
    for item in items {
        if !seen.contains(&item.folder_path) {
            let was_missing = item.missing_on_disk;
            apply_missing_folder(db, item.id).await?;
            if !was_missing {
                n += 1;
            }
        }
    }
    Ok(n)
}

pub async fn apply_missing_root(db: &Db, root_id: i64) -> Result<u32> {
    mark_unseen_folders(db, root_id, &HashSet::new()).await
}

// ---------------------------------------------------------------------------
// Manual corrections
// ---------------------------------------------------------------------------

/// The user tells NOIR which episode a file is. The choice is sticky: later
/// scans never overwrite it.
pub async fn assign_file(db: &Db, file_id: i64, season: i64, episode: i64) -> Result<()> {
    if !(0..=99).contains(&season) || !(1..=9999).contains(&episode) {
        return Err(NoirError::invalid(
            "Season must be 0-99 and episode 1-9999.",
        ));
    }
    let mut tx = db.begin().await?;
    let file = files::get(&mut *tx, file_id)
        .await?
        .ok_or_else(|| NoirError::not_found("file"))?;
    let now = now_secs();
    let (ep_id, _) =
        episodes::ensure(&mut tx, file.media_item_id, season, episode, now, None).await?;
    sqlx::query(
        "UPDATE file_entries SET role = 'episode', manual_override = 1, parsed_season = ?, parsed_episode = ?,
                parsed_episode_end = NULL, numbering = 'season', parse_source = 'manual', episode_id = ? WHERE id = ?",
    )
    .bind(season)
    .bind(episode)
    .bind(ep_id)
    .bind(file_id)
    .execute(&mut *tx)
    .await?;
    episodes::prune_orphans(&mut tx, file.media_item_id).await?;
    counters::recompute_media(&mut tx, file.media_item_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Marks a file as bonus material (or back to a regular episode file).
pub async fn set_file_extra(db: &Db, file_id: i64, extra: bool) -> Result<()> {
    let mut tx = db.begin().await?;
    let file = files::get(&mut *tx, file_id)
        .await?
        .ok_or_else(|| NoirError::not_found("file"))?;
    if extra {
        sqlx::query("UPDATE file_entries SET role = 'extra', manual_override = 1, episode_id = NULL WHERE id = ?")
            .bind(file_id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE file_entries SET role = 'episode', manual_override = 0 WHERE id = ?")
            .bind(file_id)
            .execute(&mut *tx)
            .await?;
    }
    episodes::prune_orphans(&mut tx, file.media_item_id).await?;
    counters::recompute_media(&mut tx, file.media_item_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Re-parses every non-manual file of an item with the current parser rules and
/// re-links episodes. Repairs associations made by older versions or by a rename.
pub async fn repair_media(db: &Db, media_id: i64) -> Result<u32> {
    let mut tx = db.begin().await?;
    let item = media::get(&mut *tx, media_id)
        .await?
        .ok_or_else(|| NoirError::not_found("media item"))?;
    let rows = files::list_for_media(&mut *tx, media_id).await?;
    let now = now_secs();
    let mut changed = 0;
    let mut scratch = FolderApply::default();
    for row in rows.iter().filter(|r| !r.manual_override) {
        let comps: Vec<&str> = row.rel_path.split('/').collect();
        let parsed = super::parser::parse_episode(&comps, item.category);
        let assoc = plan_association(item.category, &parsed);
        files::set_parse(&mut tx, row.id, &parse_info(&assoc, &parsed)).await?;
        let before = row.episode_id;
        attach_episode(&mut tx, media_id, row.id, &assoc, now, None, &mut scratch).await?;
        let after: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT episode_id FROM file_entries WHERE id = ?")
                .bind(row.id)
                .fetch_optional(&mut *tx)
                .await?;
        if after.and_then(|a| a.0) != before {
            changed += 1;
        }
    }
    episodes::prune_orphans(&mut tx, media_id).await?;
    counters::recompute_media(&mut tx, media_id).await?;
    tx.commit().await?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::scanner::tests::{spec_tree, touch};
    use crate::library::scanner::{scan_media_folder, scan_root, ScanOptions};
    use std::sync::atomic::AtomicBool;

    /// Writes a file with specific content (so its size differs from `touch`).
    fn write_bytes(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    async fn setup() -> (Db, tempfile::TempDir, i64) {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        let root_id =
            crate::database::repo::roots::insert(&mut conn, dir.path().to_str().unwrap(), None, 1)
                .await
                .unwrap();
        (db, dir, root_id)
    }

    async fn import_all(db: &Db, root_id: i64, dir: &Path) -> Vec<FolderApply> {
        let cancel = AtomicBool::new(false);
        let scan = scan_root(dir, &ScanOptions::default(), &cancel, &mut |_| {}).unwrap();
        let mut out = Vec::new();
        for f in &scan.folders {
            out.push(
                apply_folder(db, root_id, f, &ApplyOptions::full())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        out
    }

    async fn counts(db: &Db, title: &str) -> (i64, i64, i64) {
        sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT local_episode_count, watched_local_count, id FROM media_items WHERE folder_title = ?",
        )
        .bind(title)
        .fetch_one(db.pool())
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn imports_the_documented_tree() {
        let (db, dir, root) = setup().await;
        spec_tree(dir.path());
        let applied = import_all(&db, root, dir.path()).await;
        assert_eq!(applied.len(), 5);
        assert!(applied.iter().all(|a| a.created));

        assert_eq!(counts(&db, "Cyberpunk Edgerunners").await.0, 6);
        assert_eq!(counts(&db, "Mr Robot").await.0, 4);
        assert_eq!(
            counts(&db, "The Matrix").await.0,
            1,
            "a movie is one playable unit"
        );
        assert_eq!(counts(&db, "Demon Slayer - Mugen Train").await.0, 1);
        assert_eq!(
            counts(&db, "Seitokai ni mo Ana wa Aru").await.0,
            0,
            "empty show is still imported"
        );

        let seasons: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT season_number, COUNT(*) FROM episodes e JOIN media_items m ON m.id = e.media_item_id
             WHERE m.folder_title = 'Cyberpunk Edgerunners' GROUP BY season_number ORDER BY 1",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(seasons, vec![(1, 3), (2, 3)]);
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn repeated_scans_never_duplicate_anything() {
        let (db, dir, root) = setup().await;
        spec_tree(dir.path());
        import_all(&db, root, dir.path()).await;
        let second = import_all(&db, root, dir.path()).await;
        assert!(second
            .iter()
            .all(|a| !a.created && a.new_files == 0 && a.new_episodes == 0 && !a.changed()));
        for table in ["media_items", "episodes", "file_entries"] {
            let (n,): (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(db.pool())
                .await
                .unwrap();
            let expected = match table {
                "media_items" => 5,
                "episodes" => 6 + 4 + 1 + 1,
                _ => 6 + 4 + 1 + 1,
            };
            assert_eq!(n, expected, "{table}");
        }
    }

    #[tokio::test]
    async fn new_episodes_extend_an_existing_show_without_duplicating_it() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        touch(dir.path(), "Show,series/S01E02.mkv");
        touch(dir.path(), "Show,series/S01E03.mkv");
        touch(dir.path(), "Show,series/S01E04.mkv");
        import_all(&db, root, dir.path()).await;
        let (local, _, id) = counts(&db, "Show").await;
        assert_eq!(local, 4);
        // watch two of them
        for ep in [1, 2] {
            sqlx::query(
                "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, updated_at)
                 SELECT id, media_item_id, 100, 1, 1 FROM episodes WHERE media_item_id = ? AND episode_number = ?",
            )
            .bind(id)
            .bind(ep)
            .execute(db.pool())
            .await
            .unwrap();
        }
        let mut c = db.pool().acquire().await.unwrap();
        counters::recompute_media(&mut c, id).await.unwrap();
        drop(c);
        assert_eq!(counts(&db, "Show").await, (4, 2, id));

        touch(dir.path(), "Show,series/S01E05.mkv");
        touch(dir.path(), "Show,series/S01E06.mkv");
        let applied = import_all(&db, root, dir.path()).await;
        assert_eq!(applied[0].new_files, 2);
        assert_eq!(applied[0].new_episodes, 2);
        assert!(!applied[0].created);
        assert_eq!(
            counts(&db, "Show").await,
            (6, 2, id),
            "local 6, watched 2 => unwatched 4"
        );
        let (shows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(shows, 1);
        let (new_flagged,): (i64,) =
            sqlx::query_as("SELECT new_local_count FROM media_items WHERE id = ?")
                .bind(id)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(new_flagged, 2);
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn removed_files_are_marked_missing_and_history_survives_a_restore() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        touch(dir.path(), "Show,series/S01E02.mkv");
        import_all(&db, root, dir.path()).await;
        let (_, _, id) = counts(&db, "Show").await;
        sqlx::query(
            "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, updated_at)
             SELECT id, media_item_id, 50, 1, 1 FROM episodes WHERE media_item_id = ? AND episode_number = 1",
        )
        .bind(id)
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("INSERT INTO favorites(media_item_id, added_at) VALUES (?, 1)")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();

        std::fs::remove_file(dir.path().join("Show,series/S01E01.mkv")).unwrap();
        let a = import_all(&db, root, dir.path()).await;
        assert_eq!(a[0].missing_files, 1);
        let (local, watched, _) = counts(&db, "Show").await;
        assert_eq!(
            (local, watched),
            (1, 0),
            "a missing file no longer counts as local"
        );
        let (fav,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM favorites")
            .fetch_one(db.pool())
            .await
            .unwrap();
        let (progress,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM watch_progress")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(
            (fav, progress),
            (1, 1),
            "history and favourites are preserved"
        );

        touch(dir.path(), "Show,series/S01E01.mkv");
        let a = import_all(&db, root, dir.path()).await;
        assert_eq!(a[0].restored_files, 1);
        assert_eq!(
            counts(&db, "Show").await,
            (2, 1, id),
            "restored file regains its watched state"
        );
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn renamed_files_keep_their_episode_and_progress() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        import_all(&db, root, dir.path()).await;
        let (_, _, id) = counts(&db, "Show").await;
        sqlx::query(
            "INSERT INTO watch_progress(episode_id, media_item_id, position_seconds, watched, updated_at)
             SELECT id, media_item_id, 50, 1, 1 FROM episodes WHERE media_item_id = ?",
        )
        .bind(id)
        .execute(db.pool())
        .await
        .unwrap();

        std::fs::rename(
            dir.path().join("Show,series/S01E01.mkv"),
            dir.path().join("Show,series/Show.S01E01.1080p.WEB.mkv"),
        )
        .unwrap();
        let a = import_all(&db, root, dir.path()).await;
        assert_eq!(a[0].moved_files, 1);
        assert_eq!(a[0].new_files, 0);
        let (files_n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM file_entries")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(files_n, 1, "rename must not create a second file entry");
        assert_eq!(counts(&db, "Show").await, (1, 1, id));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn renaming_a_media_folder_relocates_the_item() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Old Name,series/S01E01.mkv");
        touch(dir.path(), "Old Name,series/S01E02.mkv");
        import_all(&db, root, dir.path()).await;
        sqlx::query("INSERT INTO favorites(media_item_id, added_at) SELECT id, 1 FROM media_items")
            .execute(db.pool())
            .await
            .unwrap();
        std::fs::rename(
            dir.path().join("Old Name,series"),
            dir.path().join("New Name,series"),
        )
        .unwrap();
        let a = import_all(&db, root, dir.path()).await;
        assert_eq!(
            a[0].renamed_from
                .as_deref()
                .map(|p| p.ends_with("Old Name,series")),
            Some(true)
        );
        let (items,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        let (fav,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM favorites")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!((items, fav), (1, 1));
        let (title,): (String,) = sqlx::query_as("SELECT folder_title FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(title, "New Name");
    }

    #[tokio::test]
    async fn season_directories_and_ambiguous_files_are_associated_or_preserved() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/Season 1/Episode 01.mkv");
        touch(dir.path(), "Show,series/S2/E01.mkv");
        touch(dir.path(), "Show,series/S2/random name.mkv");
        touch(dir.path(), "Show,series/Extras/Making of.mkv");
        let a = import_all(&db, root, dir.path()).await;
        assert_eq!(a[0].unassigned_files, 1);
        let (local, _, id) = counts(&db, "Show").await;
        assert_eq!(
            local, 2,
            "only associated episodes count; the ambiguous file is preserved"
        );
        let rows: Vec<(String, Option<i64>, String)> = sqlx::query_as(
            "SELECT file_name, episode_id, role FROM file_entries ORDER BY file_name",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows
            .iter()
            .any(|r| r.0 == "random name.mkv" && r.1.is_none() && r.2 == "episode"));
        assert!(rows
            .iter()
            .any(|r| r.0 == "Making of.mkv" && r.2 == "extra"));

        // The user resolves the ambiguous file; the choice survives rescans.
        let (fid,): (i64,) =
            sqlx::query_as("SELECT id FROM file_entries WHERE file_name = 'random name.mkv'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assign_file(&db, fid, 2, 2).await.unwrap();
        assert_eq!(counts(&db, "Show").await.0, 3);
        import_all(&db, root, dir.path()).await;
        let (season, ep): (i64, i64) = sqlx::query_as(
            "SELECT e.season_number, e.episode_number FROM file_entries f JOIN episodes e ON e.id = f.episode_id WHERE f.id = ?",
        )
        .bind(fid)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!((season, ep), (2, 2));
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
        let _ = id;
    }

    #[tokio::test]
    async fn unstable_files_are_skipped_until_they_settle() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        import_all(&db, root, dir.path()).await;
        touch(dir.path(), "Show,series/S01E02.mkv");
        let (folder, _) =
            scan_media_folder(&dir.path().join("Show,series"), &ScanOptions::default()).unwrap();
        let mut opts = ApplyOptions::full();
        opts.skip_paths.insert(
            crate::testutil::join_rel(dir.path(), "Show,series/S01E02.mkv")
                .to_string_lossy()
                .into_owned(),
        );
        let a = apply_folder(&db, root, &folder, &opts)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.new_files, 0);
        assert_eq!(counts(&db, "Show").await.0, 1);
        let a = apply_folder(&db, root, &folder, &ApplyOptions::full())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.new_files, 1);
        assert_eq!(counts(&db, "Show").await.0, 2);
    }

    #[tokio::test]
    async fn unknown_folders_are_not_created_when_creation_is_not_allowed() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "New Show,series/S01E01.mkv");
        let (folder, _) =
            scan_media_folder(&dir.path().join("New Show,series"), &ScanOptions::default())
                .unwrap();
        let mut opts = ApplyOptions::full();
        opts.create_items = false;
        assert!(apply_folder(&db, root, &folder, &opts)
            .await
            .unwrap()
            .is_none());
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn vanished_folder_is_flagged_not_deleted() {
        let (db, dir, root) = setup().await;
        spec_tree(dir.path());
        import_all(&db, root, dir.path()).await;
        std::fs::remove_dir_all(dir.path().join("mr.robot,series")).unwrap();
        let cancel = AtomicBool::new(false);
        let scan = scan_root(dir.path(), &ScanOptions::default(), &cancel, &mut |_| {}).unwrap();
        let seen: HashSet<String> = scan.folders.iter().map(|f| f.path.clone()).collect();
        let n = mark_unseen_folders(&db, root, &seen).await.unwrap();
        assert_eq!(n, 1);
        let (missing, local): (bool, i64) =
            sqlx::query_as("SELECT missing_on_disk, local_episode_count FROM media_items WHERE folder_title = 'Mr Robot'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert!(missing);
        assert_eq!(local, 0);
    }

    #[tokio::test]
    async fn unchanged_folders_are_not_written_again() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        import_all(&db, root, dir.path()).await;
        sqlx::query("UPDATE media_items SET updated_at = 0")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE file_entries SET last_seen_at = 0")
            .execute(db.pool())
            .await
            .unwrap();
        let again = import_all(&db, root, dir.path()).await;
        assert!(!again[0].changed());
        let (updated,): (i64,) = sqlx::query_as("SELECT updated_at FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        let (seen,): (i64,) = sqlx::query_as("SELECT last_seen_at FROM file_entries")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(
            (updated, seen),
            (0, 0),
            "a no-op scan must not touch any row"
        );
    }

    #[tokio::test]
    async fn plan_agrees_with_apply() {
        let (db, dir, root) = setup().await;
        for n in 1..=4 {
            touch(dir.path(), &format!("Show,series/S01E0{n}.mkv"));
        }
        import_all(&db, root, dir.path()).await;

        // two new files, one deleted file, one file that comes back after being missing
        touch(dir.path(), "Show,series/S01E05.mkv");
        touch(dir.path(), "Show,series/S01E06.mkv");
        std::fs::remove_file(dir.path().join("Show,series/S01E01.mkv")).unwrap();
        let (folder, _) =
            scan_media_folder(&dir.path().join("Show,series"), &ScanOptions::default()).unwrap();

        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        drop(conn);
        assert!(plan.media_id.is_some());
        assert_eq!(plan.new_files.len(), 2);
        assert_eq!(plan.missing_files, 1);
        let (n_before,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM file_entries")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(n_before, 4, "planning must not write");

        let applied = apply_folder(&db, root, &folder, &ApplyOptions::full())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(plan.new_files.len() as u32, applied.new_files);
        assert_eq!(plan.missing_files, applied.missing_files);
        assert_eq!(plan.moved_files, applied.moved_files);
        assert_eq!(plan.restored_files, applied.restored_files);

        // after applying there is nothing left to discover
        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        assert!(plan.new_files.is_empty());
        assert_eq!(plan.missing_files, 0);
    }

    #[tokio::test]
    async fn plan_for_an_unknown_folder_lists_every_file() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Fresh,anime/[Grp] Fresh - 01.mkv");
        touch(dir.path(), "Fresh,anime/[Grp] Fresh - 02.mkv");
        let (folder, _) =
            scan_media_folder(&dir.path().join("Fresh,anime"), &ScanOptions::default()).unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        assert_eq!(plan.media_id, None);
        assert_eq!(plan.new_files, vec![0, 1]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn plan_recognises_a_renamed_folder_and_reconcile_without_creation_still_applies_it() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Old,series/S01E01.mkv");
        import_all(&db, root, dir.path()).await;
        std::fs::rename(dir.path().join("Old,series"), dir.path().join("New,series")).unwrap();
        let (folder, _) =
            scan_media_folder(&dir.path().join("New,series"), &ScanOptions::default()).unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        drop(conn);
        assert!(plan.media_id.is_some());
        assert!(plan
            .relocated_from
            .as_deref()
            .unwrap()
            .ends_with("Old,series"));
        assert!(plan.new_files.is_empty());
        assert_eq!(plan.moved_files, 1);

        // Automatic reconciliation (creation and import of new files switched off) must still follow the rename.
        let mut opts = ApplyOptions::full();
        opts.create_items = false;
        opts.add_new_files = false;
        let a = apply_folder(&db, root, &folder, &opts)
            .await
            .unwrap()
            .unwrap();
        assert!(a.renamed_from.is_some());
        let (title,): (String,) = sqlx::query_as("SELECT folder_title FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(title, "New");
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn plan_separates_new_episodes_from_replacements_and_bonus_files() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "Show,series/S01E01.mkv");
        touch(dir.path(), "Show,series/S01E02.mkv");
        import_all(&db, root, dir.path()).await;

        std::fs::remove_file(dir.path().join("Show,series/S01E01.mkv")).unwrap();
        write_bytes(
            dir.path(),
            "Show,series/S01E01.1080p.mkv",
            b"a considerably better encode of the same episode",
        ); // replacement of a known episode
        touch(dir.path(), "Show,series/S01E03.mkv"); // genuinely new
        touch(dir.path(), "Show,series/Extras/Trailer.mkv"); // bonus material
        let (folder, _) =
            scan_media_folder(&dir.path().join("Show,series"), &ScanOptions::default()).unwrap();

        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        drop(conn);
        assert_eq!(plan.new_files.len(), 3);
        assert_eq!(plan.new_episode_files.len(), 1);
        assert_eq!(plan.new_episode_count, 1);
        let new_ep = &folder.files[plan.new_episode_files[0]];
        assert!(new_ep.file_name.contains("S01E03"));

        // Housekeeping adds the replacement and the trailer, but holds the new episode back.
        let hold: HashSet<String> = plan
            .new_episode_files
            .iter()
            .map(|&i| folder.files[i].path.clone())
            .collect();
        let a = apply_folder(&db, root, &folder, &ApplyOptions::quiet(hold))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((a.new_files, a.new_episodes), (2, 0));
        assert_eq!(
            counts(&db, "Show").await.0,
            2,
            "E01 is available again through its replacement"
        );
        let (new_flagged,): (i64,) = sqlx::query_as("SELECT new_local_count FROM media_items")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(new_flagged, 0, "a replacement is not a new episode");

        // The held-back episode is still discoverable.
        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        drop(conn);
        assert_eq!(plan.new_episode_count, 1);
        assert_eq!(plan.new_files.len(), 1);
        assert!(counters::verify_all(db.pool()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn replacing_a_movie_file_is_not_a_discovery() {
        let (db, dir, root) = setup().await;
        touch(dir.path(), "The Matrix,movie/The.Matrix.1999.mkv");
        import_all(&db, root, dir.path()).await;
        std::fs::remove_file(dir.path().join("The Matrix,movie/The.Matrix.1999.mkv")).unwrap();
        write_bytes(
            dir.path(),
            "The Matrix,movie/The.Matrix.1999.1080p.BluRay.mkv",
            b"remastered release with a different size",
        );
        let (folder, _) = scan_media_folder(
            &dir.path().join("The Matrix,movie"),
            &ScanOptions::default(),
        )
        .unwrap();
        let mut conn = db.pool().acquire().await.unwrap();
        let plan = plan_folder(&mut conn, root, &folder).await.unwrap();
        drop(conn);
        assert_eq!(plan.new_files.len(), 1);
        assert!(
            plan.new_episode_files.is_empty(),
            "the movie already has its single playable unit"
        );
        let a = apply_folder(&db, root, &folder, &ApplyOptions::quiet(HashSet::new()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.new_files, 1);
        assert_eq!(counts(&db, "The Matrix").await.0, 1);
    }

    #[test]
    fn association_rules() {
        use crate::library::parser::parse_episode;
        let a = plan_association(
            Category::Movie,
            &parse_episode(&["The.Matrix.1999.mkv"], Category::Movie),
        );
        assert_eq!((a.role, a.season, a.episode), ("episode", Some(1), Some(1)));
        let a = plan_association(
            Category::Movie,
            &parse_episode(&["Trailer.mkv"], Category::Movie),
        );
        assert_eq!(a.role, "extra");
        let a = plan_association(
            Category::Anime,
            &parse_episode(&["[Grp] Show - 05.mkv"], Category::Anime),
        );
        assert_eq!(
            (a.season, a.episode, a.numbering),
            (Some(1), Some(5), Numbering::Absolute)
        );
        let a = plan_association(
            Category::Series,
            &parse_episode(&["whatever.mkv"], Category::Series),
        );
        assert_eq!((a.role, a.episode), ("episode", None));
    }
}
