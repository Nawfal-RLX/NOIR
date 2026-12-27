/**
 * The shapes the engine speaks. Mirrors `crates/noir-core/src/models/dto.rs`, the
 * settings in `config/settings.rs` and the event payloads in `services/events.rs`.
 * Field names are camelCase on the wire; enum spellings are noted where they differ
 * (categories are kebab-case, metadata states snake_case).
 */

// ---------------------------------------------------------------------------
// Vocabulary
// ---------------------------------------------------------------------------

export type Category = 'anime' | 'anime-movie' | 'series' | 'movie';
export type Provider = 'tmdb' | 'anilist';
export type MetadataState =
  | 'pending'
  | 'matched'
  | 'manual'
  | 'ambiguous'
  | 'not_found'
  | 'needs_credentials'
  | 'error';

export type SortKey =
  | 'title'
  | 'year'
  | 'rating'
  | 'recentlyAdded'
  | 'recentlyWatched'
  | 'unwatched';
export type SortDir = 'asc' | 'desc';
export type WatchFilter = 'all' | 'watched' | 'unwatched' | 'inProgress';

// ---------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------

export interface MediaQuery {
  /** Empty = every category. */
  categories?: Category[];
  search?: string | null;
  favoritesOnly?: boolean;
  watch?: WatchFilter;
  recentlyAdded?: boolean;
  missingOnly?: boolean;
  hasLocal?: boolean | null;
  needsReview?: boolean;
  sort?: SortKey;
  dir?: SortDir | null;
  limit?: number | null;
  offset?: number | null;
}

/** Everything a poster card needs. Counters are local numbers. */
export interface MediaCard {
  id: number;
  category: Category;
  title: string;
  originalTitle: string | null;
  year: number | null;
  rating: number | null;
  /** Artwork cache keys: resolve with `artUrl(key)`. */
  poster: string | null;
  backdrop: string | null;
  favorite: boolean;
  localEpisodeCount: number;
  watchedCount: number;
  unwatchedCount: number;
  metadataEpisodeCount: number | null;
  missingOnDisk: boolean;
  metadataState: MetadataState;
  lastWatchedAt: number | null;
  addedAt: number;
  newEpisodeCount: number;
  inProgress: boolean;
}

export interface MediaPage {
  items: MediaCard[];
  total: number;
}

export interface LibraryCounts {
  all: number;
  movies: number;
  series: number;
  anime: number;
  animeMovies: number;
  favorites: number;
  continueWatching: number;
  recentlyAdded: number;
  newEpisodes: number;
  needsReview: number;
  pendingDiscoveries: number;
  /** Items marked "Files missing": what the Missing Media Manager lists. */
  missing: number;
}

/** An item marked "Files missing", as the Missing Media Manager lists it. */
export interface MissingMediaItem {
  id: number;
  category: Category;
  title: string;
  year: number | null;
  /** Artwork cache key. */
  poster: string | null;
  folderPath: string;
  libraryFolder: string;
  /** `false` usually means a drive that is not plugged in: the titles are not gone, their drive is. */
  libraryFolderAvailable: boolean;
  filesOnRecord: number;
  /** History that is lost with the item. */
  watchedEpisodes: number;
  favorite: boolean;
  /** Unix seconds. */
  missingSince: number | null;
}

/** Why an item was left alone by "Delete Selected". */
export type PurgeSkipReason = 'not-found' | 'not-missing' | 'files-back' | 'in-use' | 'unverified';

export interface PurgeSkip {
  id: number;
  title: string | null;
  reason: PurgeSkipReason;
}

/** What "Delete Selected" did. */
export interface PurgeReport {
  removed: number;
  removedIds: number[];
  skipped: PurgeSkip[];
  episodesRemoved: number;
  filesForgotten: number;
  watchRecordsRemoved: number;
  artworkRemoved: number;
  artworkBytesFreed: number;
  metadataEntriesRemoved: number;
  artworkFilesLeft: number;
}

export type ResumeKind = 'resume' | 'next' | 'start' | 'restart';

export interface EpisodeRef {
  episodeId: number;
  season: number;
  number: number;
  title: string | null;
}

export interface ResumeTarget {
  episode: EpisodeRef;
  kind: ResumeKind;
  positionSeconds: number;
  durationSeconds: number | null;
  percent: number;
}

export interface ContinueItem {
  media: MediaCard;
  target: ResumeTarget;
  lastWatchedAt: number | null;
}

export interface EpisodeProgress {
  positionSeconds: number;
  durationSeconds: number | null;
  watched: boolean;
  percent: number;
  lastWatchedAt: number | null;
  playCount: number;
}

export interface EpisodeDto {
  id: number;
  mediaId: number;
  season: number;
  number: number;
  numberEnd: number | null;
  title: string | null;
  description: string | null;
  airDate: string | null;
  durationSeconds: number | null;
  still: string | null;
  /** The provider's score for this episode (0-10) and how many votes are behind it. */
  rating: number | null;
  voteCount: number | null;
  /** `tmdb` | `anilist` | `tmdb-fallback` | null (no provider data). */
  metadataSource: string | null;
  available: boolean;
  fileCount: number;
  fileName: string | null;
  filePath: string | null;
  fileSize: number | null;
  /** Files the episode had that are not on disk any more (never forgotten). */
  missingFiles: number;
  /** The name the vanished file had when NOIR last saw it. */
  missingFileName: string | null;
  /** `season` | `absolute` | `assumed` | `movie` | `none` */
  numbering: string;
  progress: EpisodeProgress;
  isNew: boolean;
}

/**
 * How a season's data was found: `provider` (the series' own provider lists the season), `sequel`
 * (found through the provider's sequel relations) or `manual` (chosen by the person; automatic
 * matching never replaces it).
 */
export type SeasonSource = 'provider' | 'sequel' | 'manual';

/** What only some providers know about a season (AniList: the entry that is the season). */
export interface SeasonExtra {
  titleEnglish: string | null;
  titleRomaji: string | null;
  titleNative: string | null;
  format: string | null;
  status: string | null;
  seasonLabel: string | null;
  episodeDurationMinutes: number | null;
  genres: string[];
  tags: string[];
  studios: string[];
}

/**
 * One season as the details page shows it. Every value is the season's *own*, or `null` where the
 * provider has nothing for this season - the page then shows the series' value and says so (see
 * `seasonModel.ts`). Choosing a season only ever reads this; nothing here asks a provider.
 */
export interface SeasonDto {
  season: number;
  title: string | null;
  /** The title in the season's original language, when it differs from `title`. */
  originalTitle: string | null;
  overview: string | null;
  airDate: string | null;
  releaseYear: number | null;
  /** 0-10, the provider's own score for this season. */
  rating: number | null;
  voteCount: number | null;
  /** Artwork cache keys of the season's own pictures (never the series'). */
  poster: string | null;
  backdrop: string | null;
  /** Who supplied the season's data, if anyone. */
  provider: Provider | null;
  /** The provider's id of the season (TMDB) or of the entry that is the season (AniList). */
  externalId: string | null;
  sourceType: SeasonSource;
  /** When the provider was last asked about this season (unix seconds). */
  metadataUpdatedAt: number | null;
  extra: SeasonExtra;
  /** Metadata / on disk / watched / unwatched for this season alone. */
  stats: EpisodeStats;
}

/** What refreshing, or choosing the entry of, one season did. */
export interface SeasonRefreshOutcome {
  season: number;
  updated: boolean;
  episodesWritten: number;
}

export interface UnassignedFile {
  fileId: number;
  fileName: string;
  relPath: string;
  size: number;
  suggestedSeason: number | null;
  suggestedEpisode: number | null;
  role: string;
}

export interface RelatedMedia {
  provider: Provider;
  externalId: string;
  title: string;
  relation: string;
  format: string | null;
  year: number | null;
  poster: string | null;
  libraryId: number | null;
}

export interface EpisodeStats {
  /** Episodes the provider says exist (unknown while airing). */
  metadata: number | null;
  /** Episodes whose file is on the disk. */
  local: number;
  /** ... of those, the ones that are watched. */
  watched: number;
  /** ... and the ones that are not: what can be played and has not been seen. */
  unwatched: number;
  /** Episodes marked watched that have no file on the disk right now (never downloaded, or the file is gone). */
  watchedOffDisk: number;
}

export interface FallbackInfo {
  provider: Provider;
  externalId: string;
  title: string;
}

/** `MediaCard` fields are flattened into the details. */
export interface MediaDetails extends MediaCard {
  folderPath: string;
  folderName: string;
  folderTitle: string;
  description: string | null;
  genres: string[];
  tags: string[];
  studios: string[];
  titleEnglish: string | null;
  titleRomaji: string | null;
  titleNative: string | null;
  format: string | null;
  status: string | null;
  seasonLabel: string | null;
  tagline: string | null;
  runtimeMinutes: number | null;
  seasonCount: number | null;
  popularity: number | null;
  voteCount: number | null;
  provider: Provider | null;
  externalId: string | null;
  metadataError: string | null;
  lastMetadataRefresh: number | null;
  fallback: FallbackInfo | null;
  related: RelatedMedia[];
  stats: EpisodeStats;
  seasons: SeasonDto[];
  resume: ResumeTarget | null;
  unassignedFiles: number;
  candidatesAvailable: boolean;
}

export interface HeroItem {
  media: MediaCard;
  description: string | null;
  genres: string[];
  resume: ResumeTarget | null;
}

export interface NewEpisodesItem {
  media: MediaCard;
  count: number;
  latest: EpisodeRef;
  addedAt: number;
}

export interface HomeData {
  counts: LibraryCounts;
  heroes: HeroItem[];
  continueWatching: ContinueItem[];
  recentlyAdded: MediaCard[];
  newEpisodes: NewEpisodesItem[];
  favorites: MediaCard[];
  recentlyWatched: MediaCard[];
}

export interface DiscoverItem {
  provider: Provider;
  externalId: string;
  title: string;
  year: number | null;
  overview: string | null;
  poster: string | null;
  rating: number | null;
  /** `movie` | `series` | `anime` */
  kind: string;
  inLibrary: boolean;
}

export interface DiscoverData {
  items: DiscoverItem[];
  /** Served from the on-disk cache because the provider cannot be reached. */
  stale: boolean;
  fetchedAt: number | null;
  unavailableReason: string | null;
}

export interface SearchHit {
  media: MediaCard;
  /** Set when the hit matched an episode title rather than the show title. */
  episode: EpisodeRef | null;
}

// ---------------------------------------------------------------------------
// Folders, scans, discoveries
// ---------------------------------------------------------------------------

export interface RootDto {
  id: number;
  path: string;
  label: string | null;
  enabled: boolean;
  /** Readable right now (false for unplugged drives). */
  available: boolean;
  itemCount: number;
  lastScanAt: number | null;
  lastSuccessfulScanAt: number | null;
}

export type DiscoveryKind = 'newMedia' | 'newEpisodes';

export interface DiscoveryFile {
  name: string;
  relPath: string;
  size: number;
  season: number | null;
  episode: number | null;
}

export interface DiscoveryDto {
  id: number;
  kind: DiscoveryKind;
  /** `pending` | `imported` | `ignored` | `obsolete` */
  state: string;
  rootId: number;
  mediaId: number | null;
  folderPath: string;
  folderName: string;
  category: Category;
  title: string;
  year: number | null;
  fileCount: number;
  episodeCount: number;
  files: DiscoveryFile[];
  poster: string | null;
  createdAt: number;
}

export interface IgnoredDiscoveryDto {
  id: number;
  kind: DiscoveryKind;
  folderPath: string;
  title: string | null;
  /** 0 = the whole folder. */
  fileCount: number;
  ignoredAt: number;
}

export interface DiscoveryEvent {
  discovery: DiscoveryDto;
  /** Imported automatically because of the user's settings. */
  autoImported: boolean;
  /** A toast should be shown. */
  notify: boolean;
  episodesAdded: number;
}

export type JobPhase = 'walking' | 'importing' | 'metadata' | 'artwork' | 'done';

export interface ScanProgress {
  jobId: number;
  rootId: number | null;
  kind: string;
  phase: JobPhase;
  foldersDiscovered: number;
  filesDiscovered: number;
  itemsIdentified: number;
  metadataMatched: number;
  metadataPending: number;
  artworkDownloaded: number;
  needsReview: number;
  warnings: number;
  current: string | null;
  /** `running` | `completed` | `cancelled` | `failed` */
  state: string;
  error: string | null;
  startedAt: number;
}

export interface ImportResult {
  mediaId: number | null;
  created: boolean;
  episodesAdded: number;
  filesAdded: number;
}

export interface JobStarted {
  jobId: number;
}

export interface AddRootResult {
  root: RootDto;
  jobId: number;
}

export interface BulkImportResult {
  imported: number;
  failed: number;
}

export interface CountResult {
  count: number;
}

// ---------------------------------------------------------------------------
// Synchronisation (Settings -> Confirm)
// ---------------------------------------------------------------------------

export type OperationKind = 'newEpisodes' | 'newShows' | 'refreshMetadata';
export type OperationState =
  | 'pending'
  | 'running'
  | 'completed'
  | 'failed'
  | 'skipped'
  | 'cancelled';

export interface RefreshFields {
  /** Ratings, descriptions, genres, titles. */
  details: boolean;
  /** Posters, backdrops, episode stills. */
  artwork: boolean;
  /** Episode titles, descriptions, air dates. */
  episodes: boolean;
}

export interface RefreshRequest {
  mediaIds: number[];
  fields: RefreshFields;
}

export interface SyncRequest {
  newEpisodes: boolean;
  newShows: boolean;
  refresh?: RefreshRequest | null;
}

export interface OperationStatus {
  kind: OperationKind;
  state: OperationState;
  processed: number;
  total: number;
  added: number;
  updated: number;
  failed: number;
  /** Could not be done now (offline, rate limited, no credential): queued. */
  queued: number;
  message: string | null;
  errors: string[];
}

export interface SyncProgress {
  jobId: number;
  /** `running` | `completed` | `cancelled` | `failed` */
  state: string;
  operations: OperationStatus[];
  startedAt: number;
  finishedAt: number | null;
}

// ---------------------------------------------------------------------------
// Metadata matching
// ---------------------------------------------------------------------------

export interface CandidateDto {
  provider: Provider;
  externalId: string;
  title: string;
  originalTitle: string | null;
  year: number | null;
  overview: string | null;
  poster: string | null;
  rating: number | null;
  format: string | null;
  episodeCount: number | null;
  /** 0..1 */
  score: number;
}

export interface CandidatesResponse {
  provider: Provider;
  query: string;
  candidates: CandidateDto[];
  needsCredentials: boolean;
  offline: boolean;
  message: string | null;
}

export interface MatchSummary {
  mediaId: number;
  provider: Provider;
  externalId: string;
  title: string;
  year: number | null;
  fallbackUsed: boolean;
}

export type MatchOutcome =
  | { outcome: 'matched'; provider: Provider; externalId: string; title: string; score: number }
  | { outcome: 'ambiguous'; candidates: number }
  | { outcome: 'notFound' }
  | { outcome: 'needsCredentials' }
  | { outcome: 'offline' }
  | { outcome: 'retry'; message: string }
  | { outcome: 'failed'; message: string }
  | { outcome: 'skipped' };

export interface RefreshOutcome {
  updated: boolean;
  rematch: MatchOutcome | null;
  episodesWritten: number;
  partial: boolean;
  fallbackUsed: boolean;
}

export interface MetadataStatus {
  pending: number;
  queuedRefreshes: number;
  needsReview: number;
  online: boolean | null;
}

export interface CredentialStatus {
  configured: boolean;
  /** `environment` | `stored` */
  source: 'environment' | 'stored' | null;
  /** `apiKey` (v3) | `accessToken` (v4 read token) */
  kind: 'apiKey' | 'accessToken' | null;
  /** `••••c9f2` - the only part of the credential the interface ever sees. */
  hint: string | null;
}

export interface CredentialTest {
  ok: boolean;
  /** TMDB answered at all (false: offline or blocked). */
  reachable: boolean;
  message: string;
  kind: 'apiKey' | 'accessToken' | null;
}

export interface ProbeResult {
  ok: boolean;
  message: string;
}

export interface ProviderStatus {
  provider: Provider;
  /** `unknown` | `online` | `offline` */
  reachability: 'unknown' | 'online' | 'offline';
  lastError: string | null;
  lastSuccessAt: number | null;
  configured: boolean;
}

export interface Connectivity {
  /** null until a provider has been contacted. */
  online: boolean | null;
  providers: ProviderStatus[];
}

export interface ArtworkFailureCount {
  /** `network`, `http_error`, `not_an_image`, `cache_write`, `cache_read`, `invalid_url`. */
  kind: string;
  count: number;
}

export interface CacheStats {
  artworkFiles: number;
  artworkBytes: number;
  /** Pictures that could not be fetched and wait to be tried again. */
  artworkFailed: number;
  /** Why they failed, most frequent first. */
  artworkFailures: ArtworkFailureCount[];
  metadataEntries: number;
  metadataBytes: number;
}

/** What the cache knows about a picture the interface could not draw. */
export interface ArtworkReport {
  verdict: 'file_ok' | 'repaired' | 'failed' | 'pending' | 'unknown';
  detail: string;
}

// ---------------------------------------------------------------------------
// App, folders and diagnostics
// ---------------------------------------------------------------------------

export interface ExternalRequestInfo {
  provider: string;
  host: string;
  purpose: string;
  dataSent: string;
}

export interface AppInfo {
  version: string;
  platform: string;
  dataDir: string;
  cacheDir: string;
  configDir: string;
  logsDir: string;
  dbPath: string;
  artworkDir: string;
  onboarded: boolean;
  rootCount: number;
  online: boolean | null;
  pendingMetadata: number;
  tmdbCredentials: CredentialStatus;
  externalRequests: ExternalRequestInfo[];
}

export interface PreviewItem {
  title: string;
  year: number | null;
  category: Category;
  files: number;
}

export interface FolderPreview {
  path: string;
  exists: boolean;
  readable: boolean;
  /** Why this folder cannot be used (missing, unreadable, overlapping). */
  problem: string | null;
  mediaFolders: number;
  videos: number;
  anime: number;
  animeMovies: number;
  series: number;
  movies: number;
  emptyFolders: number;
  sample: PreviewItem[];
  warnings: string[];
  hint: string | null;
}

export interface DirEntryDto {
  name: string;
  path: string;
  readable: boolean;
}

export interface Shortcut {
  label: string;
  path: string;
}

export interface DirListing {
  path: string;
  parent: string | null;
  entries: DirEntryDto[];
  shortcuts: Shortcut[];
  truncated: boolean;
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

export type PlaybackState = 'idle' | 'loading' | 'playing' | 'paused' | 'ended' | 'error';

export interface PlayerStatus {
  /** libmpv was found and can be initialised. */
  available: boolean;
  version: string | null;
  libraryPath: string | null;
  reason: string | null;
  installHint: string | null;
  /**
   * `native` (an embedded surface behind the page) | `stream` (libmpv draws, this page paints the
   * frames: Windows) | `headless` (no video output) | `none`
   */
  surface: 'native' | 'stream' | 'headless' | 'none';
  surfaceNote: string | null;
  /** Where the page fetches its picture from, and the secret that opens it (`surface` is `stream`). */
  stream: StreamInfo | null;
}

export interface StreamInfo {
  /** `http://127.0.0.1:<port>` */
  url: string;
  token: string;
}

/** What the player page tells the engine about how its picture is arriving (for the log). */
export interface PictureReport {
  phase: 'connecting' | 'waiting' | 'live' | 'failed';
  error: string | null;
  pictures: number;
  width: number;
  height: number;
  renderer: 'webgl' | '2d' | null;
  /** The page's own opinion: the film has played for this long without a picture. */
  noPictureSeconds: number;
  /** Fraction of the shown size pictures are asked for (below 1: the page could not keep up). */
  scale: number;
  /** Pictures the player drew that the page was too slow to take. */
  skipped: number;
}

/** A frame taken from the film that waits to be saved or thrown away (`player_capture_frame`). */
export interface FrameCapture {
  /** Names this capture in `player_capture_finish`. */
  token: string;
  /** The picture's size in pixels: the film's own, not the window's. */
  width: number;
  height: number;
  /** Where in the film the frame is, in seconds. */
  position: number;
  /** The film was playing and is paused now; finishing the capture puts it back. */
  wasPlaying: boolean;
  /** What the file is. */
  format: 'png' | 'jpg';
  /** A name for the file: the title, the episode and the time in the film. */
  suggestedName: string;
  /** Where the Save dialog should open; empty: the pictures folder. */
  directory: string;
}

/** What became of a capture (`player_capture_finish`). */
export interface CaptureOutcome {
  saved: boolean;
  /** The file written; empty when nothing was saved. */
  path: string;
  fileName: string;
  bytes: number;
  /** The film went on playing from where it had stopped. */
  resumed: boolean;
}

export interface TrackDto {
  id: number;
  title: string | null;
  lang: string | null;
  codec: string | null;
  default: boolean;
  external: boolean;
  selected: boolean;
}

export interface PlayerSnapshot {
  state: PlaybackState;
  episodeId: number | null;
  mediaId: number | null;
  mediaTitle: string | null;
  episodeLabel: string | null;
  episodeTitle: string | null;
  fileName: string | null;
  position: number;
  duration: number | null;
  volume: number;
  muted: boolean;
  speed: number;
  buffering: boolean;
  seekable: boolean;
  videoAspect: string;
  hwdecCurrent: string | null;
  /** Seconds the subtitles are shifted by (positive = later). */
  subtitleDelay: number;
  audioTracks: TrackDto[];
  subtitleTracks: TrackDto[];
  hasNext: boolean;
  hasPrevious: boolean;
  next: EpisodeRef | null;
  previous: EpisodeRef | null;
  error: string | null;
  /** The backend restored a saved position when the file opened. */
  resumedFrom: number | null;
}

export type PlayerCommand =
  | { type: 'pause' }
  | { type: 'resume' }
  | { type: 'toggle' }
  | { type: 'seekRelative'; seconds: number }
  | { type: 'seekAbsolute'; seconds: number }
  | { type: 'seekPercent'; percent: number }
  | { type: 'setVolume'; volume: number }
  | { type: 'setMuted'; muted: boolean }
  | { type: 'setSpeed'; speed: number }
  | { type: 'setAudio'; id: number | null }
  | { type: 'setSubtitle'; id: number | null }
  | { type: 'setAspect'; aspect: string }
  | { type: 'subtitleDelay'; seconds: number }
  | { type: 'frameStep' }
  | { type: 'next' }
  | { type: 'previous' };

export interface PlayerEnded {
  episodeId: number;
  mediaId: number;
  completed: boolean;
  next: EpisodeRef | null;
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/** The backgrounds on offer (checked against `tests/fixtures/appearance.json`); `custom` is worked out from `customBackground`. */
export type ThemeName = 'noir' | 'midnight' | 'amoled' | 'graphite' | 'ember' | 'forest' | 'ocean' | 'plum' | 'wine' | 'custom';
/** The accent colours on offer; `custom` is `customAccent`. */
export type AccentName =
  | 'violet'
  | 'indigo'
  | 'blue'
  | 'sky'
  | 'cyan'
  | 'teal'
  | 'emerald'
  | 'lime'
  | 'amber'
  | 'orange'
  | 'red'
  | 'rose'
  | 'pink'
  | 'fuchsia'
  | 'custom';
export type AnimationMode = 'system' | 'full' | 'reduced';
export type LogLevel = 'error' | 'warn' | 'info' | 'debug' | 'trace';

export interface Settings {
  library: {
    startupScan: boolean;
    monitorFilesystem: boolean;
    periodicReconcileMinutes: number;
    autoImport: boolean;
  };
  sync: {
    /** "Update New Episodes" */
    updateNewEpisodes: boolean;
    /** "Update New Shows & Movies" */
    updateNewShows: boolean;
    /** "Refresh Metadata" */
    refreshMetadata: boolean;
  };
  metadata: {
    language: string;
    includeAdult: boolean;
    animeProvider: 'anilist' | 'tmdb';
    titleLanguage: 'english' | 'romaji' | 'native';
    animeEpisodeFallback: boolean;
    cacheTtlHours: number;
  };
  player: {
    watchedThresholdPercent: number;
    resumePlayback: boolean;
    resumeMinSeconds: number;
    autoplayNext: boolean;
    autoplayCountdownSeconds: number;
    hardwareDecoding: string;
    volume: number;
    muted: boolean;
    seekStepSeconds: number;
    seekStepLongSeconds: number;
    preferredAudioLanguages: string;
    preferredSubtitleLanguages: string;
    subtitlesDefaultOn: boolean;
    subtitleAutoLoad: boolean;
  };
  notifications: {
    enabled: boolean;
    durationMs: number;
    showArtwork: boolean;
  };
  appearance: {
    theme: ThemeName;
    accent: AccentName;
    /** The accent when `accent` is `custom`, as `#rrggbb`. */
    customAccent: string;
    /** The background when `theme` is `custom`, as `#rrggbb`. */
    customBackground: string;
    animations: AnimationMode;
  };
  screenshot: {
    /** The keys that take a picture of the film while it plays, written as `Ctrl+Shift+S`. */
    shortcut: string;
    format: 'png' | 'jpg';
    /** Where the last one was saved; empty: the pictures folder. */
    lastDirectory: string;
  };
  performance: {
    metadataConcurrency: number;
    imageConcurrency: number;
    watcherDebounceMs: number;
    fileStableMs: number;
    maxScanDepth: number;
    artworkCacheMaxMb: number;
  };
  logging: {
    level: LogLevel;
  };
  discord: {
    /** Show NOIR on the Discord profile. The engine keeps it off until `consentGiven`. */
    enabled: boolean;
    /** The person read what is shared, and agreed. */
    consentGiven: boolean;
    /** Name the title and the episode. Off: the profile only says "Watching in NOIR". */
    showActivity: boolean;
  };
}

/** What the connection to the Discord app on this computer is doing. */
export type DiscordState = 'disabled' | 'waiting' | 'connecting' | 'connected' | 'error';
/** What is on the profile right now. */
export type DiscordShown = 'none' | 'browsing' | 'generic' | 'watching';

export interface DiscordStatus {
  state: DiscordState;
  /** A sentence for the person: why NOIR is waiting, or what went wrong. */
  detail: string | null;
  /** The user name Discord greeted NOIR with. Kept in memory only. */
  user: string | null;
  shown: DiscordShown;
}

export type DeepPartial<T> = { [K in keyof T]?: T[K] extends object ? DeepPartial<T[K]> : T[K] };

// ---------------------------------------------------------------------------
// Events (engine -> interface)
// ---------------------------------------------------------------------------

export interface LibraryChange {
  /** Empty = anything may have changed. */
  mediaIds: number[];
  /** `scan` | `import` | `metadata` | `watch` | `favorite` | `files` | `remove` */
  reason: string;
}

export interface MetadataQueueStatus {
  pending: number;
  queuedRefreshes: number;
  working: boolean;
}

export interface Notice {
  level: 'info' | 'warning' | 'error';
  message: string;
}

export interface EventMap {
  'scan-progress': ScanProgress;
  'sync-progress': SyncProgress;
  discovery: DiscoveryEvent;
  'discoveries-changed': { pending: number };
  'library-changed': LibraryChange;
  'metadata-queue': MetadataQueueStatus;
  connectivity: Connectivity;
  'player-state': PlayerSnapshot;
  'player-ended': PlayerEnded;
  'settings-changed': Settings;
  'discord-status': DiscordStatus;
  notice: Notice;
}

export type EventName = keyof EventMap;

/** What a failed command rejects with. */
export interface IpcErrorShape {
  code: string;
  message: string;
  retryable: boolean;
}
