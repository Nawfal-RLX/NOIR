// Titles for the season tests (tests/e2e/seasons.test.mjs). Everything here is invented. `extraCatalog()`
// is for MOCK_CATALOG_EXTRA (scripts/mock-providers.mjs); `extraLibrary()` lists the folders to create
// in the media folder; the pictures are made by generate_seasons.py.
//
// Three shapes of title, each the way a provider really presents it:
//
//   TIDEWATER SIGNALS   a TMDB series whose seasons have details of their own: a poster, an overview, an air
//                       date and a score each, except the third season, which is only announced (a name and
//                       a list of episodes called "Episode N", nothing else, as TMDB lists such a season).
//   MOONLIT ORCHARD     an anime whose seasons are entries of their own on AniList, joined by SEQUEL links,
//                       among links that are not seasons: an OVA (side story), a film and a spin-off.
//   PAPER LANTERN CLUB  an anime of two seasons on the disk whose provider knows only the first: AniList has
//                       an entry for the second season but nothing links the two.

// ---- Tidewater Signals (TMDB) ----------------------------------------------------------------------

export const TIDEWATER = {
  id: 9501,
  name: 'Tidewater Signals',
  year: 2018,
  overview: 'Keepers of a northern signal station answer calls that come from ships nobody has seen.',
  tagline: 'Somebody is always listening.',
  rating: 7.9,
  votes: 3400,
  poster: 'tidewater-signals-2018-poster.png',
  backdrop: 'tidewater-signals-2018-backdrop.png',
  seasons: {
    1: {
      name: 'Season 1',
      overview: 'The first winter at the station: a radio that should be silent starts to count backwards.',
      airDate: '2018-02-03',
      rating: 7.4,
      poster: 'tidewater-signals-s1-poster.png',
      listed: 6,
      onDisk: 4,
    },
    2: {
      name: 'The Long Winter',
      overview: 'The harbor freezes shut, and the keepers must ration more than oil.',
      airDate: '2020-11-14',
      rating: 8.6,
      poster: 'tidewater-signals-s2-poster.png',
      listed: 5,
      onDisk: 3,
    },
    // announced, not yet aired: no poster, no overview, no date, no score
    3: { name: 'Season 3', overview: '', airDate: null, rating: 0, poster: null, listed: 4, onDisk: 1 },
  },
};
/** Episodes listed over all seasons, and the files on the disk over all seasons. */
export const TIDEWATER_LISTED = Object.values(TIDEWATER.seasons).reduce((n, s) => n + s.listed, 0);
export const TIDEWATER_ON_DISK = Object.values(TIDEWATER.seasons).reduce((n, s) => n + s.onDisk, 0);

/**
 * The score TMDB gives each episode itself, `[vote_average, vote_count]`, by season and then by episode number
 * (the first entry is episode 1). `null` is an episode nobody has rated: TMDB lists it with 0 and 0. The
 * season's own score (above) and the series' are different numbers, and never stand in for these.
 */
export const TIDEWATER_EPISODE_SCORES = {
  1: [[8.7, 412], [7.9, 230], null, [9.1, 880], [6.4, 95], null],
  2: [[8.2, 150], null, [7.0, 64], [9.4, 1200], null],
  3: [],
};

const tidewaterEpisodes = (season, spec) =>
  Array.from({ length: spec.listed }, (_, i) => {
    const n = i + 1;
    const announced = spec.airDate == null;
    const score = TIDEWATER_EPISODE_SCORES[season]?.[i] ?? null;
    return {
      number: n,
      name: announced ? `Episode ${n}` : `${season === 1 ? "Keeper's Log" : 'Ice Watch'} ${n}`,
      overview: announced ? '' : `What the station heard in episode ${n} of season ${season}.`,
      air_date: announced ? null : `${spec.airDate.slice(0, 8)}${String(1 + i * 4).padStart(2, '0')}`,
      runtime: 45,
      still: null,
      ...(score ? { rating: score[0], votes: score[1] } : {}),
    };
  });

// ---- Moonlit Orchard (AniList; the seasons are linked entries) -------------------------------------

const entry = (id, over) => ({
  id,
  format: 'TV',
  status: 'FINISHED',
  duration: 24,
  popularity: 20000,
  genres: ['Fantasy', 'Drama'],
  studio: 'Studio Hanamaru',
  streaming: [],
  library: true,
  tags: [{ name: 'Fantasy', rank: 70 }],
  ...over,
});

export const ORCHARD = {
  1: {
    id: 9401,
    title: { romaji: 'Tsukiakari no Kajuen', english: 'Moonlit Orchard', native: '月明かりの果樹園' },
    year: 2019,
    startDate: { year: 2019, month: 4, day: 6 },
    season: 'SPRING',
    score: 80,
    episodes: 12,
    description: 'A night-shift gardener learns that the trees of an old orchard only fruit for those who stay awake.',
    cover: 'moonlit-orchard-s1-poster.png',
    banner: 'moonlit-orchard-s1-backdrop.png',
    onDisk: 3,
  },
  2: {
    id: 9402,
    title: { romaji: 'Tsukiakari no Kajuen 2nd Season', english: 'Moonlit Orchard 2nd Season', native: '月明かりの果樹園 第2期' },
    year: 2020,
    startDate: { year: 2020, month: 10, day: 4 },
    season: 'FALL',
    score: 86,
    episodes: 12,
    description: 'The orchard moves to a new valley, and so does everything that had been sleeping under it.',
    cover: 'moonlit-orchard-s2-poster.png',
    banner: 'moonlit-orchard-s2-backdrop.png',
    onDisk: 2,
  },
  3: {
    id: 9403,
    title: { romaji: 'Tsukiakari no Kajuen: Saishuu Shuukaku', english: 'Moonlit Orchard: Final Harvest', native: '月明かりの果樹園 最終収穫' },
    year: 2022,
    startDate: { year: 2022, month: 1, day: 9 },
    season: 'WINTER',
    score: 78,
    episodes: 13,
    description: 'One last harvest, and the question of who the orchard has really been feeding.',
    cover: 'moonlit-orchard-s3-poster.png',
    banner: 'moonlit-orchard-s3-backdrop.png',
    onDisk: 1,
  },
};
/** Links that are not seasons: an OVA, a film, a spin-off. They are in the provider's data and never in the seasons. */
export const ORCHARD_OTHERS = {
  ova: { id: 9410, format: 'OVA', title: { romaji: 'Tsukiakari no Kajuen: Picnic', english: 'Moonlit Orchard: Picnic Special', native: 'ピクニック' }, year: 2019 },
  film: { id: 9411, format: 'MOVIE', title: { romaji: 'Tsukiakari no Kajuen Gekijouban', english: 'Moonlit Orchard the Movie: Night Bloom', native: '劇場版 夜咲き' }, year: 2023 },
  spinOff: { id: 9412, format: 'TV', title: { romaji: 'Kajuen no Chiisana Akari', english: 'Moonlit Orchard: Little Lanterns', native: '小さな灯り' }, year: 2021 },
};
export const ORCHARD_FILM_FOLDER = 'Moonlit Orchard the Movie Night Bloom (2023),anime-movie';

// ---- Paper Lantern Club (AniList; the second season is not linked) ---------------------------------

export const CLUB = {
  1: {
    id: 9421,
    title: { romaji: 'Kamitourou-bu', english: 'Paper Lantern Club', native: '紙灯籠部' },
    year: 2021,
    startDate: { year: 2021, month: 7, day: 3 },
    season: 'SUMMER',
    score: 75,
    episodes: 12,
    description: 'Four students keep a failing club alive by making lanterns that nobody asked for.',
    cover: 'paper-lantern-club-s1-poster.png',
    banner: 'paper-lantern-club-s1-backdrop.png',
  },
  // an entry for the second season exists, but nothing on AniList says it follows the first
  2: {
    id: 9422,
    title: { romaji: 'Kamitourou-bu 2nd Season', english: 'Paper Lantern Club 2nd Season', native: '紙灯籠部 第2期' },
    year: 2022,
    startDate: { year: 2022, month: 7, day: 2 },
    season: 'SUMMER',
    score: 79,
    episodes: 12,
    description: 'A new school year, a rival club, and a festival that will decide whose lanterns hang.',
    cover: 'paper-lantern-club-s2-poster.png',
    banner: 'paper-lantern-club-s2-backdrop.png',
  },
};

export function extraCatalog() {
  const seasons = Object.entries(TIDEWATER.seasons).map(([number, spec]) => ({
    number: Number(number),
    name: spec.name,
    overview: spec.overview,
    air_date: spec.airDate,
    rating: spec.rating,
    poster: spec.poster ? `/${spec.poster}` : null,
    episodes: tidewaterEpisodes(Number(number), spec),
  }));

  const link = (type, other) => ({ type, id: other.id });
  const orchard = [
    entry(ORCHARD[1].id, {
      ...ORCHARD[1],
      relations: [
        { type: 'ADAPTATION', id: 9499, mediaType: 'MANGA', format: 'MANGA', title: { romaji: 'Tsuki no Kajuen' } },
        link('SEQUEL', ORCHARD[2]),
        link('SIDE_STORY', ORCHARD_OTHERS.ova),
        link('SPIN_OFF', ORCHARD_OTHERS.spinOff),
      ],
    }),
    entry(ORCHARD[2].id, {
      ...ORCHARD[2],
      relations: [link('PREQUEL', ORCHARD[1]), link('SEQUEL', ORCHARD[3]), link('SEQUEL', ORCHARD_OTHERS.film)],
    }),
    entry(ORCHARD[3].id, { ...ORCHARD[3], status: 'FINISHED', relations: [link('PREQUEL', ORCHARD[2])] }),
    entry(ORCHARD_OTHERS.ova.id, {
      ...ORCHARD_OTHERS.ova,
      season: 'SUMMER', score: 72, episodes: 1, duration: 22, description: 'A picnic that goes on a little too long.',
      cover: 'moonlit-orchard-picnic-poster.png', banner: null, relations: [link('PARENT', ORCHARD[1])],
    }),
    entry(ORCHARD_OTHERS.film.id, {
      ...ORCHARD_OTHERS.film,
      season: 'AUTUMN', score: 84, episodes: 1, duration: 104, description: 'The night the orchard blooms out of season.',
      cover: 'moonlit-orchard-night-bloom-poster.png', banner: 'moonlit-orchard-night-bloom-backdrop.png', relations: [link('PREQUEL', ORCHARD[2])],
    }),
    entry(ORCHARD_OTHERS.spinOff.id, {
      ...ORCHARD_OTHERS.spinOff,
      season: 'FALL', score: 70, episodes: 12, duration: 12, description: 'The lanterns of the orchard, and what they say to each other.',
      cover: 'moonlit-orchard-little-lanterns-poster.png', banner: null, relations: [link('PARENT', ORCHARD[1])],
    }),
  ];

  const club = [
    entry(CLUB[1].id, { ...CLUB[1], relations: [] }),
    entry(CLUB[2].id, { ...CLUB[2], relations: [] }),
  ];

  return {
    anilist: [...orchard, ...club],
    tmdb: {
      movies: [],
      tv: [
        {
          id: TIDEWATER.id,
          name: TIDEWATER.name,
          year: TIDEWATER.year,
          first_air_date: '2018-02-03',
          overview: TIDEWATER.overview,
          tagline: TIDEWATER.tagline,
          genres: ['Drama', 'Mystery'],
          rating: TIDEWATER.rating,
          votes: TIDEWATER.votes,
          popularity: 44,
          status: 'Returning Series',
          runtime: 45,
          poster: `/${TIDEWATER.poster}`,
          backdrop: `/${TIDEWATER.backdrop}`,
          library: true,
          seasons,
        },
      ],
    },
  };
}

const pad = (n) => String(n).padStart(2, '0');

/** Folders (relative to the media folder) and the files in them. */
export function extraLibrary() {
  const tide = [];
  for (const [season, spec] of Object.entries(TIDEWATER.seasons)) {
    for (let e = 1; e <= spec.onDisk; e += 1) tide.push(`Season ${season}/Tidewater Signals S${pad(season)}E${pad(e)}.mkv`);
  }
  const orchard = [
    ...Array.from({ length: ORCHARD[1].onDisk }, (_, i) => `Season 1/Moonlit Orchard S01E${pad(i + 1)}.mkv`),
    // the second season lives in a folder called S2, the way releases are often packed
    ...Array.from({ length: ORCHARD[2].onDisk }, (_, i) => `S2/Moonlit Orchard S02E${pad(i + 1)}.mkv`),
    ...Array.from({ length: ORCHARD[3].onDisk }, (_, i) => `Season 3/Moonlit Orchard S03E${pad(i + 1)}.mkv`),
  ];
  return [
    { folder: 'Tidewater Signals (2018),series', files: tide },
    { folder: 'Moonlit Orchard,anime', files: orchard },
    { folder: ORCHARD_FILM_FOLDER, files: ['Moonlit Orchard the Movie Night Bloom (2023).mkv'] },
    {
      folder: 'Paper Lantern Club,anime',
      files: ['Season 1/Paper Lantern Club S01E01.mkv', 'Season 1/Paper Lantern Club S01E02.mkv', 'Season 2/Paper Lantern Club S02E01.mkv', 'Season 2/Paper Lantern Club S02E02.mkv'],
    },
  ];
}
