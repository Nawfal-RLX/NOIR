// A show shaped like the one in the bug report: ten episode files on disk, an anime provider (AniList)
// that lists only the first five of them with a picture each, and a second provider (TMDB) that
// knows every episode. Everything is invented. `extraCatalog()` is for MOCK_CATALOG_EXTRA
// (scripts/mock-providers.mjs), `extraLibrary()` lists the folders to create next to the demo library.

export const SHOW = 'Lantern Harbor Stories';

/**
 * The pictures of the provider's episode list. The last two are the ones the test holds back. (The
 * demo library's other series use the same files at TMDB's address; `ANILIST` is what keeps those
 * out of it.)
 */
export const LISTED_STILLS = [
  'night-ferry-2017-still-1.png',
  'night-ferry-2017-still-2.png',
  'night-ferry-2017-still-3.png',
  'quiet-company-2021-still-1.png',
  'quiet-company-2021-still-2.png',
];
export const ANILIST = (file) => `anilist/${file}`;
export const HELD_BACK = LISTED_STILLS.slice(3).map(ANILIST);

/** TMDB's pictures for episodes six and later. */
const TMDB_STILLS = [
  'the-cartographers-2020-still-1.png',
  'the-cartographers-2020-still-2.png',
  'the-cartographers-2020-still-3.png',
  'night-ferry-1998-still-1.png',
  'night-ferry-1998-still-2.png',
  'night-ferry-1998-still-3.png',
  'quiet-company-2021-still-3.png',
];

const TOTAL = 12;
const ON_DISK = 10;
const tmdbName = (n) => `The Harbor, Chapter ${n}`;

export const TMDB_TITLES = Array.from({ length: TOTAL }, (_, i) => tmdbName(i + 1));

export function extraCatalog() {
  const streaming = LISTED_STILLS.map((thumbnail, i) => ({ title: `Episode ${i + 1} - The Lamp Is Lit, Part ${i + 1}`, thumbnail }));
  const tmdbEpisodes = Array.from({ length: TOTAL }, (_, i) => ({
    number: i + 1,
    name: tmdbName(i + 1),
    overview: `What happens in chapter ${i + 1} of the harbor.`,
    air_date: `2022-04-${String(i + 2).padStart(2, '0')}`,
    runtime: 24,
    // episodes six to twelve get one picture each; the first five (which AniList lists) are never used from here
    still: `/${TMDB_STILLS[(i + TMDB_STILLS.length - 5) % TMDB_STILLS.length]}`,
  }));
  return {
    anilist: [
      {
        id: 9911, format: 'TV', status: 'FINISHED',
        title: { romaji: 'Tomoshibi Minato Monogatari', english: SHOW, native: '灯の港の物語' },
        year: 2022, season: 'SPRING',
        description: 'A harbor town, a row of lamps, and the people who keep them lit.',
        episodes: TOTAL, duration: 24, score: 81, popularity: 41000,
        genres: ['Slice of Life', 'Drama'], studio: 'Lantern Works',
        cover: 'iron-garden-academy-2022-poster.png', banner: 'iron-garden-academy-2022-backdrop.png',
        streaming, library: true, tags: [{ name: 'Slice of Life', rank: 80 }],
      },
    ],
    tmdb: {
      movies: [],
      tv: [
        {
          id: 9971, name: SHOW, year: 2022, first_air_date: '2022-04-02', overview: 'The same harbor, as TMDB knows it.', tagline: '',
          genres: ['Animation', 'Drama'], rating: 8.1, votes: 400, popularity: 35, status: 'Ended', runtime: 24,
          poster: '/lowlight-2024-poster.png', backdrop: '/iron-garden-academy-2022-backdrop.png', library: true,
          seasons: [{ number: 1, name: 'Season 1', overview: 'All of it.', air_date: '2022-04-02', poster: '/lowlight-2024-poster.png', episodes: tmdbEpisodes }],
        },
      ],
    },
  };
}

/** Folders (relative to the media folder) and the files in them. */
export function extraLibrary() {
  return [
    {
      folder: `${SHOW},anime`,
      files: Array.from({ length: ON_DISK }, (_, i) => `[SubGroup] ${SHOW} - ${String(i + 1).padStart(2, '0')} [1080p].mkv`),
    },
  ];
}
