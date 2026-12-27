// Titles that stress a layout: very long, with and without spaces, in several scripts, with
// episode names as long as the ones some streaming sites use. Everything is invented.
// `extraCatalog()` is for MOCK_CATALOG_EXTRA (scripts/mock-providers.mjs); `extraLibrary()` lists the
// folders to create next to the demo library.

const SLASHES = (a, b, c) => `${a} / ${b} / ${c}`;

/** One long run of letters with no space in it, as in a pasted file name. */
export const UNSPACED = 'Pneumonoultramicroscopicsilicovolcanoconiosis'.repeat(3);
const ARABIC = 'رحلة العبّار الليلي الطويلة عبر الضباب الشمالي المتجمد والأسرار الغامضة';
const MIXED = '静かな港のものがたり The Quiet Harbor Chronicles — Le Port Silencieux الميناء الهادئ';

const art = (slug) => ({ poster: `/${slug}-poster.png`, backdrop: `/${slug}-backdrop.png` });

const tvEpisodes = (names, slug) =>
  names.map((name, i) => ({
    number: i + 1,
    name,
    overview: 'An overview that goes on for long enough to need two lines in the list, and then a little longer than that, so that it is cut after the second.',
    air_date: `2020-0${(i % 9) + 1}-01`,
    runtime: 24,
    still: `/${slug}-still-${(i % 3) + 1}.png`,
  }));

export const TITLES = {
  // AniList: the title of the screenshot that started it (a three-part episode name), with only the
  // first five episodes listed by the provider, as the streaming sites do
  anime: {
    folder: 'The Remarkably Unhurried Chronicles of the Academy for Misplaced Lighthouse Keepers Second Season,anime',
    english: 'The Remarkably Unhurried Chronicles of the Academy for Misplaced Lighthouse Keepers: Second Season, Part Two',
    romaji: 'Ushinawareta Todai-mori Gakuen no Kiroku',
    native: '失われた灯台守学園の記録 第二期 後編',
    files: Array.from({ length: 10 }, (_, i) => `[SubGroup] The Remarkably Unhurried Chronicles - ${String(i + 1).padStart(2, '0')} [1080p].mkv`),
    streaming: [
      SLASHES('I Will Make Her Invite Me to the Lighthouse Festival', 'The Keeper Wants to Be Stopped', 'The Keeper Wants It More Than Anything'),
      SLASHES('The Archivist Cannot Find the Right Drawer', 'A Misplaced Lantern Is Not a Lost Lantern', 'Everybody Knows Where the Light Went'),
      SLASHES('Tides Come In Whether Or Not You Are Ready', 'The Third Rule of the Academy', 'No Rule Is Ever Written Twice'),
      SLASHES('A Lamp for Every Unspoken Promise', 'The Fog Has Opinions', 'And So Does the Headmaster'),
      SLASHES('Nobody Asked the Seagull', 'The Seagull Answers Anyway', 'The Seagull Was Right All Along'),
    ],
  },
  unspaced: { folder: `${UNSPACED},anime`, english: UNSPACED, romaji: `${UNSPACED} Romaji`, native: 'ながいながいながいなまえ', files: ['Episode 01.mkv', 'Episode 02.mkv'] },
  movie: {
    folder: 'A Quietly Magnificent Film About an Extraordinarily Patient Lighthouse Keeper and Her Unexpectedly Talkative Seagull (2021),movie',
    title: 'A Quietly Magnificent Film About an Extraordinarily Patient Lighthouse Keeper and Her Unexpectedly Talkative Seagull Who Refuses to Leave',
    tagline: 'A very long tagline that keeps going well past the end of any sensible line, because somebody typed it that way.',
    year: 2021,
    file: 'A Quietly Magnificent Film (2021).mkv',
  },
  series: {
    folder: 'Everything Everywhere All the Time and Also Occasionally Somewhere Else Entirely The Complete Chronicles,series',
    name: 'Everything Everywhere All the Time and Also Occasionally Somewhere Else Entirely: The Complete Chronicles',
    episodes: [
      SLASHES('The Very Beginning of a Long and Winding Road', 'Part One of Several', 'With a Subtitle Nobody Asked For'),
      UNSPACED,
      MIXED,
      ARABIC,
      'A Short One',
      'S',
    ],
  },
  arabic: { folder: `${ARABIC},series`, name: ARABIC, episodes: [ARABIC, MIXED] },
};

export function extraCatalog() {
  const A = TITLES;
  return {
    anilist: [
      {
        id: 9901, format: 'TV', status: 'FINISHED',
        title: { romaji: A.anime.romaji, english: A.anime.english, native: A.anime.native },
        year: 2022, season: 'SPRING',
        description: 'A description with a good many words in it. '.repeat(14),
        episodes: 12, duration: 24, score: 84, popularity: 40000,
        genres: ['Comedy', 'Romance', 'Slice of Life'], studio: 'Studio With A Rather Long Name Indeed',
        cover: 'iron-garden-academy-2022-poster.png', banner: 'iron-garden-academy-2022-backdrop.png',
        streaming: A.anime.streaming.map((title, i) => ({ title: `Episode ${i + 1} - ${title}`, thumbnail: '/iron-garden-academy-2022-poster.png' })),
        library: true, tags: [{ name: 'Comedy', rank: 80 }],
      },
      {
        id: 9902, format: 'TV', status: 'FINISHED',
        title: { romaji: A.unspaced.romaji, english: A.unspaced.english, native: A.unspaced.native },
        year: 2020, season: 'FALL', description: 'Short.', episodes: 2, duration: 24, score: 70, popularity: 100,
        genres: ['Drama'], studio: 'S', cover: 'kinoko-station-2021-poster.png', banner: 'kinoko-station-2021-backdrop.png',
        streaming: [], library: true, tags: [],
      },
    ],
    tmdb: {
      movies: [
        {
          id: 9951, title: A.movie.title, year: A.movie.year, date: '2021-05-05', overview: 'A short overview.', tagline: A.movie.tagline,
          runtime: 133, genres: ['Drama', 'Fantasy', 'Mystery', 'Adventure', 'Family', 'Science Fiction'], rating: 7.2, votes: 1000, popularity: 50,
          ...art('the-glass-harbor-2019'), imdb_id: 'tt9009951', library: true,
        },
      ],
      tv: [
        {
          id: 9961, name: A.series.name, year: 2019, first_air_date: '2019-01-01', overview: 'An overview.', tagline: 'Tagline.',
          genres: ['Drama'], rating: 8, votes: 100, popularity: 40, status: 'Ended', runtime: 45,
          ...art('night-ferry-2017'), library: true,
          seasons: [{ number: 1, name: 'Season 1', overview: 'Season 1.', air_date: '2019-01-01', poster: '/night-ferry-2017-poster.png', episodes: tvEpisodes(A.series.episodes, 'night-ferry-2017') }],
        },
        {
          id: 9962, name: A.arabic.name, year: 2018, first_air_date: '2018-01-01', overview: 'An overview.', tagline: 'Tagline.',
          genres: ['Drama'], rating: 7, votes: 100, popularity: 30, status: 'Ended', runtime: 45,
          ...art('night-ferry-2017'), library: true,
          seasons: [{ number: 1, name: 'Season 1', overview: 'Season 1.', air_date: '2018-01-01', poster: '/night-ferry-2017-poster.png', episodes: tvEpisodes(A.arabic.episodes, 'night-ferry-2017') }],
        },
      ],
    },
  };
}

/** Folders (relative to the media folder) and the files in them. */
export function extraLibrary() {
  const A = TITLES;
  return [
    { folder: A.anime.folder, files: A.anime.files },
    { folder: A.unspaced.folder, files: A.unspaced.files },
    { folder: A.movie.folder, files: [A.movie.file] },
    { folder: A.series.folder, files: A.series.episodes.map((_, i) => `Season 1/Everything Everywhere S01E${String(i + 1).padStart(2, '0')}.mkv`) },
    { folder: A.arabic.folder, files: A.arabic.episodes.map((_, i) => `Season 1/S01E${String(i + 1).padStart(2, '0')}.mkv`) },
  ];
}
