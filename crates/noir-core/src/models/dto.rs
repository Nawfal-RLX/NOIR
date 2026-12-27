//! Data transfer objects that cross the IPC boundary (Tauri commands, the
//! headless dev server and events). Everything serialises to camelCase JSON and
//! has a hand written TypeScript mirror in `src/types/api.ts`.

use serde::{Deserialize, Serialize};

use super::{Category, MetadataState, Provider};

// ---------------------------------------------------------------------------
// Querying the library
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    #[default]
    Title,
    Year,
    Rating,
    RecentlyAdded,
    RecentlyWatched,
    Unwatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum WatchFilter {
    #[default]
    All,
    /// Every locally available episode has been watched.
    Watched,
    /// At least one locally available episode is unwatched.
    Unwatched,
    /// A partially watched episode exists.
    InProgress,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaQuery {
    /// Empty = every category.
    pub categories: Vec<Category>,
    pub search: Option<String>,
    pub favorites_only: bool,
    pub watch: WatchFilter,
    pub recently_added: bool,
    /// Keeps items with a file that has gone missing from the disk, or whose files are all gone.
    pub missing_only: bool,
    /// `Some(true)` keeps items with at least one local episode.
    pub has_local: Option<bool>,
    /// Items whose metadata needs attention (ambiguous / not found / error / credentials).
    pub needs_review: bool,
    pub sort: SortKey,
    pub dir: Option<SortDir>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

impl Default for MediaQuery {
    fn default() -> Self {
        Self {
            categories: Vec::new(),
            search: None,
            favorites_only: false,
            watch: WatchFilter::All,
            recently_added: false,
            missing_only: false,
            has_local: None,
            needs_review: false,
            sort: SortKey::Title,
            dir: None,
            limit: None,
            offset: None,
        }
    }
}

/// Everything a poster card needs. Counters are *local* numbers; the provider's
/// episode total is kept separately in `metadata_episode_count`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCard {
    pub id: i64,
    pub category: Category,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub rating: Option<f64>,
    /// Artwork cache keys, resolved through the `noir` artwork protocol.
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub favorite: bool,
    pub local_episode_count: u32,
    pub watched_count: u32,
    pub unwatched_count: u32,
    pub metadata_episode_count: Option<u32>,
    pub missing_on_disk: bool,
    pub metadata_state: MetadataState,
    pub last_watched_at: Option<i64>,
    pub added_at: i64,
    /// Local episodes added after the item itself that are still unwatched.
    pub new_episode_count: u32,
    /// True while a partially watched episode exists.
    pub in_progress: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPage {
    pub items: Vec<MediaCard>,
    pub total: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCounts {
    pub all: u32,
    pub movies: u32,
    pub series: u32,
    pub anime: u32,
    pub anime_movies: u32,
    pub favorites: u32,
    pub continue_watching: u32,
    pub recently_added: u32,
    pub new_episodes: u32,
    pub needs_review: u32,
    pub pending_discoveries: u32,
    /// Items marked "Files missing": what the Missing Media Manager lists.
    pub missing: u32,
}

// ---------------------------------------------------------------------------
// Episodes, progress and resume targets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResumeKind {
    /// A partially watched episode.
    Resume,
    /// The next unwatched episode after the last watched one.
    Next,
    /// Nothing watched yet: begin at the first episode.
    Start,
    /// Everything is watched: begin again.
    Restart,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeRef {
    pub episode_id: i64,
    pub season: i32,
    pub number: i32,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeTarget {
    pub episode: EpisodeRef,
    pub kind: ResumeKind,
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
    pub percent: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueItem {
    pub media: MediaCard,
    pub target: ResumeTarget,
    pub last_watched_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeProgress {
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
    pub watched: bool,
    pub percent: f32,
    pub last_watched_at: Option<i64>,
    pub play_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeDto {
    pub id: i64,
    pub media_id: i64,
    pub season: i32,
    pub number: i32,
    /// Last number of a multi-episode file (`S01E01-E02`).
    pub number_end: Option<i32>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub air_date: Option<String>,
    pub duration_seconds: Option<i32>,
    /// Artwork cache key of the episode still, when the provider has one.
    pub still: Option<String>,
    /// The provider's score for this episode (0-10) and the number of votes behind it.
    pub rating: Option<f64>,
    pub vote_count: Option<u32>,
    /// `tmdb`, `anilist`, `tmdb-fallback` or null when no provider data exists.
    pub metadata_source: Option<String>,
    pub available: bool,
    pub file_count: u32,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub file_size: Option<i64>,
    /// Files this episode had that are not on disk any more. They are marked, never forgotten:
    /// the episode keeps its place, its history, and comes back when the file does.
    pub missing_files: u32,
    /// The name the vanished file had when NOIR last saw it.
    pub missing_file_name: Option<String>,
    /// `season` | `absolute` | `assumed` | `movie` | `none`
    pub numbering: String,
    pub progress: EpisodeProgress,
    pub is_new: bool,
}

/// A season as the details page shows it: the season's *own* record (every value is the season's, or
/// `None` where the provider has nothing for this season - the page then shows the series' value and
/// says so) together with its own counters. Choosing a season only ever reads this; nothing here asks a
/// provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonDto {
    pub season: i32,
    pub title: Option<String>,
    /// The title in the season's original language, when it differs from `title`.
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub air_date: Option<String>,
    pub release_year: Option<i32>,
    /// 0-10, the provider's own score for this season.
    pub rating: Option<f64>,
    pub vote_count: Option<u32>,
    /// Artwork cache keys of the season's own pictures (never the series').
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    /// Who supplied the season's data: `tmdb`, `anilist`, or none.
    pub provider: Option<Provider>,
    /// The provider's id of the season (TMDB) or of the entry that is the season (AniList).
    pub external_id: Option<String>,
    /// How the season got its data: `provider`, `sequel` (found through the provider's sequel
    /// relations) or `manual` (chosen by the person).
    pub source_type: SeasonSource,
    /// When the provider was last asked for this season (unix seconds).
    pub metadata_updated_at: Option<i64>,
    pub extra: SeasonExtra,
    /// Metadata / on disk / watched / unwatched, for this season alone.
    pub stats: EpisodeStats,
}

/// What only some providers know about a season (AniList: the entry that is the season).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SeasonExtra {
    pub title_english: Option<String>,
    pub title_romaji: Option<String>,
    pub title_native: Option<String>,
    pub format: Option<String>,
    pub status: Option<String>,
    pub season_label: Option<String>,
    pub episode_duration_minutes: Option<u32>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub studios: Vec<String>,
}

/// How a season's data was found (the `source_type` column of `seasons`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeasonSource {
    /// The series' own provider lists the season (a TMDB season of the show).
    #[default]
    Provider,
    /// Found by following the provider's TV sequel relations (an AniList sequel entry).
    Sequel,
    /// Chosen by the person; automatic matching never replaces it.
    Manual,
}

impl SeasonSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SeasonSource::Provider => "provider",
            SeasonSource::Sequel => "sequel",
            SeasonSource::Manual => "manual",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "sequel" => SeasonSource::Sequel,
            "manual" => SeasonSource::Manual,
            _ => SeasonSource::Provider,
        }
    }
}

/// A file that could not be tied to an episode automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnassignedFile {
    pub file_id: i64,
    pub file_name: String,
    pub rel_path: String,
    pub size: i64,
    pub suggested_season: Option<i32>,
    pub suggested_episode: Option<i32>,
    pub role: String,
}

// ---------------------------------------------------------------------------
// Details
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedMedia {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub relation: String,
    pub format: Option<String>,
    pub year: Option<i32>,
    pub poster: Option<String>,
    /// Set when the related title is also in the local library.
    pub library_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeStats {
    /// Episodes the provider says exist (may be unknown while airing).
    pub metadata: Option<u32>,
    /// Episodes whose file is on the disk.
    pub local: u32,
    /// ... of those, the ones that are watched.
    pub watched: u32,
    /// ... and the ones that are not: what can be played and has not been seen.
    pub unwatched: u32,
    /// Episodes that are marked watched and have no file on the disk right now (never downloaded, or the
    /// file is gone). Together with `watched` these are all the episodes that were seen.
    #[serde(default)]
    pub watched_off_disk: u32,
}

/// Provider-specific display data stored as JSON in `media_items.extra`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaExtra {
    pub title_english: Option<String>,
    pub title_romaji: Option<String>,
    pub title_native: Option<String>,
    pub format: Option<String>,
    pub status: Option<String>,
    pub season_label: Option<String>,
    pub tagline: Option<String>,
    pub original_language: Option<String>,
    pub episode_duration_minutes: Option<u32>,
    pub tags: Vec<String>,
    pub studios: Vec<String>,
    pub related: Vec<RelatedMedia>,
    /// Alternative / synonym titles used for matching and search.
    pub synonyms: Vec<String>,
    /// Candidates kept while a match is ambiguous.
    pub candidates: Vec<CandidateDto>,
    /// Secondary (fallback) provider used for episode data, never the primary source.
    pub fallback: Option<FallbackInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FallbackInfo {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDetails {
    #[serde(flatten)]
    pub card: MediaCard,
    pub folder_path: String,
    pub folder_name: String,
    pub folder_title: String,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub studios: Vec<String>,
    pub title_english: Option<String>,
    pub title_romaji: Option<String>,
    pub title_native: Option<String>,
    pub format: Option<String>,
    pub status: Option<String>,
    pub season_label: Option<String>,
    pub tagline: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub season_count: Option<u32>,
    pub popularity: Option<f64>,
    pub vote_count: Option<u32>,
    pub provider: Option<Provider>,
    pub external_id: Option<String>,
    pub metadata_error: Option<String>,
    pub last_metadata_refresh: Option<i64>,
    pub fallback: Option<FallbackInfo>,
    pub related: Vec<RelatedMedia>,
    pub stats: EpisodeStats,
    pub seasons: Vec<SeasonDto>,
    pub resume: Option<ResumeTarget>,
    pub unassigned_files: u32,
    pub candidates_available: bool,
}

// ---------------------------------------------------------------------------
// Home
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeroItem {
    pub media: MediaCard,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub resume: Option<ResumeTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewEpisodesItem {
    pub media: MediaCard,
    pub count: u32,
    pub latest: EpisodeRef,
    pub added_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeData {
    pub counts: LibraryCounts,
    pub heroes: Vec<HeroItem>,
    pub continue_watching: Vec<ContinueItem>,
    pub recently_added: Vec<MediaCard>,
    pub new_episodes: Vec<NewEpisodesItem>,
    pub favorites: Vec<MediaCard>,
    pub recently_watched: Vec<MediaCard>,
}

/// External (not local!) trending titles, only produced while a provider is reachable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverItem {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    /// `movie` | `series` | `anime`
    pub kind: String,
    pub in_library: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverData {
    pub items: Vec<DiscoverItem>,
    /// True when `items` come from the on-disk cache because the provider is unreachable.
    pub stale: bool,
    pub fetched_at: Option<i64>,
    /// Why nothing is shown (offline, no credentials, ...).
    pub unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub media: MediaCard,
    /// Set when the hit matched an episode title rather than the show title.
    pub episode: Option<EpisodeRef>,
}

// ---------------------------------------------------------------------------
// Library roots, discoveries and jobs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootDto {
    pub id: i64,
    pub path: String,
    pub label: Option<String>,
    pub enabled: bool,
    /// The directory is readable right now (false for unplugged drives).
    pub available: bool,
    pub item_count: u32,
    pub last_scan_at: Option<i64>,
    pub last_successful_scan_at: Option<i64>,
}

/// A library item whose files are all gone from the disk (the "Files missing" badge), as the
/// Missing Media Manager lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingMediaItem {
    pub id: i64,
    pub category: Category,
    pub title: String,
    pub year: Option<i32>,
    /// Artwork cache key, resolved through the `noir` artwork protocol.
    pub poster: Option<String>,
    /// The folder the item lived in.
    pub folder_path: String,
    /// The library folder the item belongs to.
    pub library_folder: String,
    /// The library folder can be read right now. `false` usually means a drive that is not plugged in:
    /// the titles are not gone, their drive is.
    pub library_folder_available: bool,
    /// Files NOIR has on record for the item (none of them is on the disk).
    pub files_on_record: u32,
    /// Episodes (or the film) marked as watched: history that is lost with the item.
    pub watched_episodes: u32,
    pub favorite: bool,
    /// When the last of its files went missing (unix seconds), when known.
    pub missing_since: Option<i64>,
}

/// Why an item was left alone by "Delete Selected".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PurgeSkipReason {
    /// It was removed in the meantime.
    NotFound,
    /// It is not marked as missing (any more).
    NotMissing,
    /// A file NOIR has on record for it is on the disk again.
    FilesBack,
    /// It is the title that is playing right now.
    InUse,
    /// The disk did not answer in time, so nothing could be said about its files.
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeSkip {
    pub id: i64,
    pub title: Option<String>,
    pub reason: PurgeSkipReason,
}

/// What "Delete Selected" did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeReport {
    pub removed: u32,
    pub removed_ids: Vec<i64>,
    pub skipped: Vec<PurgeSkip>,
    pub episodes_removed: u32,
    pub files_forgotten: u32,
    pub watch_records_removed: u32,
    pub artwork_removed: u32,
    pub artwork_bytes_freed: u64,
    pub metadata_entries_removed: u32,
    /// Pictures whose records are gone but whose files could not be deleted just now (the next cache check
    /// removes them).
    pub artwork_files_left: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscoveryKind {
    NewMedia,
    NewEpisodes,
}

impl DiscoveryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DiscoveryKind::NewMedia => "new_media",
            DiscoveryKind::NewEpisodes => "new_episodes",
        }
    }
    pub fn parse(s: &str) -> Self {
        if s == "new_episodes" {
            DiscoveryKind::NewEpisodes
        } else {
            DiscoveryKind::NewMedia
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryFile {
    pub name: String,
    pub rel_path: String,
    pub size: i64,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryDto {
    pub id: i64,
    pub kind: DiscoveryKind,
    /// `pending` | `imported` | `ignored` | `obsolete`
    pub state: String,
    pub root_id: i64,
    pub media_id: Option<i64>,
    pub folder_path: String,
    pub folder_name: String,
    pub category: Category,
    pub title: String,
    pub year: Option<i32>,
    pub file_count: u32,
    /// Distinct episodes among the new files (0 for movies and unparsed files).
    pub episode_count: u32,
    pub files: Vec<DiscoveryFile>,
    /// Artwork cache key of the matched item, when it already has one.
    pub poster: Option<String>,
    pub created_at: i64,
}

/// A discovery the user chose to ignore (listed in Settings, where it can be
/// restored or all of them reset).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredDiscoveryDto {
    pub id: i64,
    pub kind: DiscoveryKind,
    pub folder_path: String,
    pub title: Option<String>,
    /// Number of files covered by the decision (0 = the whole folder).
    pub file_count: u32,
    pub ignored_at: i64,
}

/// Emitted when the watcher/reconciler finds something new.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryEvent {
    pub discovery: DiscoveryDto,
    /// The item was imported automatically according to the user's settings.
    pub auto_imported: bool,
    /// A toast should be shown (notifications enabled, policy says so).
    pub notify: bool,
    /// Number of episodes added (for `NewEpisodes` that were auto-imported).
    pub episodes_added: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    Scan,
    Sync,
    Metadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobPhase {
    Walking,
    Importing,
    Metadata,
    Artwork,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub job_id: i64,
    pub root_id: Option<i64>,
    pub kind: String,
    pub phase: JobPhase,
    pub folders_discovered: u32,
    pub files_discovered: u32,
    pub items_identified: u32,
    pub metadata_matched: u32,
    pub metadata_pending: u32,
    pub artwork_downloaded: u32,
    pub needs_review: u32,
    pub warnings: u32,
    pub current: Option<String>,
    /// `running` | `completed` | `cancelled` | `failed`
    pub state: String,
    pub error: Option<String>,
    pub started_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanWarning {
    pub path: String,
    pub message: String,
}

// --- synchronisation (Settings -> Confirm) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    NewEpisodes,
    NewShows,
    RefreshMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationState {
    Pending,
    Running,
    Completed,
    Failed,
    /// Not performed: turned off in Settings, nothing to do, or no longer wanted.
    Skipped,
    /// Stopped by the user part way; what was done stays.
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RefreshFields {
    /// Ratings, descriptions, genres, titles and other text fields.
    pub details: bool,
    /// Posters, backdrops and episode stills.
    pub artwork: bool,
    /// Episode titles, descriptions and air dates.
    pub episodes: bool,
}

impl RefreshFields {
    pub fn all() -> Self {
        Self {
            details: true,
            artwork: true,
            episodes: true,
        }
    }
    pub fn any(&self) -> bool {
        self.details || self.artwork || self.episodes
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RefreshRequest {
    pub media_ids: Vec<i64>,
    pub fields: RefreshFields,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncRequest {
    pub new_episodes: bool,
    pub new_shows: bool,
    pub refresh: Option<RefreshRequest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationStatus {
    pub kind: OperationKind,
    pub state: OperationState,
    pub processed: u32,
    pub total: u32,
    /// New items (shows, movies, episodes) brought into the library.
    pub added: u32,
    /// Existing items whose episodes or metadata were brought up to date.
    pub updated: u32,
    /// Items that could not be done; the reasons are in `errors`.
    pub failed: u32,
    /// Items that could not be done *now* (offline, rate limited, no credential yet)
    /// and were queued: they run by themselves as soon as they can.
    pub queued: u32,
    /// A one-line summary of what happened.
    pub message: Option<String>,
    /// What went wrong, one entry per problem (capped).
    pub errors: Vec<String>,
}

impl OperationStatus {
    pub fn new(kind: OperationKind, state: OperationState) -> Self {
        Self {
            kind,
            state,
            processed: 0,
            total: 0,
            added: 0,
            updated: 0,
            failed: 0,
            queued: 0,
            message: None,
            errors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub job_id: i64,
    /// `running` | `completed` | `cancelled` | `failed`
    pub state: String,
    pub operations: Vec<OperationStatus>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

// ---------------------------------------------------------------------------
// Metadata matching UI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDto {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub format: Option<String>,
    pub episode_count: Option<u32>,
    /// 0.0 – 1.0 match confidence.
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidatesResponse {
    pub provider: Provider,
    pub query: String,
    pub candidates: Vec<CandidateDto>,
    pub needs_credentials: bool,
    pub offline: bool,
    pub message: Option<String>,
}

// ---------------------------------------------------------------------------
// App / diagnostics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub platform: String,
    pub data_dir: String,
    pub cache_dir: String,
    pub config_dir: String,
    pub logs_dir: String,
    pub db_path: String,
    pub artwork_dir: String,
    pub onboarded: bool,
    pub root_count: u32,
    /// `None` until the first provider request has been attempted.
    pub online: Option<bool>,
    pub pending_metadata: u32,
    pub tmdb_credentials: crate::config::CredentialStatus,
    pub external_requests: Vec<ExternalRequestInfo>,
}

/// Plain-language list of what is ever sent to external providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalRequestInfo {
    pub provider: String,
    pub host: String,
    pub purpose: String,
    pub data_sent: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub artwork_files: u32,
    pub artwork_bytes: u64,
    /// Pictures whose download failed and that wait to be tried again.
    #[serde(default)]
    pub artwork_failed: u32,
    /// Why they failed, most frequent first: `network`, `http_error`, `not_an_image`,
    /// `cache_write`, `cache_read`, `invalid_url`.
    #[serde(default)]
    pub artwork_failures: Vec<ArtworkFailureCount>,
    pub metadata_entries: u32,
    pub metadata_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkFailureCount {
    pub kind: String,
    pub count: u32,
}

/// What the cache knows about a picture the interface could not show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkReport {
    /// `file_ok` | `repaired` | `failed` | `pending` | `unknown`.
    pub verdict: String,
    pub detail: String,
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStatus {
    /// libmpv was found and can be initialised.
    pub available: bool,
    pub version: Option<String>,
    pub library_path: Option<String>,
    pub reason: Option<String>,
    pub install_hint: Option<String>,
    /// `native` (embedded render surface) | `stream` (the page draws the picture) | `headless` (no
    /// video output) | `none`
    pub surface: String,
    pub surface_note: Option<String>,
    /// Where the page fetches its picture from (`surface` is `stream`).
    pub stream: Option<StreamInfoDto>,
}

/// What the player page says about how its picture is arriving. It goes into the log, where someone who
/// is not at this computer can read what happened (a black picture with working sound is otherwise
/// invisible from the outside).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PictureReport {
    /// `connecting` | `waiting` | `live` | `failed`
    pub phase: String,
    pub error: Option<String>,
    pub pictures: u64,
    pub width: u32,
    pub height: u32,
    /// `webgl` | `2d`
    pub renderer: Option<String>,
    /// How long the film has played without a picture, by the page's own clock.
    pub no_picture_seconds: f64,
    /// Fraction of the shown size the page asks pictures at (1, or less when it could not keep up).
    pub scale: f64,
    /// Pictures the player drew that the page was too slow to take.
    pub skipped: u64,
}

/// The address of the picture stream and the secret that opens it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfoDto {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackState {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackDto {
    pub id: i64,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub default: bool,
    pub external: bool,
    pub selected: bool,
}

/// What the Discord profile can say about a file beyond its title, found once, by the query that finds the
/// file when it is opened (so nothing more is read while it plays). The page does not receive it: it is the
/// one thing in a [`PlayerSnapshot`] that is only for the engine's own subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PresenceFacts {
    /// Where an episode sits in its series (both `None` for a film).
    pub season: Option<i32>,
    pub episode: Option<i32>,
    /// The year the title came out, when the metadata says.
    pub year: Option<i32>,
    /// The title is an anime (a series, or a film of one).
    pub anime: bool,
    /// Public addresses of pictures of it, the best first (the episode's own still, then the season's
    /// poster, the title's poster, its backdrop). Only pictures NOIR has fetched successfully are listed.
    pub pictures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    pub state: PlaybackState,
    pub episode_id: Option<i64>,
    pub media_id: Option<i64>,
    pub media_title: Option<String>,
    pub episode_label: Option<String>,
    pub episode_title: Option<String>,
    pub file_name: Option<String>,
    pub position: f64,
    pub duration: Option<f64>,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub buffering: bool,
    pub seekable: bool,
    pub video_aspect: String,
    pub hwdec_current: Option<String>,
    /// Seconds the subtitles are shifted by (positive = later).
    pub subtitle_delay: f64,
    pub audio_tracks: Vec<TrackDto>,
    pub subtitle_tracks: Vec<TrackDto>,
    pub has_next: bool,
    pub has_previous: bool,
    pub next: Option<EpisodeRef>,
    pub previous: Option<EpisodeRef>,
    pub error: Option<String>,
    /// The backend restored a saved position when the file opened.
    pub resumed_from: Option<f64>,
    /// For the Discord profile only (never sent to the page).
    #[serde(skip)]
    pub presence: Option<PresenceFacts>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PlayerCommand {
    Pause,
    Resume,
    Toggle,
    SeekRelative {
        seconds: f64,
    },
    SeekAbsolute {
        seconds: f64,
    },
    SeekPercent {
        percent: f64,
    },
    SetVolume {
        volume: f64,
    },
    SetMuted {
        muted: bool,
    },
    SetSpeed {
        speed: f64,
    },
    /// Selects an audio track (`id` = mpv track id, `None` = off).
    SetAudio {
        id: Option<i64>,
    },
    SetSubtitle {
        id: Option<i64>,
    },
    /// `auto` | `16:9` | `4:3` | `21:9` | `1:1` | `fill` ...
    SetAspect {
        aspect: String,
    },
    SubtitleDelay {
        seconds: f64,
    },
    FrameStep,
    Next,
    Previous,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerEnded {
    pub episode_id: i64,
    pub media_id: i64,
    pub completed: bool,
    pub next: Option<EpisodeRef>,
}

/// A frame taken from the film that waits to be saved or thrown away (see `PlayerService::capture_frame`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameCapture {
    /// Names this capture in `player_capture_finish`. The file behind it is the engine's own.
    pub token: String,
    /// The picture's size in pixels: the film's own, not the window's.
    pub width: u32,
    pub height: u32,
    /// Where in the film the frame is, in seconds.
    pub position: f64,
    /// The film was playing and is paused now; finishing the capture puts it back.
    pub was_playing: bool,
    /// `png` | `jpg`: what the file is.
    pub format: String,
    /// A name for the file: the title, the episode and the time in the film.
    pub suggested_name: String,
    /// Where the Save dialog should open: where the last picture went. Empty: the pictures folder.
    pub directory: String,
}

/// What became of a capture (see `PlayerService::finish_capture`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureOutcome {
    /// The picture was written to the place chosen.
    pub saved: bool,
    /// The file written; empty when nothing was saved.
    pub path: String,
    pub file_name: String,
    pub bytes: u64,
    /// The film went on playing from where it had stopped (it had been playing before the capture).
    pub resumed: bool,
}

// ---------------------------------------------------------------------------
// Results of engine commands that have no better home
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStarted {
    pub job_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRootResult {
    pub root: RootDto,
    /// The first import of the folder, running in the background.
    pub job_id: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewItem {
    pub title: String,
    pub year: Option<u16>,
    pub category: Category,
    pub files: u32,
}

/// What a folder holds, before it is added to the library ("Choose Your Media Folder").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FolderPreview {
    pub path: String,
    pub exists: bool,
    pub readable: bool,
    /// Why the folder cannot be added as it is (already added, inside / around another one).
    pub problem: Option<String>,
    /// Folders named `Title,category`.
    pub media_folders: u32,
    pub videos: u32,
    pub anime: u32,
    pub anime_movies: u32,
    pub series: u32,
    pub movies: u32,
    /// Media folders without a single video file (they can still be imported).
    pub empty_folders: u32,
    pub sample: Vec<PreviewItem>,
    pub warnings: Vec<ScanWarning>,
    /// Plain-language advice when nothing recognisable was found.
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntryDto {
    pub name: String,
    pub path: String,
    pub readable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub label: String,
    pub path: String,
}

/// One level of the in-app folder chooser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<DirEntryDto>,
    pub shortcuts: Vec<Shortcut>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkImportResult {
    pub imported: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CountResult {
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataStatus {
    /// Titles waiting for automatic matching.
    pub pending: u32,
    /// Refreshes waiting for a provider to be reachable.
    pub queued_refreshes: u32,
    /// Titles whose match needs the user (ambiguous, unknown, errors).
    pub needs_review: u32,
    pub online: Option<bool>,
}
