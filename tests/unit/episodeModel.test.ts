import { describe, expect, it } from 'vitest';
import { describeNumbers, episodeRating, episodeRatingTitle, episodesWithoutDetails } from '@/pages/details/episodeModel';
import type { EpisodeDto } from '@/types/api';

const ep = (number: number, over: Partial<EpisodeDto> = {}): EpisodeDto =>
  ({
    id: number,
    mediaId: 1,
    season: 1,
    number,
    numberEnd: null,
    title: null,
    description: null,
    airDate: null,
    durationSeconds: null,
    still: null,
    metadataSource: null,
    available: true,
    fileCount: 1,
    fileName: `e${number}.mkv`,
    filePath: null,
    fileSize: null,
    missingFiles: 0,
    missingFileName: null,
    numbering: 'season',
    progress: { watched: false, percent: 0, positionSeconds: 0, lastWatchedAt: null },
    isNew: false,
    ...over,
  }) as EpisodeDto;

describe('episodesWithoutDetails', () => {
  it('finds the episodes on disk that the provider did not describe at all', () => {
    const list = [
      ep(1, { title: 'A', still: 'k1', metadataSource: 'anilist' }),
      ep(2, { title: 'B', still: null, metadataSource: 'anilist' }),
      ep(6),
      ep(7),
      ep(9, { fileCount: 0, available: false }),
      ep(8, { title: 'From TMDB', metadataSource: 'tmdb-fallback' }),
    ];
    expect(episodesWithoutDetails(list)).toEqual([6, 7]);
  });
  it('has nothing to say when everything is described', () => {
    expect(episodesWithoutDetails([ep(1, { title: 'A', metadataSource: 'tmdb' })])).toEqual([]);
    expect(episodesWithoutDetails([])).toEqual([]);
  });
});

describe('describeNumbers', () => {
  it('writes runs as ranges', () => {
    expect(describeNumbers([6, 7, 8, 9, 10])).toBe('6–10');
    expect(describeNumbers([2, 4, 5, 9])).toBe('2, 4, 5, 9'); // a pair is written out, a range needs three
    expect(describeNumbers([1, 2, 3, 7, 9, 10, 11, 12])).toBe('1–3, 7, 9–12');
    expect(describeNumbers([3])).toBe('3');
    expect(describeNumbers([10, 6, 6, 7])).toBe('6, 7, 10');
    expect(describeNumbers([])).toBe('');
  });
});

describe('episodeRating', () => {
  it('shows the episode’s own score with one decimal', () => {
    expect(episodeRating({ rating: 8.7 })).toBe('8.7');
    expect(episodeRating({ rating: 8 })).toBe('8.0');
    expect(episodeRating({ rating: 7.25 })).toBe('7.3');
    expect(episodeRating({ rating: 10 })).toBe('10.0');
  });

  it('shows nothing at all when there is no score', () => {
    expect(episodeRating({ rating: null })).toBeNull();
    expect(episodeRating({ rating: 0 })).toBeNull();
    expect(episodeRating({ rating: 0.04 })).toBeNull();
    expect(episodeRating({ rating: -1 })).toBeNull();
    expect(episodeRating({ rating: Number.NaN })).toBeNull();
    expect(episodeRating({ rating: Number.POSITIVE_INFINITY })).toBeNull();
    expect(episodeRating({ rating: 11 })).toBeNull();
    expect(episodeRating({ rating: undefined as unknown as null })).toBeNull();
    expect(episodeRating({ rating: '8.7' as unknown as number })).toBeNull();
  });

  it('says what the score is when pointed at, and only claims the source it knows', () => {
    expect(episodeRatingTitle({ rating: 8.7, voteCount: 1234, metadataSource: 'tmdb' })).toBe('Rated 8.7 out of 10 on TMDB, 1,234 votes');
    expect(episodeRatingTitle({ rating: 8.7, voteCount: 1, metadataSource: 'tmdb-fallback' })).toBe('Rated 8.7 out of 10 on TMDB, 1 vote');
    expect(episodeRatingTitle({ rating: 6, voteCount: null, metadataSource: 'anilist' })).toBe('Rated 6.0 out of 10');
    expect(episodeRatingTitle({ rating: null, voteCount: 50, metadataSource: 'tmdb' })).toBeUndefined();
  });
});
