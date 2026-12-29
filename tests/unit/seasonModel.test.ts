import { describe, expect, it } from 'vitest';
import {
  bulkEligible,
  bulkLabel,
  bulkScope,
  bySeason,
  canMatchSeason,
  canRefreshSeason,
  chipCount,
  chipSummary,
  distinctSeasonTitle,
  episodesOfSeason,
  formatAirDate,
  genresFor,
  hasAired,
  hasOwnDetails,
  heroFacts,
  localToday,
  metaFor,
  provenance,
  seasonChips,
  seasonName,
  selectedSeason,
  sortEpisodes,
  statsOf,
  yearOf,
} from '@/pages/details/seasonModel';
import type { EpisodeDto, MediaDetails, SeasonDto } from '@/types/api';

const stats = (metadata: number | null, local: number, watched: number, watchedOffDisk = 0) => ({ metadata, local, watched, unwatched: local - watched, watchedOffDisk });

const season = (n: number, over: Partial<SeasonDto> = {}): SeasonDto => ({
  season: n,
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
  stats: stats(null, 0, 0),
  ...over,
});

const show = (over: Partial<MediaDetails> = {}): MediaDetails =>
  ({
    id: 1,
    category: 'series',
    title: 'Night Ferry',
    year: 2017,
    rating: 8.1,
    voteCount: 5000,
    poster: 'series-poster',
    backdrop: 'series-backdrop',
    description: 'The whole series.',
    genres: ['Drama'],
    provider: 'tmdb',
    metadataState: 'matched',
    stats: stats(24, 22, 18),
    seasons: [],
    ...over,
  }) as MediaDetails;

const ep = (id: number, seasonNo: number, number: number, over: Partial<EpisodeDto> = {}): EpisodeDto =>
  ({
    id,
    mediaId: 1,
    season: seasonNo,
    number,
    available: true,
    progress: { watched: false, percent: 0, positionSeconds: 0, durationSeconds: null, lastWatchedAt: null, playCount: 0 },
    ...over,
  }) as EpisodeDto;

describe('names and order', () => {
  it('names a season by its number and season 0 Specials', () => {
    expect(seasonName(1)).toBe('Season 1');
    expect(seasonName(12)).toBe('Season 12');
    expect(seasonName(0)).toBe('Specials');
  });

  it('puts the specials last', () => {
    const order = [{ season: 2 }, { season: 0 }, { season: 1 }, { season: 10 }].sort(bySeason).map((s) => s.season);
    expect(order).toEqual([1, 2, 10, 0]);
  });
});

describe('the selector', () => {
  it('lists the engine’s seasons and any season that only exists as files', () => {
    const chips = seasonChips([season(1, { stats: stats(12, 12, 10) }), season(2, { stats: stats(12, 0, 0) })], [ep(1, 1, 1), ep(90, 3, 1), ep(91, 3, 2, { progress: { watched: true } as EpisodeDto['progress'] })]);
    expect(chips.map((c) => c.season)).toEqual([1, 2, 3]);
    expect(chips[0]!.stats).toEqual(stats(12, 12, 10));
    expect(chips[2]!.label).toBe('Season 3');
    expect(chips[2]!.stats).toEqual({ metadata: null, local: 2, watched: 1, unwatched: 1, watchedOffDisk: 0 });
  });

  it('does not count an episode whose file is not on the disk as one that is', () => {
    expect(statsOf([ep(1, 1, 1), ep(2, 1, 2, { available: false })], 1)).toEqual({ metadata: null, local: 1, watched: 0, unwatched: 1, watchedOffDisk: 0 });
  });

  it('counts an episode that was watched without a file apart from the ones on the disk', () => {
    const seen = { watched: true } as EpisodeDto['progress'];
    const list = [ep(1, 1, 1, { progress: seen }), ep(2, 1, 2), ep(3, 1, 3, { available: false, progress: seen }), ep(4, 1, 4, { available: false }), ep(5, 2, 1, { available: false, progress: seen })];
    expect(statsOf(list, 1)).toEqual({ metadata: null, local: 2, watched: 1, unwatched: 1, watchedOffDisk: 1 });
    expect(statsOf(list, 2)).toEqual({ metadata: null, local: 0, watched: 0, unwatched: 0, watchedOffDisk: 1 });
  });

  it('marks which seasons have details of their own', () => {
    const chips = seasonChips([season(1, { poster: 'p' }), season(2)], []);
    expect(chips.map((c) => c.ownDetails)).toEqual([true, false]);
    expect(hasOwnDetails(season(1, { overview: '   ' }))).toBe(false);
    expect(hasOwnDetails(season(1, { rating: 0 }))).toBe(false);
    expect(hasOwnDetails(season(1, { airDate: '2020-01-01' }))).toBe(true);
  });

  it('takes the season from the address only when the title has it', () => {
    const chips = seasonChips([season(1), season(2)], []);
    expect(selectedSeason('2', chips)).toBe(2);
    expect(selectedSeason('1', chips)).toBe(1);
    expect(selectedSeason('3', chips)).toBeNull();
    expect(selectedSeason('abc', chips)).toBeNull();
    expect(selectedSeason('-1', chips)).toBeNull();
    expect(selectedSeason('2.5', chips)).toBeNull();
    expect(selectedSeason('', chips)).toBeNull();
    expect(selectedSeason(null, chips)).toBeNull();
  });

  it('writes the counts the way the chips and their tooltips need them', () => {
    expect(chipCount(stats(12, 12, 10))).toBe('10/12');
    expect(chipCount(stats(12, 0, 0))).toBe('none on disk');
    expect(chipSummary('Season 1', stats(12, 12, 10))).toBe('Season 1: 12 on your disk, 10 watched, 2 still to watch, 12 listed');
    expect(chipSummary('Season 3', stats(null, 4, 0))).toContain('episode count not listed');
  });

  it('says so on a chip when episodes were watched without a file', () => {
    expect(chipCount(stats(12, 5, 2, 3))).toBe('2/5 +3');
    expect(chipCount(stats(12, 0, 0, 4))).toBe('4 watched');
    expect(chipCount(stats(12, 0, 0, 0))).toBe('none on disk');
    expect(chipSummary('Season 2', stats(12, 5, 2, 3))).toBe('Season 2: 5 on your disk, 2 watched, 3 more watched without a file, 3 still to watch, 12 listed');
  });
});

describe('marking a season, or the whole series, watched', () => {
  const today = '2026-12-06';
  const seen = { watched: true } as EpisodeDto['progress'];

  it('words the button for the scope it is drawn for', () => {
    expect(bulkLabel({ season: 2, allWatched: false })).toBe('Mark whole season 2 watched');
    expect(bulkLabel({ season: 2, allWatched: true })).toBe('Mark whole season 2 unwatched');
    expect(bulkLabel({ season: 12, allWatched: false })).toBe('Mark whole season 12 watched');
    expect(bulkLabel({ season: null, allWatched: false })).toBe('Mark all watched');
    expect(bulkLabel({ season: null, allWatched: true })).toBe('Mark all unwatched');
    expect(bulkLabel({ season: 0, allWatched: false })).toBe('Mark all specials watched');
  });

  it('reads a date the way the engine does: no date, or a day that has come, has aired', () => {
    expect(hasAired(null, today)).toBe(true);
    expect(hasAired('', today)).toBe(true);
    expect(hasAired('  ', today)).toBe(true);
    expect(hasAired('2020-01-01', today)).toBe(true);
    expect(hasAired('2026-12-06', today)).toBe(true);
    expect(hasAired('2026-12-06T20:00:00Z', today)).toBe(true);
    expect(hasAired('2026-12-07', today)).toBe(false);
    expect(hasAired('2099-01-01', today)).toBe(false);
    expect(localToday(new Date(2026, 11, 6, 23, 59))).toBe('2026-12-06');
    expect(localToday(new Date(2026, 0, 5, 0, 0))).toBe('2026-01-05');
  });

  it('reaches an episode that has aired or has a file, whether or not it has a file', () => {
    expect(bulkEligible(ep(1, 1, 1, { available: false, airDate: '2020-01-01' }), today)).toBe(true);
    expect(bulkEligible(ep(1, 1, 1, { available: false, airDate: null }), today)).toBe(true);
    expect(bulkEligible(ep(1, 1, 1, { available: false, airDate: '2099-01-01' }), today)).toBe(false);
    expect(bulkEligible(ep(1, 1, 1, { available: true, airDate: '2099-01-01' }), today)).toBe(true);
  });

  it('counts only the season it is asked about', () => {
    const list = [
      ep(1, 1, 1, { progress: seen }),
      ep(2, 1, 2, { progress: seen }),
      ep(3, 2, 1, { available: false }),
      ep(4, 2, 2, { available: false, progress: seen }),
      ep(5, 3, 1),
    ];
    expect(bulkScope(list, 1, today)).toEqual({ season: 1, eligible: 2, marked: 2, allWatched: true, offered: true });
    expect(bulkScope(list, 2, today)).toEqual({ season: 2, eligible: 2, marked: 1, allWatched: false, offered: true });
    expect(bulkScope(list, 3, today)).toEqual({ season: 3, eligible: 1, marked: 0, allWatched: false, offered: true });
    expect(bulkScope(list, null, today)).toEqual({ season: null, eligible: 5, marked: 3, allWatched: false, offered: true });
    expect(bulkScope(list, 9, today).offered).toBe(false);
  });

  it('offers the way back once everything it would reach is marked, and leaves an unaired episode out of that', () => {
    const list = [ep(1, 2, 1, { progress: seen }), ep(2, 2, 2, { available: false, progress: seen }), ep(3, 2, 3, { available: false, airDate: '2099-01-01' })];
    // the third has not aired: it is not part of "all", so season 2 counts as fully watched
    expect(bulkScope(list, 2, today)).toEqual({ season: 2, eligible: 2, marked: 2, allWatched: true, offered: true });
    // only unaired episodes: nothing to mark, nothing to offer ...
    expect(bulkScope([ep(3, 2, 3, { available: false, airDate: '2099-01-01' })], 2, today).offered).toBe(false);
    // ... unless one of them was marked by hand: that can be taken back
    const byHand = bulkScope([ep(3, 2, 3, { available: false, airDate: '2099-01-01', progress: seen })], 2, today);
    expect(byHand).toMatchObject({ eligible: 0, allWatched: true, offered: true });
  });
});

describe('what the top of the page shows', () => {
  it('shows the series’ own values for the whole series, and calls none of them inherited', () => {
    const f = heroFacts(show(), null);
    expect(f.scope).toBe('series');
    expect(f.poster).toEqual({ value: 'series-poster', inherited: false });
    expect(f.description).toEqual({ value: 'The whole series.', inherited: false });
    expect(f.rating).toEqual({ value: 8.1, inherited: false });
    expect(f.voteCount).toEqual({ value: 5000, inherited: false });
    expect(f.kicker).toBeNull();
    expect(f.inheritedNames).toEqual([]);
  });

  it('shows every value a season has of its own and none of the series’', () => {
    const s = season(2, {
      title: 'The Frozen Court',
      overview: 'Winter falls.',
      airDate: '2019-04-12',
      rating: 8.7,
      voteCount: 321,
      poster: 's2-poster',
      backdrop: 's2-backdrop',
    });
    const f = heroFacts(show(), s);
    expect(f.scope).toBe('season');
    expect(f.season).toBe(2);
    expect(f.kicker).toBe('Season 2');
    expect(f.seasonTitle).toBe('The Frozen Court');
    expect(f.poster).toEqual({ value: 's2-poster', inherited: false });
    expect(f.backdrop).toEqual({ value: 's2-backdrop', inherited: false });
    expect(f.description).toEqual({ value: 'Winter falls.', inherited: false });
    expect(f.year).toEqual({ value: 2019, inherited: false });
    expect(f.rating).toEqual({ value: 8.7, inherited: false });
    expect(f.voteCount).toEqual({ value: 321, inherited: false });
    expect(f.airDate).toBe('2019-04-12');
    expect(f.inheritedNames).toEqual([]);
  });

  it('falls back to the series for what a season lacks, and says so', () => {
    const f = heroFacts(show(), season(2, { poster: 's2-poster' }));
    expect(f.poster.inherited).toBe(false);
    expect(f.backdrop).toEqual({ value: 'series-backdrop', inherited: true });
    expect(f.description).toEqual({ value: 'The whole series.', inherited: true });
    expect(f.year).toEqual({ value: 2017, inherited: true });
    expect(f.rating).toEqual({ value: 8.1, inherited: true });
    expect(f.inheritedNames).toEqual(['description', 'year', 'rating']);
  });

  it('never pairs a season’s score with the series’ votes, nor the series’ score with a season’s votes', () => {
    expect(heroFacts(show(), season(2, { rating: 9, voteCount: null })).voteCount).toEqual({ value: null, inherited: false });
    expect(heroFacts(show(), season(2, { rating: null, voteCount: 12 })).voteCount).toEqual({ value: 5000, inherited: true });
  });

  it('shows the series’ poster, never a broken picture, when a season has none', () => {
    const f = heroFacts(show(), season(3));
    expect(f.poster).toEqual({ value: 'series-poster', inherited: true });
    expect(f.inheritedNames).toContain('poster');
  });

  it('says nothing is inherited where the series has nothing to stand in either', () => {
    const f = heroFacts(show({ poster: null, backdrop: null, description: null, year: null, rating: null }), season(2));
    expect(f.poster).toEqual({ value: null, inherited: false });
    expect(f.description).toEqual({ value: null, inherited: false });
    expect(f.rating).toEqual({ value: null, inherited: false });
    expect(f.inheritedNames).toEqual([]);
  });

  it('treats a blank overview and a zero score as missing', () => {
    const f = heroFacts(show(), season(2, { overview: '  ', rating: 0 }));
    expect(f.description.inherited).toBe(true);
    expect(f.rating.inherited).toBe(true);
  });

  it('takes the year from the air date when the provider gave no year', () => {
    expect(heroFacts(show(), season(2, { airDate: '2021-10-01' })).year).toEqual({ value: 2021, inherited: false });
    expect(heroFacts(show(), season(2, { releaseYear: 2020, airDate: '2021-10-01' })).year.value).toBe(2020);
  });

  it('gives a season a name only when it says more than its number or the series title', () => {
    expect(distinctSeasonTitle(season(2, { title: 'Season 2' }), 'Night Ferry')).toBeNull();
    expect(distinctSeasonTitle(season(0, { title: 'Specials' }), 'Night Ferry')).toBeNull();
    expect(distinctSeasonTitle(season(2, { title: 'night ferry' }), 'Night Ferry')).toBeNull();
    expect(distinctSeasonTitle(season(2, { title: '  ' }), 'Night Ferry')).toBeNull();
    expect(distinctSeasonTitle(season(2, { title: 'The Frozen Court' }), 'Night Ferry')).toBe('The Frozen Court');
  });

  it('uses a season’s own genres when it has some', () => {
    const d = show();
    expect(genresFor(d, null)).toEqual(['Drama']);
    expect(genresFor(d, season(2))).toEqual(['Drama']);
    const s = season(2);
    s.extra.genres = ['Fantasy'];
    expect(genresFor(d, s)).toEqual(['Fantasy']);
  });
});

describe('dates', () => {
  it('reads the year out of whole and partial dates', () => {
    expect(yearOf('2019-04-12')).toBe(2019);
    expect(yearOf('2019-04')).toBe(2019);
    expect(yearOf('2019')).toBe(2019);
    expect(yearOf('April 2019')).toBeNull();
    expect(yearOf(null)).toBeNull();
  });

  it('writes a date as it is, with no time zone to move it a day', () => {
    expect(formatAirDate('2019-04-12')).toBe('12 Apr 2019');
    expect(formatAirDate('2019-01-01')).toBe('1 Jan 2019');
    expect(formatAirDate('2019-12-31')).toBe('31 Dec 2019');
    expect(formatAirDate('2019-04')).toBe('Apr 2019');
    expect(formatAirDate('2019')).toBe('2019');
    expect(formatAirDate('2019-13-01')).toBeNull();
    expect(formatAirDate('soon')).toBeNull();
    expect(formatAirDate(null)).toBeNull();
  });
});

describe('where a season’s details came from', () => {
  it('knows a TMDB season, a season found through sequels, a hand-made one and one with nothing', () => {
    expect(provenance(season(1, { provider: 'tmdb', externalId: '5501', metadataUpdatedAt: 7 }))).toEqual({ kind: 'provider', provider: 'TMDB', entry: '5501', updatedAt: 7 });
    expect(provenance(season(2, { provider: 'anilist', externalId: '9303', sourceType: 'sequel' })).kind).toBe('sequel');
    expect(provenance(season(2, { provider: 'anilist', externalId: '9303', sourceType: 'manual' })).kind).toBe('manual');
    expect(provenance(season(2))).toEqual({ kind: 'none', provider: null, entry: null, updatedAt: null });
  });
});

describe('what can be done to a season', () => {
  it('refreshes any season of a matched TMDB show', () => {
    expect(canRefreshSeason(show(), season(2))).toBe(true);
  });

  it('refreshes an AniList season only when it has an entry', () => {
    const anime = show({ category: 'anime', provider: 'anilist' });
    expect(canRefreshSeason(anime, season(2))).toBe(false);
    expect(canRefreshSeason(anime, season(2, { provider: 'anilist', externalId: '9303', sourceType: 'sequel' }))).toBe(true);
  });

  it('refreshes nothing of a title that is not matched yet, nor of a movie', () => {
    expect(canRefreshSeason(show({ metadataState: 'pending' }), season(2))).toBe(false);
    expect(canRefreshSeason(show({ metadataState: 'ambiguous' }), season(2))).toBe(false);
    expect(canRefreshSeason(show({ category: 'movie' }), season(1))).toBe(false);
    expect(canRefreshSeason(show({ metadataState: 'manual' }), season(2))).toBe(true);
  });

  it('lets only anime seasons be matched by hand', () => {
    expect(canMatchSeason(show({ category: 'anime' }))).toBe(true);
    expect(canMatchSeason(show({ category: 'series' }))).toBe(false);
    expect(canMatchSeason(show({ category: 'anime-movie' }))).toBe(false);
  });
});

describe('the episodes', () => {
  const all = [ep(5, 2, 1), ep(2, 1, 2), ep(1, 1, 1), ep(9, 0, 1), ep(3, 1, 10), ep(4, 2, 2)];

  it('orders them season by season, specials last, then by number', () => {
    expect(sortEpisodes(all).map((e) => e.id)).toEqual([1, 2, 3, 5, 4, 9]);
  });

  it('does not reorder what it was given', () => {
    const before = all.map((e) => e.id);
    sortEpisodes(all);
    expect(all.map((e) => e.id)).toEqual(before);
  });

  it('picks the episodes of one season', () => {
    expect(episodesOfSeason(all, 1).map((e) => e.id)).toEqual([1, 2, 3]);
    expect(episodesOfSeason(all, 2).map((e) => e.id)).toEqual([5, 4]);
    expect(episodesOfSeason(all, 0).map((e) => e.id)).toEqual([9]);
    expect(episodesOfSeason(all, 7)).toEqual([]);
  });
});

describe('the smaller facts of the header', () => {
  const d = show({ category: 'anime', provider: 'anilist', format: 'TV', status: 'Finished', seasonLabel: 'Spring 2019', runtimeMinutes: 24 } as Partial<MediaDetails>);

  it('is the series’ own for the whole series', () => {
    expect(metaFor(d, null)).toEqual({ format: 'TV', status: 'Finished', seasonLabel: 'Spring 2019', runtimeMinutes: 24 });
  });

  it('is a season’s own where it has them', () => {
    const s = season(2, { provider: 'anilist', externalId: '9402' });
    s.extra.format = 'TV Short';
    s.extra.status = 'Releasing';
    s.extra.seasonLabel = 'Fall 2020';
    s.extra.episodeDurationMinutes = 12;
    expect(metaFor(d, s)).toEqual({ format: 'TV Short', status: 'Releasing', seasonLabel: 'Fall 2020', runtimeMinutes: 12 });
  });

  it('never gives a later season the cour of the first one', () => {
    // an AniList season without a label of its own shows none; the series' "Spring 2019" would be wrong for it
    expect(metaFor(d, season(2, { provider: 'anilist', externalId: '9402' })).seasonLabel).toBeNull();
    // a season with no provider of its own has nothing to contradict the series
    expect(metaFor(d, season(2)).seasonLabel).toBe('Spring 2019');
  });

  it('falls back to the series for the rest', () => {
    expect(metaFor(d, season(2))).toEqual({ format: 'TV', status: 'Finished', seasonLabel: 'Spring 2019', runtimeMinutes: 24 });
  });
});
