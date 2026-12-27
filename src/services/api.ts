/**
 * One typed function per engine command (`crates/noir-core/src/services/engine.rs`,
 * the `commands!` table). Screens call these through the query hooks in
 * `@/hooks/queries`; direct use is for actions (buttons, dialogs).
 */
import { transport } from './transport';
import type {
  AddRootResult,
  AppInfo,
  ArtworkReport,
  BulkImportResult,
  CacheStats,
  CandidatesResponse,
  CaptureOutcome,
  Connectivity,
  ContinueItem,
  CountResult,
  CredentialStatus,
  CredentialTest,
  DeepPartial,
  DirListing,
  DiscordStatus,
  DiscoverData,
  DiscoveryDto,
  EpisodeDto,
  FolderPreview,
  FrameCapture,
  HomeData,
  IgnoredDiscoveryDto,
  ImportResult,
  JobStarted,
  LibraryCounts,
  MatchSummary,
  MediaDetails,
  MediaPage,
  MediaQuery,
  MetadataStatus,
  MissingMediaItem,
  PictureReport,
  PlayerCommand,
  PlayerSnapshot,
  PlayerStatus,
  ProbeResult,
  Provider,
  PurgeReport,
  RefreshFields,
  RefreshOutcome,
  RootDto,
  ScanProgress,
  SearchHit,
  SeasonRefreshOutcome,
  Settings,
  SyncProgress,
  SyncRequest,
  UnassignedFile,
} from '@/types/api';

const call = <T>(command: string, args?: Record<string, unknown>) =>
  transport.call<T>(command, args);

export const api = {
  // --- application
  appInfo: () => call<AppInfo>('app_info'),
  completeOnboarding: () => call<null>('onboarding_complete'),
  logsTail: (lines = 200) => call<string[]>('logs_tail', { lines }),
  listDir: (path?: string | null, showHidden = false) =>
    call<DirListing>('fs_list_dir', { path: path ?? null, showHidden }),
  inspectFolder: (path: string) => call<FolderPreview>('folder_inspect', { path }),

  // --- settings, credentials, connectivity
  settings: () => call<Settings>('settings_get'),
  updateSettings: (patch: DeepPartial<Settings>) => call<Settings>('settings_update', { patch }),
  resetSettings: () => call<Settings>('settings_reset'),
  discordStatus: () => call<DiscordStatus>('discord_status'),
  credentialStatus: () => call<CredentialStatus>('credential_status'),
  /** `null` removes the stored credential. */
  setCredential: (value: string | null) => call<CredentialStatus>('credential_set', { value }),
  /** Tests `value`, or the saved credential when omitted. */
  testCredential: (value?: string | null) =>
    call<CredentialTest>('credential_test', { value: value ?? null }),
  testAnilist: () => call<ProbeResult>('anilist_test'),
  connectivity: () => call<Connectivity>('connectivity_get'),
  retryConnectivity: () => call<Connectivity>('connectivity_retry'),

  // --- library folders
  roots: () => call<RootDto[]>('roots_list'),
  addRoot: (path: string, label?: string | null) =>
    call<AddRootResult>('root_add', { path, label: label ?? null }),
  updateRoot: (id: number, change: { enabled?: boolean; label?: string }) =>
    call<RootDto>('root_update', { id, ...change }),
  removeRoot: (id: number) => call<null>('root_remove', { id }),

  // --- scans and synchronisation
  startScan: (rootId?: number | null) => call<JobStarted>('scan_start', { rootId: rootId ?? null }),
  cancelScan: (jobId?: number | null) => call<boolean>('scan_cancel', { jobId: jobId ?? null }),
  scanStatus: () => call<ScanProgress[]>('scan_status'),
  scanHistory: (limit = 10) => call<Record<string, unknown>[]>('scan_history', { limit }),
  startSync: (request: SyncRequest) => call<JobStarted>('sync_start', { request }),
  syncStatus: () => call<SyncProgress | null>('sync_status'),
  cancelSync: () => call<boolean>('sync_cancel'),
  syncHistory: (limit = 10) => call<SyncProgress[]>('sync_history', { limit }),

  // --- browsing
  home: () => call<HomeData>('home'),
  continueWatching: (limit = 200) => call<ContinueItem[]>('continue_watching', { limit }),
  discover: (force = false) => call<DiscoverData>('discover', { force }),
  library: (query: MediaQuery = {}) => call<MediaPage>('library_list', { query }),
  counts: () => call<LibraryCounts>('library_counts'),
  /** Items marked "Files missing", with what removing them would take away. */
  missingMedia: () => call<MissingMediaItem[]>('missing_media_list'),
  /**
   * "Delete Selected": removes the chosen items that are still missing, completely and for good. Video
   * files on the disk are never touched.
   */
  purgeMissingMedia: (ids: number[]) => call<PurgeReport>('missing_media_purge', { ids }),
  search: (text: string, limit = 24) => call<SearchHit[]>('search', { text, limit }),
  details: (id: number) => call<MediaDetails>('media_details', { id }),
  episodes: (id: number) => call<EpisodeDto[]>('media_episodes', { id }),
  unassigned: (id: number) => call<UnassignedFile[]>('media_unassigned', { id }),

  // --- watch state and manual corrections
  setFavorite: (id: number, favorite: boolean) => call<null>('media_favorite', { id, favorite }),
  /** Marks a whole title (or one season of it) watched or unwatched. */
  setMediaWatched: (id: number, watched: boolean, season?: number | null) =>
    call<null>('media_watched', { id, watched, season: season ?? null }),
  setEpisodeWatched: (id: number, watched: boolean) =>
    call<null>('episode_watched', { id, watched }),
  /** Development builds only: the engine writes what it knows about the title or season on screen to its log. */
  diagnosticsView: (id: number, season: number | null) => call<null>('diagnostics_view', { id, season }),
  assignFile: (fileId: number, season: number, episode: number) =>
    call<null>('file_assign', { fileId, season, episode }),
  setFileExtra: (fileId: number, extra: boolean) => call<null>('file_extra', { fileId, extra }),
  repairMedia: (id: number) => call<CountResult>('media_repair', { id }),

  // --- metadata
  matchCandidates: (mediaId: number, query?: string | null, provider?: Provider | null) =>
    call<CandidatesResponse>('match_candidates', {
      mediaId,
      query: query ?? null,
      provider: provider ?? null,
    }),
  setMatch: (mediaId: number, provider: Provider, externalId: string) =>
    call<MatchSummary>('match_set', { mediaId, provider, externalId }),
  resetMatch: (mediaId: number) => call<null>('match_reset', { mediaId }),
  refresh: (mediaId: number, fields?: RefreshFields | null) =>
    call<RefreshOutcome>('media_refresh', { mediaId, fields: fields ?? null }),
  /** Asks the provider again about one season only; the series, the other seasons and watch history stay as they are. */
  refreshSeason: (mediaId: number, season: number) =>
    call<SeasonRefreshOutcome>('season_refresh', { mediaId, season }),
  /** A search for the AniList entry that is one season of an anime. */
  seasonCandidates: (mediaId: number, season: number, query?: string | null) =>
    call<CandidatesResponse>('season_match_candidates', {
      mediaId,
      season,
      query: query ?? null,
    }),
  /** The person's choice of the entry that is this season; kept until they take it back. */
  setSeasonMatch: (mediaId: number, season: number, externalId: string) =>
    call<SeasonRefreshOutcome>('season_match_set', { mediaId, season, externalId }),
  /** Takes a hand-made season association back; the season is then looked up automatically. */
  clearSeasonMatch: (mediaId: number, season: number) =>
    call<null>('season_match_clear', { mediaId, season }),
  metadataStatus: () => call<MetadataStatus>('metadata_status'),
  cacheStats: () => call<CacheStats>('cache_stats'),
  clearCache: (kind: 'artwork' | 'metadata' | 'all') => call<CacheStats>('cache_clear', { kind }),
  /** Every picture that failed is fetched again in the next background round. */
  retryArtwork: () => call<CacheStats>('artwork_retry'),
  /** The interface could not draw this picture: the answer says why (and repairs a damaged file). */
  reportArtwork: (key: string) => call<ArtworkReport>('artwork_report', { key }),

  // --- discoveries
  discoveries: (state: string = 'pending') => call<DiscoveryDto[]>('discoveries_list', { state }),
  importDiscovery: (id: number) => call<ImportResult>('discovery_import', { id }),
  ignoreDiscovery: (id: number) => call<null>('discovery_ignore', { id }),
  importAllDiscoveries: () => call<BulkImportResult>('discovery_import_all'),
  ignored: () => call<IgnoredDiscoveryDto[]>('ignored_list'),
  restoreIgnored: (id: number) => call<null>('ignored_restore', { id }),
  resetIgnored: () => call<CountResult>('ignored_reset'),

  // --- playback (libmpv)
  playerStatus: () => call<PlayerStatus>('player_status'),
  /** Opens an episode (or a movie's file) and starts at the saved position unless `startAt` is given. */
  playerOpen: (episodeId: number, startAt?: number | null) =>
    call<PlayerSnapshot>('player_open', { episodeId, startAt: startAt ?? null }),
  playerCommand: (command: PlayerCommand) => call<PlayerSnapshot>('player_command', { command }),
  playerSnapshot: () => call<PlayerSnapshot>('player_snapshot'),
  playerStop: () => call<PlayerSnapshot>('player_stop'),
  /** The page says how its picture is arriving, or why it is not: the answer is in NOIR's log. */
  reportPicture: (report: PictureReport) => call<null>('player_picture_report', { ...report }),
  /** Pauses on the frame being shown and keeps a clean picture of it (no controls, no subtitles) until `playerCaptureFinish`. */
  playerCaptureFrame: () => call<FrameCapture>('player_capture_frame'),
  /** Saves the captured picture to `destination` (`null`: the person cancelled) and puts the film back as it was. */
  playerCaptureFinish: (token: string, destination: string | null) =>
    call<CaptureOutcome>('player_capture_finish', { token, destination }),
};

export type Api = typeof api;
