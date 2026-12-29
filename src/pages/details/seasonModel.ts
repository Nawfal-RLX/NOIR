/**
 * What the title page shows for the whole series and for one season of it.
 *
 * Pure, so that the rules can be tested without a screen. A season record only ever holds the season's
 * *own* values (`null` where the provider has nothing for that season); this file decides what the page
 * shows in their place, and says whether a value is the season's own or the series' one standing in for
 * it, so the page can tell the person. Nothing here asks a provider for anything: choosing a season is
 * a read of what is already stored, which is why it is instant, works offline and never touches playback.
 */
import type { EpisodeDto, EpisodeStats, MediaDetails, SeasonDto } from '@/types/api';

/** A value to show and whether it is the series' one standing in for the season's (never true for the whole series). */
export interface Picked<T> {
  value: T;
  inherited: boolean;
}

const own = <T>(value: T): Picked<T> => ({ value, inherited: false });
/** The series' value stands in. Nothing is said to be inherited when there is nothing to show. */
const stand = <T>(value: T | null): Picked<T | null> => ({ value, inherited: value != null && value !== '' });

const present = (s: string | null | undefined): s is string => s != null && s.trim() !== '';
const positive = (n: number | null | undefined): number | null => (n != null && Number.isFinite(n) && n > 0 ? n : null);

/** `Season 2`, or `Specials` for season 0. */
export function seasonName(season: number): string {
  return season === 0 ? 'Specials' : `Season ${season}`;
}

/** Seasons in order, with the specials (season 0) last. */
export const bySeason = (a: { season: number }, b: { season: number }): number =>
  a.season === 0 ? (b.season === 0 ? 0 : 1) : b.season === 0 ? -1 : a.season - b.season;

/** The provider has something of its own to say about this season: a picture, a text, a date or a score. */
export function hasOwnDetails(s: SeasonDto): boolean {
  return Boolean(s.poster || s.backdrop || present(s.overview) || s.airDate || s.releaseYear != null || positive(s.rating) != null);
}

// ---- the selector -----------------------------------------------------------------------------------

export interface SeasonChip {
  season: number;
  label: string;
  stats: EpisodeStats;
  /** The provider has details of this season's own (see `hasOwnDetails`). */
  ownDetails: boolean;
}

/** Counts of the episodes of a season the engine sent no counts for. */
export function statsOf(episodes: readonly EpisodeDto[], season: number): EpisodeStats {
  let local = 0;
  let watched = 0;
  let off = 0;
  for (const e of episodes) {
    if (e.season !== season) continue;
    if (e.available) {
      local += 1;
      if (e.progress.watched) watched += 1;
    } else if (e.progress.watched) {
      off += 1;
    }
  }
  return { metadata: null, local, watched, unwatched: local - watched, watchedOffDisk: off };
}

/** The seasons to offer: the ones the engine lists, plus any season that only exists as files on the disk. */
export function seasonChips(seasons: readonly SeasonDto[], episodes: readonly EpisodeDto[]): SeasonChip[] {
  const chips = new Map<number, SeasonChip>();
  for (const s of seasons) {
    chips.set(s.season, { season: s.season, label: seasonName(s.season), stats: s.stats, ownDetails: hasOwnDetails(s) });
  }
  for (const e of episodes) {
    if (!chips.has(e.season)) {
      chips.set(e.season, { season: e.season, label: seasonName(e.season), stats: statsOf(episodes, e.season), ownDetails: false });
    }
  }
  return [...chips.values()].sort(bySeason);
}

/**
 * The season the address names (`?season=2`), when the title has it. Anything else, a season the
 * title does not have or a value that is no number, is the whole series.
 */
export function selectedSeason(raw: string | null, chips: readonly SeasonChip[]): number | null {
  if (raw == null || !/^\d{1,3}$/.test(raw)) return null;
  const n = Number(raw);
  return chips.some((c) => c.season === n) ? n : null;
}

/**
 * The short count on a chip: `10/12` (watched of those on the disk), `10/12 +3` when three more were watched
 * without having a file here, or what is missing.
 */
export function chipCount(stats: EpisodeStats): string {
  const off = stats.watchedOffDisk ?? 0;
  if (stats.local === 0) return off > 0 ? `${off} watched` : 'none on disk';
  return off > 0 ? `${stats.watched}/${stats.local} +${off}` : `${stats.watched}/${stats.local}`;
}

/** Whole-sentence version of a chip's counts, for its tooltip and its accessible name. */
export function chipSummary(label: string, stats: EpisodeStats): string {
  const listed = stats.metadata == null ? 'episode count not listed' : `${stats.metadata} listed`;
  const off = stats.watchedOffDisk ?? 0;
  const seen = off > 0 ? `${stats.watched} watched, ${off} more watched without a file` : `${stats.watched} watched`;
  return `${label}: ${stats.local} on your disk, ${seen}, ${stats.unwatched} still to watch, ${listed}`;
}

// ---- marking a whole season (or the whole series) watched ------------------------------------------

/** `YYYY-MM-DD` of today, here: the day an air date is compared with. */
export function localToday(now: Date = new Date()): string {
  const two = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

/** An episode the provider dates in the future has not aired; one without a date is taken to have. (The engine decides the same way.) */
export function hasAired(airDate: string | null | undefined, today: string): boolean {
  const day = (airDate ?? '').trim().slice(0, 10);
  return day === '' || day <= today;
}

/** Whether marking everything watched reaches an episode: it has aired, or its file is on the disk. */
export function bulkEligible(e: EpisodeDto, today: string): boolean {
  return e.available || hasAired(e.airDate, today);
}

/** What a "mark watched" button of a season (or of the whole series) would do. */
export interface BulkScope {
  /** The season, or `null` for the whole series. */
  season: number | null;
  /** The episodes marking would reach. */
  eligible: number;
  /** ... of those, the ones that are marked already. */
  marked: number;
  /** Whatever marking would reach is marked: the button then takes the mark away again. */
  allWatched: boolean;
  /** There is something to offer: an episode to mark, or a mark to take away. */
  offered: boolean;
}

export function bulkScope(episodes: readonly EpisodeDto[], season: number | null, today: string = localToday()): BulkScope {
  let eligible = 0;
  let marked = 0;
  let anyMarked = 0;
  for (const e of episodes) {
    if (season != null && e.season !== season) continue;
    if (e.progress.watched) anyMarked += 1;
    if (!bulkEligible(e, today)) continue;
    eligible += 1;
    if (e.progress.watched) marked += 1;
  }
  const allWatched = eligible > 0 ? marked === eligible : anyMarked > 0;
  return { season, eligible, marked, allWatched, offered: eligible > 0 || anyMarked > 0 };
}

/** The words on the button: `Mark whole season 2 watched`, and `... unwatched` once it is all watched. */
export function bulkLabel(scope: Pick<BulkScope, 'season' | 'allWatched'>): string {
  const word = scope.allWatched ? 'unwatched' : 'watched';
  if (scope.season == null) return `Mark all ${word}`;
  if (scope.season === 0) return `Mark all specials ${word}`;
  return `Mark whole season ${scope.season} ${word}`;
}

// ---- what the top of the page shows -----------------------------------------------------------------

export interface HeroFacts {
  /** `series`: the whole title; `season`: one season of it. */
  scope: 'series' | 'season';
  season: number | null;
  poster: Picked<string | null>;
  backdrop: Picked<string | null>;
  description: Picked<string | null>;
  year: Picked<number | null>;
  rating: Picked<number | null>;
  voteCount: Picked<number | null>;
  /** The season's air date as the provider wrote it; only ever the season's own, there is no such thing for the series. */
  airDate: string | null;
  /** `Season 2`; null for the whole series. */
  kicker: string | null;
  /** The season's own name when it says more than the number ("The Frozen Court"). */
  seasonTitle: string | null;
  /** What the page shows that is the series': `poster`, `description`, `year`, `rating`. (The backdrop is scenery and not listed.) */
  inheritedNames: string[];
}

/** The season's name when it says more than "Season 2" and is not just the series' own title. */
export function distinctSeasonTitle(season: SeasonDto, seriesTitle: string): string | null {
  const t = season.title?.trim();
  if (!t) return null;
  const n = t.toLowerCase();
  if (n === seasonName(season.season).toLowerCase() || n === seriesTitle.trim().toLowerCase()) return null;
  return t;
}

/** The year in an ISO-ish date (`2019-04-12`, `2019-04`, `2019`). */
export function yearOf(date: string | null | undefined): number | null {
  const m = /^(\d{4})(?:-\d{2}){0,2}$/.exec(date?.trim() ?? '');
  return m ? Number(m[1]) : null;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** `2019-04-12` -> `12 Apr 2019`; a date the provider gave only in part stays as partial (`Apr 2019`, `2019`). No time zone is applied: a date is a date. */
export function formatAirDate(date: string | null | undefined): string | null {
  const m = /^(\d{4})(?:-(\d{2}))?(?:-(\d{2}))?$/.exec(date?.trim() ?? '');
  if (!m) return null;
  const month = m[2] ? Number(m[2]) : 0;
  if (month < 1 || month > 12) return m[2] ? null : m[1]!;
  const day = m[3] ? Number(m[3]) : 0;
  return day > 0 ? `${day} ${MONTHS[month - 1]} ${m[1]}` : `${MONTHS[month - 1]} ${m[1]}`;
}

export function heroFacts(d: MediaDetails, season: SeasonDto | null): HeroFacts {
  if (!season) {
    return {
      scope: 'series',
      season: null,
      poster: own(d.poster),
      backdrop: own(d.backdrop),
      description: own(d.description),
      year: own(d.year),
      rating: own(positive(d.rating)),
      voteCount: own(positive(d.voteCount)),
      airDate: null,
      kicker: null,
      seasonTitle: null,
      inheritedNames: [],
    };
  }
  const poster = season.poster ? own<string | null>(season.poster) : stand(d.poster);
  const backdrop = season.backdrop ? own<string | null>(season.backdrop) : stand(d.backdrop);
  const description = present(season.overview) ? own<string | null>(season.overview) : stand(present(d.description) ? d.description : null);
  const ownYear = season.releaseYear ?? yearOf(season.airDate);
  const year = ownYear != null ? own<number | null>(ownYear) : stand(d.year);
  const ownRating = positive(season.rating);
  const rating = ownRating != null ? own<number | null>(ownRating) : stand(positive(d.rating));
  // a score is shown with the votes behind *it*: the series' vote count never sits beside a season's score
  const voteCount = ownRating != null ? own(positive(season.voteCount)) : stand(positive(d.voteCount));
  const inheritedNames = [
    poster.inherited ? 'poster' : null,
    description.inherited ? 'description' : null,
    year.inherited ? 'year' : null,
    rating.inherited ? 'rating' : null,
  ].filter((x): x is string => x != null);
  return {
    scope: 'season',
    season: season.season,
    poster,
    backdrop,
    description,
    year,
    rating,
    voteCount,
    airDate: season.airDate,
    kicker: seasonName(season.season),
    seasonTitle: distinctSeasonTitle(season, d.title),
    inheritedNames,
  };
}

/** The genres of a season when it has some of its own, the series' otherwise. */
export function genresFor(d: MediaDetails, season: SeasonDto | null): string[] {
  return season && season.extra.genres.length > 0 ? season.extra.genres : d.genres;
}

/** The smaller facts of the header (format, status, the cour, the length of an episode): a season's own where it has them. */
export interface SeasonMeta {
  format: string | null;
  status: string | null;
  seasonLabel: string | null;
  runtimeMinutes: number | null;
}

export function metaFor(d: MediaDetails, season: SeasonDto | null): SeasonMeta {
  if (!season) return { format: d.format, status: d.status, seasonLabel: d.seasonLabel, runtimeMinutes: d.runtimeMinutes };
  const x = season.extra;
  return {
    format: present(x.format) ? x.format : d.format,
    status: present(x.status) ? x.status : d.status,
    // the cour of the series ("Spring 2019") is not the cour of its second season: no label is better than that one
    seasonLabel: present(x.seasonLabel) ? x.seasonLabel : season.provider === 'anilist' ? null : d.seasonLabel,
    runtimeMinutes: positive(x.episodeDurationMinutes) ?? d.runtimeMinutes,
  };
}

// ---- where a season's details came from -------------------------------------------------------------

export interface Provenance {
  /** `none`: the provider has nothing separate for this season, so the page shows the series' details. */
  kind: 'none' | 'provider' | 'sequel' | 'manual';
  provider: 'TMDB' | 'AniList' | null;
  /** The provider's id of the season (TMDB) or of the entry that is the season (AniList). */
  entry: string | null;
  updatedAt: number | null;
}

export function provenance(s: SeasonDto): Provenance {
  const provider = s.provider === 'tmdb' ? 'TMDB' : s.provider === 'anilist' ? 'AniList' : null;
  if (!provider) return { kind: 'none', provider: null, entry: null, updatedAt: null };
  return {
    kind: s.sourceType === 'manual' ? 'manual' : s.sourceType === 'sequel' ? 'sequel' : 'provider',
    provider,
    entry: s.externalId,
    updatedAt: s.metadataUpdatedAt,
  };
}

/** A season can be asked about again when its provider is known: every season of a TMDB show, an AniList season with an entry. */
export function canRefreshSeason(d: MediaDetails, s: SeasonDto): boolean {
  if (d.category !== 'series' && d.category !== 'anime') return false;
  if (d.metadataState !== 'matched' && d.metadataState !== 'manual') return false;
  if (d.provider === 'tmdb') return true;
  return s.provider === 'anilist' && s.externalId != null;
}

/** Only anime seasons can be tied to an AniList entry by hand (each cour is an entry of its own there). */
export const canMatchSeason = (d: MediaDetails): boolean => d.category === 'anime';

// ---- the episodes -----------------------------------------------------------------------------------

/** Episodes in the order the person reads them: season by season (specials last), then by number. */
export function sortEpisodes(episodes: readonly EpisodeDto[]): EpisodeDto[] {
  return [...episodes].sort((a, b) => bySeason(a, b) || a.number - b.number || a.id - b.id);
}

/** The episodes of one season, in order. */
export function episodesOfSeason(episodes: readonly EpisodeDto[], season: number): EpisodeDto[] {
  return sortEpisodes(episodes.filter((e) => e.season === season));
}

/** The record of a season for the page: the engine's, or an empty one for a season that only exists as files on the disk. */
export function seasonRecord(d: MediaDetails, chip: SeasonChip): SeasonDto {
  return (
    d.seasons.find((s) => s.season === chip.season) ?? {
      season: chip.season,
      title: null,
      originalTitle: null,
      overview: null,
      airDate: null,
      releaseYear: null,
      rating: null,
      voteCount: null,
      poster: null,
      backdrop: null,
      provider: null,
      externalId: null,
      sourceType: 'provider',
      metadataUpdatedAt: null,
      extra: { titleEnglish: null, titleRomaji: null, titleNative: null, format: null, status: null, seasonLabel: null, episodeDurationMinutes: null, genres: [], tags: [], studios: [] },
      stats: chip.stats,
    }
  );
}
