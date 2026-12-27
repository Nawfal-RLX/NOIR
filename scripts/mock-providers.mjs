#!/usr/bin/env node
// A stand-in for TMDB and AniList, for tests, demos and screenshots.
//
//   node scripts/mock-providers.mjs            # http://127.0.0.1:4010
//
// It serves the fictional catalog in tests/fixtures (see generate.py there) with the
// same URL layout and JSON the real services use, so NOIR can be pointed at it with
//
//   NOIR_TMDB_API_BASE=http://127.0.0.1:4010/3
//   NOIR_TMDB_IMAGE_BASE=http://127.0.0.1:4010/img
//   NOIR_ANILIST_API_BASE=http://127.0.0.1:4010/graphql
//
// and any credential of 16 characters or more (it only rejects the literal value
// "invalid-mock-key", to exercise the "wrong key" flow). It is a development tool: it
// is never started by the application and nothing in it is real catalog data.
//
// Control (for end-to-end tests):
//   POST /__mock/mode   {"mode":"online"|"offline"|"slow"|"rate-limit", "delayMs":800, "count":3}
//   POST /__mock/ratings {"tv":9501,"season":1,"episode":2,"rating":9,"votes":300}  change one episode's score ({"clear":true}: undo)
//   POST /__mock/images {"withhold":["a-poster.png","anilist/a-still.png"], "status":404|500|503|"drop"|"html"|"empty"}
//                       the named pictures are not served (until the list is empty again): an HTTP
//                       error, a dropped connection, a page that is not a picture, or no bytes at all.
//                       A bare name holds the file back wherever it is asked for; "anilist/name.png"
//                       (the path below /img/) only at that address
//   GET  /__mock/stats  request counters per route, and per picture (by its path below /img/) under "images".
//                       Season requests are also counted one by one ("tmdb /tv/9501/season/2") and AniList
//                       details one entry at a time ("anilist details 9402").
//   POST /__mock/reset  clear the counters, serve every picture again and go back online
import http from 'node:http';
import { readFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const fixtures = path.join(here, '..', 'tests', 'fixtures');
const catalog = JSON.parse(readFileSync(path.join(fixtures, 'catalog.json'), 'utf8'));
// A test that needs other shapes of data (titles that are very long, say) names a file with the same
// layout in MOCK_CATALOG_EXTRA; its lists are added to the fictional catalog.
//
// Seasons: a TMDB season (`seasons[]` of a show) may carry its own `poster`, `overview`, `air_date` and
// `rating` (all optional: a season without them is the sparse kind TMDB lists for a season that is only
// announced). An AniList entry may list its links to other entries in `relations: [{type, id}]`
// (`SEQUEL`, `PREQUEL`, `SIDE_STORY`, `SPIN_OFF`, ...; `mediaType`/`format`/`title` describe an entry that is
// not in the catalog, a manga say) and may give a full `startDate: {year, month, day}`.
if (process.env.MOCK_CATALOG_EXTRA) {
  const extra = JSON.parse(readFileSync(process.env.MOCK_CATALOG_EXTRA, 'utf8'));
  catalog.tmdb.movies.push(...(extra.tmdb?.movies ?? []));
  catalog.tmdb.tv.push(...(extra.tmdb?.tv ?? []));
  catalog.anilist.push(...(extra.anilist ?? []));
}
const PORT = Number(process.env.MOCK_PORT ?? 4010);
const HOST = process.env.MOCK_HOST ?? '127.0.0.1';
const ORIGIN = () => `http://${HOST}:${PORT}`;

let mode = { mode: 'online', delayMs: 0, count: 0 };
let withheld = { files: new Set(), status: 404 };
const stats = {};
/** `tvId/season/episode` -> {rating, votes}: a score changed while the mock runs (see /__mock/ratings). */
const ratingOverrides = new Map();
const imageHits = {};
const hit = (key) => {
  stats[key] = (stats[key] ?? 0) + 1;
};

// --- helpers ----------------------------------------------------------------------------
const norm = (s) =>
  String(s ?? '')
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
const matches = (query, ...names) => {
  const q = norm(query).split(' ').filter(Boolean);
  if (q.length === 0) return false;
  const hay = names.filter(Boolean).map(norm).join(' | ');
  return q.every((t) => hay.includes(t));
};
const json = (res, status, body, headers = {}) => {
  const text = JSON.stringify(body);
  res.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'content-length': Buffer.byteLength(text), ...headers });
  res.end(text);
};
const readBody = (req) =>
  new Promise((resolve) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
  });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- TMDB -------------------------------------------------------------------------------
const tmdbListItem = (m) => ({
  id: m.id,
  title: m.title,
  original_title: m.title,
  name: m.name,
  original_name: m.name,
  overview: m.overview,
  release_date: m.date,
  first_air_date: m.first_air_date,
  poster_path: m.poster,
  vote_average: m.rating,
  vote_count: m.votes,
  popularity: m.popularity,
  adult: false,
});
const genres = (list) => list.map((name, i) => ({ id: i + 1, name }));

function tmdbMovie(m) {
  return {
    id: m.id,
    title: m.title,
    original_title: m.title,
    overview: m.overview,
    tagline: m.tagline ?? '',
    status: 'Released',
    release_date: m.date,
    runtime: m.runtime,
    genres: genres(m.genres),
    vote_average: m.rating,
    vote_count: m.votes,
    popularity: m.popularity,
    poster_path: m.poster,
    backdrop_path: m.backdrop,
    original_language: 'en',
    production_companies: [{ name: 'Mock Pictures' }],
    imdb_id: m.imdb_id,
    external_ids: { imdb_id: m.imdb_id },
    alternative_titles: { titles: [] },
  };
}
function tmdbTv(t) {
  const episodes = t.seasons.reduce((n, s) => n + s.episodes.length, 0);
  return {
    id: t.id,
    name: t.name,
    original_name: t.name,
    overview: t.overview,
    tagline: t.tagline ?? '',
    status: t.status,
    first_air_date: t.first_air_date,
    episode_run_time: [t.runtime],
    genres: genres(t.genres),
    vote_average: t.rating,
    vote_count: t.votes,
    popularity: t.popularity,
    poster_path: t.poster,
    backdrop_path: t.backdrop,
    original_language: 'en',
    number_of_seasons: t.seasons.length,
    number_of_episodes: episodes,
    seasons: t.seasons.map((s) => ({
      id: t.id * 100 + s.number,
      season_number: s.number,
      name: s.name,
      overview: s.overview,
      air_date: s.air_date,
      episode_count: s.episodes.length,
      poster_path: s.poster ?? null,
      vote_average: s.rating ?? 0,
    })),
    networks: [{ name: 'Mock Network' }],
    production_companies: [],
    external_ids: { imdb_id: `tt8${t.id}`, tvdb_id: t.id },
    alternative_titles: { results: [] },
  };
}
function tmdbSeason(t, s) {
  return {
    id: t.id * 100 + s.number,
    season_number: s.number,
    name: s.name,
    overview: s.overview,
    air_date: s.air_date ?? null,
    poster_path: s.poster ?? null,
    vote_average: s.rating ?? 0,
    episodes: s.episodes.map((e) => {
      // the score of the episode itself. TMDB lists an episode nobody has rated with `vote_average: 0` and
      // `vote_count: 0`, so that is what an episode without `rating` gets. `/__mock/ratings` changes one.
      const over = ratingOverrides.get(`${t.id}/${s.number}/${e.number}`);
      return {
        episode_number: e.number,
        season_number: s.number,
        name: e.name,
        overview: e.overview,
        air_date: e.air_date,
        runtime: e.runtime,
        still_path: e.still,
        vote_average: over ? over.rating : (e.rating ?? 0),
        vote_count: over ? over.votes : (e.votes ?? 0),
      };
    }),
  };
}

function handleTmdb(url, req, res) {
  const parts = url.pathname.replace(/^\/3\//, '').split('/');
  const auth = req.headers.authorization ?? '';
  const key = url.searchParams.get('api_key') ?? auth.replace(/^Bearer\s+/i, '');
  if (!key || key.length < 16 || key === 'invalid-mock-key') {
    hit('tmdb 401');
    return json(res, 401, { success: false, status_code: 7, status_message: 'Invalid API key: You must be granted a valid key.' });
  }
  const q = url.searchParams;
  const [head, a, b, c] = parts;
  if (head === 'authentication') {
    hit('tmdb /authentication');
    return json(res, 200, { success: true });
  }
  if (head === 'configuration') {
    hit('tmdb /configuration');
    return json(res, 200, {
      images: {
        secure_base_url: `${ORIGIN()}/img/`,
        base_url: `${ORIGIN()}/img/`,
        poster_sizes: ['w92', 'w154', 'w185', 'w342', 'w500', 'w780', 'original'],
        backdrop_sizes: ['w300', 'w780', 'w1280', 'original'],
        still_sizes: ['w92', 'w185', 'w300', 'original'],
      },
    });
  }
  if (head === 'search' && (a === 'movie' || a === 'tv')) {
    hit(`tmdb /search/${a}`);
    const query = q.get('query') ?? '';
    const year = Number(q.get(a === 'movie' ? 'year' : 'first_air_date_year')) || null;
    const pool = a === 'movie' ? catalog.tmdb.movies : catalog.tmdb.tv;
    const results = pool
      .filter((m) => matches(query, m.title ?? m.name))
      .filter((m) => !year || m.year === year)
      .sort((x, y) => y.popularity - x.popularity)
      .map((m) => tmdbListItem(a === 'movie' ? m : { ...m, first_air_date: m.first_air_date }));
    return json(res, 200, { page: 1, results, total_results: results.length, total_pages: 1 });
  }
  if (head === 'trending' && (a === 'movie' || a === 'tv')) {
    hit(`tmdb /trending/${a}`);
    const pool = (a === 'movie' ? catalog.tmdb.movies : catalog.tmdb.tv).filter((m) => !m.library);
    return json(res, 200, { page: 1, results: pool.sort((x, y) => y.popularity - x.popularity).map(tmdbListItem) });
  }
  if (head === 'movie' && a) {
    hit('tmdb /movie/{id}');
    const m = catalog.tmdb.movies.find((x) => String(x.id) === a);
    return m ? json(res, 200, tmdbMovie(m)) : json(res, 404, { success: false, status_code: 34, status_message: 'The resource you requested could not be found.' });
  }
  if (head === 'tv' && a && b === 'season' && c) {
    hit('tmdb /tv/{id}/season/{n}');
    hit(`tmdb /tv/${a}/season/${c}`);
    const t = catalog.tmdb.tv.find((x) => String(x.id) === a);
    const s = t?.seasons.find((x) => String(x.number) === c);
    return s ? json(res, 200, tmdbSeason(t, s)) : json(res, 404, { success: false, status_code: 34, status_message: 'The resource you requested could not be found.' });
  }
  if (head === 'tv' && a) {
    hit('tmdb /tv/{id}');
    const t = catalog.tmdb.tv.find((x) => String(x.id) === a);
    return t ? json(res, 200, tmdbTv(t)) : json(res, 404, { success: false, status_code: 34, status_message: 'The resource you requested could not be found.' });
  }
  return json(res, 404, { success: false, status_code: 34, status_message: 'The resource you requested could not be found.' });
}

// --- AniList ----------------------------------------------------------------------------
function anilistMedia(a, { full }) {
  const img = (file) => (file ? `${ORIGIN()}/img/anilist/${file}` : null);
  const media = {
    id: a.id,
    idMal: a.id + 1000,
    type: 'ANIME',
    format: a.format,
    status: a.status,
    title: a.title,
    synonyms: [],
    description: a.description,
    episodes: a.format === 'MOVIE' ? 1 : a.episodes,
    duration: a.duration,
    season: a.season,
    seasonYear: a.year,
    startDate: a.startDate ?? { year: a.year },
    averageScore: a.score,
    meanScore: a.score,
    popularity: a.popularity,
    genres: a.genres,
    isAdult: false,
    coverImage: { extraLarge: img(a.cover), large: img(a.cover), medium: img(a.cover) },
    bannerImage: img(a.banner),
  };
  if (full) {
    media.tags = a.tags.map((t) => ({ ...t, isMediaSpoiler: false, isGeneralSpoiler: false }));
    media.studios = { nodes: [{ name: a.studio }] };
    // the entry's links to other entries (`relations: [{type, id}]` in the catalog), spelled the way AniList spells them
    media.relations = {
      edges: (a.relations ?? []).map((r) => {
        const other = catalog.anilist.find((x) => x.id === r.id);
        return {
          relationType: r.type,
          node: {
            id: r.id,
            type: r.mediaType ?? 'ANIME',
            format: other?.format ?? r.format ?? 'TV',
            title: other?.title ?? r.title ?? { romaji: `Entry ${r.id}` },
            seasonYear: other?.year ?? null,
            startDate: other?.startDate ?? { year: other?.year ?? null },
            coverImage: { large: img(other?.cover), medium: img(other?.cover) },
          },
        };
      }),
    };
    media.streamingEpisodes = a.streaming.map((s) => ({ title: s.title, thumbnail: img(s.thumbnail) }));
  }
  return media;
}

async function handleAniList(req, res) {
  hit('anilist POST');
  const body = JSON.parse((await readBody(req)) || '{}');
  const query = String(body.query ?? '');
  const vars = body.variables ?? {};
  const formats = Array.isArray(vars.formats) ? vars.formats : null;
  if (/Media\(id:\s*\d+/.test(query) && !query.includes('$id')) {
    return json(res, 200, { data: { Media: { id: 1 } } });
  }
  if (query.includes('$id')) {
    hit('anilist details');
    hit(`anilist details ${vars.id}`);
    const a = catalog.anilist.find((x) => x.id === Number(vars.id));
    if (!a) return json(res, 404, { data: { Media: null }, errors: [{ message: 'Not Found.', status: 404 }] });
    return json(res, 200, { data: { Media: anilistMedia(a, { full: true }) } });
  }
  if (query.includes('TRENDING_DESC')) {
    hit('anilist trending');
    const list = catalog.anilist.filter((a) => !a.library && (!formats || formats.includes(a.format)));
    return json(res, 200, { data: { Page: { media: list.sort((x, y) => y.popularity - x.popularity).map((a) => anilistMedia(a, { full: false })) } } });
  }
  hit('anilist search');
  const search = String(vars.search ?? '');
  const list = catalog.anilist
    .filter((a) => matches(search, a.title.romaji, a.title.english, a.title.native))
    .filter((a) => !formats || formats.includes(a.format))
    .sort((x, y) => y.popularity - x.popularity);
  return json(res, 200, { data: { Page: { media: list.map((a) => anilistMedia(a, { full: false })) } } });
}

// --- images -----------------------------------------------------------------------------
function handleImage(url, req, res) {
  const parts = url.pathname.replace(/^\/img\//, '').split('/');
  const file = path.basename(parts[parts.length - 1] ?? '');
  const full = path.join(fixtures, 'art', file);
  const rel = parts.filter(Boolean).join('/');
  imageHits[rel] = (imageHits[rel] ?? 0) + 1;
  if (withheld.files.has(file) || withheld.files.has(rel)) {
    hit('img withheld');
    switch (withheld.status) {
      case 'drop':
        req.socket.destroy();
        return;
      case 'html':
        res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
        res.end('<html><body>This picture has moved.</body></html>');
        return;
      case 'empty':
        res.writeHead(200, { 'content-type': 'image/png', 'content-length': 0 });
        res.end();
        return;
      default:
        json(res, Number(withheld.status) || 404, { error: 'withheld by the test' });
        return;
    }
  }
  if (!file.endsWith('.png') || !existsSync(full)) {
    hit('img 404');
    return json(res, 404, { error: 'no such picture' });
  }
  hit('img');
  const bytes = readFileSync(full);
  res.writeHead(200, { 'content-type': 'image/png', 'content-length': bytes.length, 'cache-control': 'public, max-age=3600' });
  res.end(bytes);
}

// --- server -----------------------------------------------------------------------------
const server = http.createServer(async (req, res) => {
  const url = new URL(req.url ?? '/', ORIGIN());
  try {
    if (url.pathname === '/health') return json(res, 200, { ok: true });
    if (url.pathname === '/__mock/stats') return json(res, 200, { mode, stats, images: imageHits });
    if (url.pathname === '/__mock/reset') {
      for (const k of Object.keys(stats)) delete stats[k];
      for (const k of Object.keys(imageHits)) delete imageHits[k];
      mode = { mode: 'online', delayMs: 0, count: 0 };
      withheld = { files: new Set(), status: 404 };
      ratingOverrides.clear();
      return json(res, 200, { ok: true });
    }
    if (url.pathname === '/__mock/ratings') {
      // POST {"tv": 9501, "season": 1, "episode": 2, "rating": 9, "votes": 300}; {"clear": true} undoes them all
      const body = JSON.parse((await readBody(req)) || '{}');
      if (body.clear) ratingOverrides.clear();
      else ratingOverrides.set(`${body.tv}/${body.season}/${body.episode}`, { rating: Number(body.rating ?? 0), votes: Number(body.votes ?? 0) });
      return json(res, 200, { overrides: ratingOverrides.size });
    }
    if (url.pathname === '/__mock/images') {
      const next = JSON.parse((await readBody(req)) || '{}');
      withheld = { files: new Set(next.withhold ?? []), status: next.status ?? 404 };
      return json(res, 200, { withhold: [...withheld.files], status: withheld.status });
    }
    if (url.pathname === '/__mock/mode') {
      const next = JSON.parse((await readBody(req)) || '{}');
      mode = { mode: next.mode ?? 'online', delayMs: Number(next.delayMs ?? 0), count: Number(next.count ?? 0) };
      return json(res, 200, mode);
    }

    if (mode.mode === 'offline') {
      hit('dropped (offline)');
      req.socket.destroy();
      return;
    }
    if (mode.mode === 'rate-limit' && mode.count > 0) {
      mode.count -= 1;
      hit('429');
      return json(res, 429, { status_message: 'Too many requests' }, { 'retry-after': '1' });
    }
    if (mode.mode === 'slow') await sleep(mode.delayMs);

    if (url.pathname.startsWith('/3/')) return handleTmdb(url, req, res);
    if (url.pathname === '/graphql' && req.method === 'POST') return await handleAniList(req, res);
    if (url.pathname.startsWith('/img/')) return handleImage(url, req, res);
    json(res, 404, { error: 'unknown route' });
  } catch (e) {
    json(res, 500, { error: String(e?.message ?? e) });
  }
});

server.listen(PORT, HOST, () => console.log(`mock providers on ${ORIGIN()}  (TMDB /3, AniList /graphql, images /img)`));
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => server.close(() => process.exit(0)));
