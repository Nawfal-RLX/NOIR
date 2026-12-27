/** Small pure helpers for the episode list of a title. */
import type { EpisodeDto } from '@/types/api';

/**
 * The numbers of the episodes that are on the disk and that the provider says nothing about: no
 * title and no picture. (AniList lists only what the streaming sites list, so these are common.)
 */
export function episodesWithoutDetails(episodes: readonly EpisodeDto[]): number[] {
  return episodes
    .filter((e) => e.fileCount > 0 && e.metadataSource == null && !e.title?.trim() && !e.still)
    .map((e) => e.number)
    .sort((a, b) => a - b);
}

/** Runs of three or more become ranges: `[6, 7, 8, 9, 10]` -> `6–10`, `[2, 4, 5, 9]` -> `2, 4, 5, 9`. */
export function describeNumbers(numbers: readonly number[]): string {
  const sorted = [...new Set(numbers)].sort((a, b) => a - b);
  const parts: string[] = [];
  for (let i = 0; i < sorted.length; ) {
    let j = i;
    while (j + 1 < sorted.length && sorted[j + 1] === sorted[j] + 1) j += 1;
    parts.push(j > i ? `${sorted[i]}${j > i + 1 ? '–' : ', '}${sorted[j]}` : String(sorted[i]));
    i = j + 1;
  }
  return parts.join(', ');
}

/** What `episodesWithoutDetails` finds, season by season (episode numbers start again in every season). */
export interface GapGroup {
  season: number;
  numbers: number[];
}

export function gapGroups(episodes: readonly EpisodeDto[]): GapGroup[] {
  const by = new Map<number, number[]>();
  for (const e of episodes) {
    if (e.fileCount > 0 && e.metadataSource == null && !e.title?.trim() && !e.still) by.set(e.season, [...(by.get(e.season) ?? []), e.number]);
  }
  return [...by.entries()]
    .sort(([a], [b]) => (a === 0 ? 1 : b === 0 ? -1 : a - b))
    .map(([season, numbers]) => ({ season, numbers: numbers.sort((x, y) => x - y) }));
}

export const gapCount = (groups: readonly GapGroup[]): number => groups.reduce((n, g) => n + g.numbers.length, 0);

/**
 * The gaps in words: `episodes 6–10` for one season in view, `episode 3 of Season 1 and episodes 4, 9 of
 * Season 2` when several seasons are (a bare number would not say which season it is of).
 */
export function describeGaps(groups: readonly GapGroup[], nameOf: (season: number) => string, named: boolean): string {
  const noun = (n: number) => (n === 1 ? 'episode' : 'episodes');
  if (!named) {
    const all = groups.flatMap((g) => g.numbers);
    return all.length === 0 ? '' : `${noun(all.length)} ${describeNumbers(all)}`;
  }
  const parts = groups.map((g) => `${noun(g.numbers.length)} ${describeNumbers(g.numbers)} of ${nameOf(g.season)}`);
  return parts.length <= 1 ? (parts[0] ?? '') : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`;
}

/**
 * The score to show beside an episode, or nothing. It is the episode's own (`ep.rating`, what the provider
 * gives that episode), never the series' or a season's. No score, a zero (the provider's "nobody voted") or a
 * number that is not on the 0-10 scale is no score at all, and then nothing is drawn: not a zero, not a dash.
 */
export function episodeRating(ep: Pick<EpisodeDto, 'rating'>): string | null {
  const r = ep.rating;
  if (typeof r !== 'number' || !Number.isFinite(r) || r <= 0 || r > 10) return null;
  const text = r.toFixed(1);
  return Number(text) > 0 ? text : null;
}

/** What the score says when pointed at: the scale, and how many votes are behind it when that is known. */
export function episodeRatingTitle(ep: Pick<EpisodeDto, 'rating' | 'voteCount' | 'metadataSource'>): string | undefined {
  const text = episodeRating(ep);
  if (text == null) return undefined;
  const votes = typeof ep.voteCount === 'number' && ep.voteCount > 0 ? `, ${ep.voteCount.toLocaleString('en-US')} ${ep.voteCount === 1 ? 'vote' : 'votes'}` : '';
  const source = ep.metadataSource === 'tmdb' || ep.metadataSource === 'tmdb-fallback' ? ' on TMDB' : '';
  return `Rated ${text} out of 10${source}${votes}`;
}
