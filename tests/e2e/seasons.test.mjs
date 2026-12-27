// Season-specific details, in a real browser against the fake providers (the season tests of Brief B).
//
// Three titles, each the way a provider really presents it (tests/fixtures/seasons.mjs):
//
//   Tidewater Signals   a TMDB series whose seasons have details of their own; the third is only announced
//   Moonlit Orchard     an anime whose seasons are entries of their own on AniList, with an OVA, a film and a
//                       spin-off among the links that are not seasons
//   Paper Lantern Club  an anime of two seasons on the disk whose provider knows nothing of the second
//
// The first run is online; the second is the same data opened again with the network; the third has no
// providers at all. Every provider here is a fake that lives on this computer: nothing is ever asked of TMDB
// or AniList, and what these tests show says nothing about how the real services answer.
//
// What is checked is what the person sees (the page, in a real browser) and what the engine stores (its own
// commands), side by side, so that the two cannot drift apart unnoticed.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { CLUB, ORCHARD, ORCHARD_OTHERS, TIDEWATER, TIDEWATER_LISTED, TIDEWATER_ON_DISK, extraCatalog, extraLibrary } from '../fixtures/seasons.mjs';
import { auditPage } from './layoutAudit.mjs';
import { launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

const scratch = mkdtempSync(path.join(tmpdir(), 'noir-seasons-'));
const catalogFile = path.join(scratch, 'catalog.json');
writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
// the fake providers read this when they start (scripts/mock-providers.mjs)
process.env.MOCK_CATALOG_EXTRA = catalogFile;

let stack;
let browser;
let clips;
/** The three titles and the one film: `{ id, title }`. */
const media = {};
/** What the engine stored once the online run was over: what the later runs must show again. */
const known = {};

const details = (m) => stack.api('media_details', { id: m.id });
const episodesOfTitle = async (m) => (await stack.api('media_episodes', { id: m.id })).sort((a, b) => a.season - b.season || a.number - b.number);
const seasonOf = (d, n) => d.seasons.find((s) => s.season === n);

const S = TIDEWATER.seasons;

// ---- the fake providers' counters ----------------------------------------------------------------------

/** Requests that look a title up: not the quiet connectivity and trending calls the engine makes by itself. */
const LOOKUPS = /^(tmdb \/(tv|movie|search)|anilist (details|search)|img)/;
async function lookups() {
  const body = await (await fetch(`${stack.mock}/__mock/stats`)).json();
  return Object.fromEntries(Object.entries(body.stats).filter(([k]) => LOOKUPS.test(k)));
}
const delta = (before, after) => {
  const out = {};
  for (const k of new Set([...Object.keys(before), ...Object.keys(after)])) if ((after[k] ?? 0) !== (before[k] ?? 0)) out[k] = (after[k] ?? 0) - (before[k] ?? 0);
  return out;
};

// ---- the page ------------------------------------------------------------------------------------------

const artKey = (src) => (src ? decodeURIComponent(new URL(src, 'http://noir.test').pathname.replace(/^\/art\//, '')) : null);
const sha = (buffer) => createHash('sha256').update(buffer).digest('hex').slice(0, 16);
const route = (m, season) => `/media/${m.id}${season == null ? '' : `?season=${season}`}`;
const faded = (page) => waitFor(async () => (await page.locator('.swap__layer--under').count()) === 0, { timeout: 8000, label: 'the cross-fade to finish' });

/** Waits until the page shows `media` as a whole (`season` null) or one of its seasons. */
async function onShow(page, m, season) {
  await page.locator(season == null ? '.dhead[data-scope="series"]' : `.dhead[data-scope="season"][data-season="${season}"]`).waitFor();
  await page.locator('.dhead__title', { hasText: m.title }).waitFor();
  await faded(page);
}
async function open(page, m, season = null) {
  await page.goto(`${stack.base}/#${route(m, season)}`);
  await onShow(page, m, season);
}
const chip = (page, label) => page.locator('.seasonchip').filter({ has: page.locator('.seasonchip__label', { hasText: new RegExp(`^${label}$`) }) });
const labelOf = (season) => (season == null ? 'Whole series' : `Season ${season}`);
async function choose(page, m, season) {
  await chip(page, labelOf(season)).click();
  await onShow(page, m, season);
}

const textOf = async (page, selector) => ((await page.locator(selector).count()) > 0 ? ((await page.locator(selector).first().textContent()) ?? '').trim() : null);
const attrOf = async (page, selector, name) => ((await page.locator(selector).count()) > 0 ? page.locator(selector).first().getAttribute(name) : null);

/** What a season chip says in its tooltip (see `chipSummary`), as the four numbers. */
function numbersOfChip(summary) {
  const m = /: (\d+) on your disk, (\d+) watched(?:, (\d+) more watched without a file)?, (\d+) still to watch, (?:(\d+) listed|episode count not listed)$/.exec(summary ?? '');
  assert.ok(m, `a chip says its numbers (${summary})`);
  return { metadata: m[5] ?? 'Unknown', local: m[1], watched: String(Number(m[2]) + Number(m[3] ?? 0)), unwatched: m[4] };
}

/**
 * The numbers of what is on show. The whole series says them in its card; a season has no card (they are the
 * series' to show), so a season's numbers are read from its chip, which carries the same four.
 */
async function counters(page) {
  if ((await attrOf(page, '.sbody', 'data-scope')) === 'season') return numbersOfChip(await attrOf(page, '.seasonchip[aria-selected="true"]', 'title'));
  const out = {};
  for (const k of ['metadata', 'local', 'watched', 'unwatched']) out[k] = await textOf(page, `.spanel--series [data-block="series"] [data-counter="${k}"]`);
  return out;
}
/** "Watched" counts what was seen with or without a file here (the card says how many of each). */
const asCounters = (s) => ({ metadata: s.metadata == null ? 'Unknown' : String(s.metadata), local: String(s.local), watched: String((s.watched ?? 0) + (s.watchedOffDisk ?? 0)), unwatched: String(s.unwatched) });

/** The season-by-season numbers on the card of the whole series, one object per season. */
async function seasonTable(page) {
  return page.locator('.sbreak tbody tr').evaluateAll((rows) =>
    rows.map((r) => {
      const cell = (k) => r.querySelector(`[data-cell="${k}"]`)?.textContent?.trim() ?? null;
      return { season: Number(r.getAttribute('data-season')), listed: cell('listed'), local: cell('local'), watched: cell('watched'), unwatched: cell('unwatched') };
    }),
  );
}

/** The buttons at the end of a season's page (there are none on the whole series). */
const seasonActions = (page) => page.locator('.sactions__row button').allTextContents();

/** What the top of the page says. */
async function hero(page) {
  return {
    scope: await attrOf(page, '.dhead', 'data-scope'),
    season: await attrOf(page, '.dhead', 'data-season'),
    title: await textOf(page, '.dhead__title'),
    kicker: await textOf(page, '.dhead__kicker'),
    seasonName: await textOf(page, '.dhead__seasonname'),
    about: await textOf(page, '.dhead__about'),
    aboutOrigin: await attrOf(page, '.dhead__about', 'data-origin'),
    description: await textOf(page, '.dhead__desc'),
    descriptionOrigin: await attrOf(page, '.dhead__desc', 'data-origin'),
    meta: await textOf(page, '.dhead .meta-row'),
    aired: await textOf(page, '.dhead [data-fact="aired"]'),
    tagline: await textOf(page, '.dhead__tagline'),
    poster: artKey(await attrOf(page, '.dhead__poster .swap__layer--over img', 'src')),
    posterOrigin: await attrOf(page, '.dhead__poster', 'data-origin'),
    posterPill: await textOf(page, '.dhead__poster .origin-pill'),
    tagged: await page.locator('.dhead .origin-wrap').evaluateAll((els) => els.map((e) => e.getAttribute('data-what'))),
  };
}

async function episodeRows(page) {
  return page.locator('.eps .ep').evaluateAll((lis) =>
    lis.map((li) => ({
      num: li.querySelector('.ep__num')?.textContent?.trim() ?? null,
      title: li.querySelector('.ep__title')?.textContent?.trim() ?? null,
      absent: li.classList.contains('ep--absent'),
      play: li.querySelector('a.ep__play')?.getAttribute('href') ?? null,
    })),
  );
}

const noPageProblems = (page, allow = []) =>
  assert.deepEqual(
    page.problems.filter((p) => !allow.some((re) => re.test(p))),
    [],
    'the page reported no script errors',
  );

const WIDE = { width: 1366, height: 1000 };
async function withPage(run, { size = WIDE, allow = [] } = {}) {
  const page = await newPage(browser, size);
  try {
    await run(page);
    noPageProblems(page, allow);
  } finally {
    await page.context().close();
  }
}

/** The commands the page sends to the engine from now on (the engine is addressed at /api/<command>). */
function recordCommands(page) {
  const sent = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname.startsWith('/api/')) sent.push(u.pathname.slice('/api/'.length));
  });
  return sent;
}

const idle = async () => !(await stack.api('scan_status')).some((s) => s.state === 'running');
async function rescan() {
  await stack.api('scan_start', { rootId: null });
  await sleep(400);
  await waitFor(idle, { timeout: 90_000, interval: 250, label: 'the scan to finish' });
}

// ---- the first run: online -----------------------------------------------------------------------------

before(async () => {
  stack = await startStack({ port: 5201, mockPort: 4201, args: ['--empty'] });
  browser = await launchBrowser();
  clips = ensureClips(path.join(stack.demo, 'clips'));
  for (const entry of extraLibrary()) for (const file of entry.files) writeVideo(clips, path.join(stack.library, entry.folder, file));
  await setUpLibrary(stack);
  await waitFor(async () => (await stack.api('metadata_status')).pending === 0, { timeout: 120_000, label: 'matching to finish' });

  const items = (await stack.api('library_list', { query: { limit: 50 } })).items;
  const pick = (what, find) => {
    const item = items.find(find);
    assert.ok(item, `${what} is in the library (found: ${items.map((i) => `${i.title} [${i.category}]`).join(', ')})`);
    return { id: item.id, title: item.title };
  };
  media.tide = pick('Tidewater Signals', (i) => /^Tidewater Signals/.test(i.title));
  media.orchard = pick('Moonlit Orchard', (i) => i.category === 'anime' && /^Moonlit Orchard/.test(i.title));
  media.film = pick('the Moonlit Orchard film', (i) => i.category === 'anime-movie');
  media.club = pick('Paper Lantern Club', (i) => /^Paper Lantern Club/.test(i.title));

  // the pictures are fetched in the background after a match: wait until the seasons that have one are there
  await waitFor(
    async () => {
      const tide = await details(media.tide);
      const orchard = await details(media.orchard);
      return seasonOf(tide, 1)?.poster && seasonOf(tide, 2)?.poster && orchard.seasons.length === 3 && orchard.seasons.every((s) => s.poster);
    },
    { timeout: 60_000, label: 'the season pictures to be saved' },
  );
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  rmSync(scratch, { recursive: true, force: true });
});

describe('the library the tests start from', () => {
  it('has the four titles, once each: the S2 folder of the anime did not make a second entry', async () => {
    const items = (await stack.api('library_list', { query: { limit: 50 } })).items;
    assert.equal(items.length, 4, items.map((i) => i.title).join(', '));
    assert.equal(items.filter((i) => /^Moonlit Orchard/.test(i.title)).length, 2, 'the anime, and its film as an item of its own');
    const d = await details(media.orchard);
    assert.deepEqual(d.seasons.map((s) => s.stats.local), [ORCHARD[1].onDisk, ORCHARD[2].onDisk, ORCHARD[3].onDisk]);
    const eps = await episodesOfTitle(media.orchard);
    const second = eps.filter((e) => e.season === 2 && e.available);
    assert.equal(second.length, 2);
    assert.ok(second.every((e) => /[\\/]S2[\\/]/.test(e.filePath)), 'the second season is in the folder called S2, and is still part of the one title');
  });

  it('matched each title once, and asked for each season of the TMDB series once', async () => {
    const seen = await lookups();
    assert.equal(seen['tmdb /tv/9501/season/1'], 1);
    assert.equal(seen['tmdb /tv/9501/season/2'], 1);
    assert.equal(seen['tmdb /tv/9501/season/3'], 1);
    assert.equal(seen['anilist details 9402'], 1, 'the second season of the anime was looked up through the sequel link');
    assert.equal(seen['anilist details 9403'], 1);
  });
});

// ---- tests 1 to 10: a series with seasons of its own (TMDB) ---------------------------------------------

describe('a TMDB series: the overall series, and each of its seasons', () => {
  it('1. opens the series: the whole series is on show, and its seasons are in a bar', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      assert.deepEqual(await page.locator('.seasonchip__label').allTextContents(), ['Whole series', 'Season 1', 'Season 2', 'Season 3']);
      assert.equal(await chip(page, 'Whole series').getAttribute('aria-selected'), 'true');
      for (const n of [1, 2, 3]) assert.equal(await chip(page, `Season ${n}`).getAttribute('aria-selected'), 'false');
      assert.equal(await page.locator('.seasonbar').getAttribute('role'), 'tablist');
      assert.equal(await page.locator('.sbody').getAttribute('aria-labelledby'), 'season-tab-all', 'the panel is labelled by the tab that is on');
      assert.equal(new URL(page.url()).hash, `#/media/${media.tide.id}`, 'nothing is added to the address until a season is chosen');
      assert.equal(await page.locator('.spanel--series').count(), 1, 'the series’ card is on the whole series');
      assert.equal(await page.locator('.sactions').count(), 0, 'and the buttons of a season are not');
      // what each chip says: watched of what is on the disk
      assert.deepEqual(await page.locator('.seasonchip__count').allTextContents(), ['0/8', '0/4', '0/3', '0/1']);
    }));

  it('2. shows the overall metadata of the series, with nothing marked as borrowed', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      await open(page, media.tide);
      const h = await hero(page);
      assert.equal(h.scope, 'series');
      assert.equal(h.title, 'Tidewater Signals');
      assert.equal(h.kicker, null);
      assert.equal(h.description, TIDEWATER.overview);
      assert.equal(h.descriptionOrigin, 'own');
      assert.equal(h.tagline, TIDEWATER.tagline);
      assert.match(h.meta, /2018/);
      assert.match(h.meta, /7\.9 rating/);
      assert.match(h.meta, /3,400 votes/);
      assert.equal(h.poster, d.poster, 'the series poster');
      assert.equal(h.posterOrigin, 'own');
      assert.equal(h.posterPill, null);
      assert.deepEqual(h.tagged, [], 'every value is the series’ own, so none is labelled');
      assert.deepEqual(await counters(page), { metadata: String(TIDEWATER_LISTED), local: String(TIDEWATER_ON_DISK), watched: '0', unwatched: String(TIDEWATER_ON_DISK) });
      assert.equal(d.stats.metadata, TIDEWATER_LISTED);
      assert.equal(d.stats.local, TIDEWATER_ON_DISK);
    }));

  it('3. selects Season 1: its own poster, overview, date and score, and its own counters', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      const s1 = seasonOf(d, 1);
      await open(page, media.tide);
      await choose(page, media.tide, 1);
      assert.equal(await chip(page, 'Season 1').getAttribute('aria-selected'), 'true');
      assert.equal(await chip(page, 'Whole series').getAttribute('aria-selected'), 'false');
      assert.match(page.url(), /#\/media\/\d+\?season=1$/);
      const h = await hero(page);
      assert.equal(h.kicker, 'Season 1');
      assert.equal(h.title, 'Tidewater Signals', 'the title of the series stays above the season');
      assert.equal(h.description, S[1].overview);
      assert.equal(h.descriptionOrigin, 'season');
      assert.equal(h.about, 'About Season 1');
      assert.equal(h.poster, s1.poster);
      assert.equal(h.posterOrigin, 'own');
      assert.match(h.meta, /7\.4 rating/);
      assert.doesNotMatch(h.meta, /7\.9 rating/, 'the series’ score is not shown beside the season’s');
      assert.doesNotMatch(h.meta, /3,400 votes/, 'nor the series’ vote count');
      assert.deepEqual(h.tagged, [], 'nothing of Season 1 is borrowed');
      assert.equal(seasonOf(d, 1).sourceType, 'provider', 'its details are from its own page');
      assert.equal(h.aired, 'Aired 3 Feb 2018');
      // a season has no card of numbers: the numbers of the series, and of each season apart, are on the whole series
      assert.equal(await page.locator('.spanel').count(), 0);
      assert.equal(await page.locator('.sbody [data-counter]').count(), 0);
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '0', unwatched: '4' }, 'the season’s numbers are on its chip');
    }));

  it('4. selects Season 2: a season with a name of its own', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      const s2 = seasonOf(d, 2);
      await open(page, media.tide);
      await choose(page, media.tide, 2);
      const h = await hero(page);
      assert.equal(h.kicker, 'Season 2');
      assert.equal(h.seasonName, 'The Long Winter');
      assert.equal(h.description, S[2].overview);
      assert.equal(h.poster, s2.poster);
      assert.match(h.meta, /2020/);
      assert.match(h.meta, /8\.6 rating/);
      assert.equal(h.aired, 'Aired 14 Nov 2020');
      assert.equal(seasonOf(d, 2).provider, 'tmdb');
      assert.equal(seasonOf(d, 2).sourceType, 'provider');
      assert.deepEqual(await counters(page), { metadata: '5', local: '3', watched: '0', unwatched: '3' });
    }));

  it('5. the poster changes with the season, and the series’ poster comes back', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      await open(page, media.tide);
      // nothing flashes the stand-in card between two pictures: every frame is looked at, and a card counts
      // only when it can be seen (the new picture waits at no opacity until it has arrived, card or not)
      await page.evaluate(() => {
        window.__cardFrames = 0;
        window.__frames = 0;
        const visibility = (el) => {
          let opacity = 1;
          for (let n = el; n && n !== document.body; n = n.parentElement) {
            const cs = getComputedStyle(n);
            if (cs.display === 'none' || cs.visibility === 'hidden') return 0;
            opacity *= Number(cs.opacity);
          }
          return opacity;
        };
        const tick = () => {
          window.__frames += 1;
          for (const card of document.querySelectorAll('.dhead__poster .art__card')) if (visibility(card) > 0.02) window.__cardFrames += 1;
          requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
      });
      const shots = {};
      const keys = {};
      for (const season of [null, 1, 2, 3, null]) {
        if (season !== null || Object.keys(keys).length > 0) await choose(page, media.tide, season);
        const name = labelOf(season);
        keys[name] = (await hero(page)).poster;
        shots[name] = sha(await page.locator('.dhead__poster').screenshot());
      }
      assert.equal(keys['Whole series'], d.poster);
      assert.equal(keys['Season 1'], seasonOf(d, 1).poster);
      assert.equal(keys['Season 2'], seasonOf(d, 2).poster);
      assert.equal(keys['Season 3'], d.poster, 'a season without a poster shows the series’ poster');
      assert.equal(new Set([keys['Whole series'], keys['Season 1'], keys['Season 2']]).size, 3, 'three different pictures');
      assert.equal(new Set([shots['Whole series'], shots['Season 1'], shots['Season 2']]).size, 3, 'and they look different on screen');
      const { cardFrames, frames } = await page.evaluate(() => ({ cardFrames: window.__cardFrames, frames: window.__frames }));
      assert.ok(frames > 30, `the frames were looked at (${frames})`);
      assert.equal(cardFrames, 0, 'the stand-in card was never to be seen between two pictures');
      // every picture of the header is a picture that arrived
      const broken = await page.evaluate(() => [...document.querySelectorAll('.dhead img')].filter((i) => !(i.complete && i.naturalWidth > 0)).length);
      assert.equal(broken, 0, 'no broken image');
    }));

  it('6. the description changes when the season has one of its own, and says where it is from when it has none', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      const seen = {};
      for (const season of [null, 1, 2, 3]) {
        if (season !== null) await choose(page, media.tide, season);
        seen[labelOf(season)] = await hero(page);
      }
      assert.equal(seen['Whole series'].description, TIDEWATER.overview);
      assert.equal(seen['Season 1'].description, S[1].overview);
      assert.equal(seen['Season 2'].description, S[2].overview);
      assert.equal(seen['Season 3'].description, TIDEWATER.overview, 'the series’ description stands in for a season that has none');
      assert.equal(seen['Season 3'].descriptionOrigin, 'series');
      assert.equal(seen['Season 3'].aboutOrigin, 'series');
      assert.equal(seen['Season 3'].about, 'About the series · Season 3 has no description of its own');
    }));

  it('7. the release date and the rating are the season’s own, one by one', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      assert.equal(seasonOf(d, 1).airDate, S[1].airDate);
      assert.equal(seasonOf(d, 2).airDate, S[2].airDate);
      assert.equal(seasonOf(d, 1).rating, S[1].rating);
      assert.equal(seasonOf(d, 2).rating, S[2].rating);
      await open(page, media.tide);
      const read = async (season) => {
        await choose(page, media.tide, season);
        return { h: await hero(page) };
      };
      const one = await read(1);
      const two = await read(2);
      assert.match(one.h.meta, /2018/);
      assert.match(one.h.meta, /7\.4 rating/);
      assert.equal(one.h.aired, 'Aired 3 Feb 2018');
      assert.match(two.h.meta, /2020/);
      assert.match(two.h.meta, /8\.6 rating/);
      assert.equal(two.h.aired, 'Aired 14 Nov 2020');
      assert.doesNotMatch(two.h.meta, /votes/, 'TMDB gives no vote count for a season, and none is made up');
    }));

  it('8. lists the episodes of the chosen season, and only those', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      // the whole series: every episode, a heading where each season starts
      const all = await episodeRows(page);
      assert.equal(all.length, TIDEWATER_LISTED);
      assert.deepEqual(await page.locator('.eps__season').allTextContents(), ['Season 1', 'Season 2', 'Season 3']);
      assert.equal(all.filter((e) => !e.absent).length, TIDEWATER_ON_DISK, 'the ones on the disk can be played; the others are only listed');

      for (const [season, spec] of [[1, S[1]], [2, S[2]], [3, S[3]]]) {
        await choose(page, media.tide, season);
        const rows = await episodeRows(page);
        assert.equal(rows.length, spec.listed, `Season ${season} lists ${spec.listed} episodes`);
        assert.deepEqual(rows.map((r) => r.num), Array.from({ length: spec.listed }, (_, i) => `S0${season}E0${i + 1}`));
        assert.deepEqual(rows.map((r) => !r.absent), Array.from({ length: spec.listed }, (_, i) => i < spec.onDisk), 'the first ones are on the disk');
        assert.ok(rows.every((r) => r.absent || r.play), 'every episode that is on the disk can be played');
        assert.equal(await page.locator('.eps__season').count(), 0, 'a heading is only for several seasons at once');
      }
      // an episode of the second season carries the provider’s own name for it
      await choose(page, media.tide, 2);
      assert.equal((await episodeRows(page))[0].title, 'Ice Watch 1');
      await choose(page, media.tide, 1);
      assert.equal((await episodeRows(page))[0].title, 'Keeper\'s Log 1');
    }));

  it('shows a season that is only announced as the series’ values, and says so in words', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      const s3 = seasonOf(d, 3);
      assert.ok(!s3.poster && !s3.overview && !s3.airDate && !s3.rating, 'the provider knows nothing of it');
      await open(page, media.tide);
      await choose(page, media.tide, 3);
      const h = await hero(page);
      assert.equal(h.poster, d.poster);
      assert.equal(h.posterOrigin, 'series');
      assert.equal(h.posterPill, 'Series poster');
      assert.deepEqual(h.tagged.sort(), ['rating', 'release year'], 'the year and the rating say they are the series’');
      assert.match(h.meta, /7\.9 rating/);
      assert.deepEqual([h.posterOrigin, h.descriptionOrigin, h.aboutOrigin], ['series', 'series', 'series'], 'the poster and the description are the series’, and say so');
      assert.equal(h.aired, null, 'no air date is made up');
      assert.deepEqual(await counters(page), { metadata: '4', local: '1', watched: '0', unwatched: '1' });
      // its episodes are listed the way the provider lists an announced season
      const rows = await episodeRows(page);
      assert.deepEqual(rows.map((r) => r.title), ['Episode 1', 'Episode 2', 'Episode 3', 'Episode 4']);
    }));

  it('9. switching seasons over and over stays right, and asks nobody for anything', (t) =>
    withPage(async (page) => {
      const d = await details(media.tide);
      const expectPoster = { null: d.poster, 1: seasonOf(d, 1).poster, 2: seasonOf(d, 2).poster, 3: d.poster };
      const expectText = { null: TIDEWATER.overview, 1: S[1].overview, 2: S[2].overview, 3: TIDEWATER.overview };
      await open(page, media.tide);
      const sent = recordCommands(page);
      const before = await lookups();
      const order = [1, 2, 3, null, 2, 1, 3, 2, null, 1, 2, 3, null, 3, 1, 2];
      let slowest = 0;
      for (const season of order) {
        // The page changes screens inside a React transition, which commits a frame or two after the click rather
        // than inside it: so the chip is not read in the same instant, but timed, in the page, from the click to
        // the frame in which it is on. Choosing a season has to answer at once as far as a person can tell.
        const ms = await page.evaluate(async (label) => {
          const find = () => [...document.querySelectorAll('.seasonchip')].find((c) => c.querySelector('.seasonchip__label')?.textContent?.trim() === label);
          const t0 = performance.now();
          find().click();
          while (find()?.getAttribute('aria-selected') !== 'true') {
            if (performance.now() - t0 > 2000) return -1;
            await new Promise((r) => requestAnimationFrame(r));
          }
          return performance.now() - t0;
        }, labelOf(season));
        assert.ok(ms >= 0, `${labelOf(season)}: the chip came on`);
        slowest = Math.max(slowest, ms);
        await onShow(page, media.tide, season);
        const h = await hero(page);
        assert.equal(h.poster, expectPoster[season], `${labelOf(season)}: poster`);
        assert.equal(h.description, expectText[season], `${labelOf(season)}: description`);
        const p = await counters(page);
        const stats = season == null ? d.stats : seasonOf(d, season).stats;
        assert.deepEqual(p, asCounters(stats), `${labelOf(season)}: counters`);
      }
      t.diagnostic(`the slowest chip came on ${Math.round(slowest)} ms after its click, over ${order.length} choices`);
      assert.ok(slowest < 400, `every chip came on within 400 ms of its click (the slowest took ${Math.round(slowest)} ms)`);
      assert.deepEqual(delta(before, await lookups()), {}, 'no provider was asked anything');
      assert.deepEqual(sent, [], 'the page sent nothing to the engine either: choosing a season only reads what is stored');
      // only one season is ever shown: exactly one chip is on
      assert.equal(await page.locator('.seasonchip[aria-selected="true"]').count(), 1);
    }));

  it('10. returns to the overall series from the bar, and opens a season from the series’ card', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      await open(page, media.tide, 2);
      await choose(page, media.tide, null);
      let h = await hero(page);
      assert.equal(h.scope, 'series');
      assert.equal(h.poster, d.poster);
      assert.equal(h.description, TIDEWATER.overview);
      assert.match(h.meta, /7\.9 rating/);
      assert.match(h.meta, /3,400 votes/);
      assert.equal(new URL(page.url()).hash, `#/media/${media.tide.id}`);
      assert.equal(await page.locator('.spanel--series').count(), 1, 'the series’ card is back');
      assert.deepEqual(await counters(page), asCounters(d.stats));
      assert.match(await page.locator('.dhead__actions').innerText(), /Mark all watched/);

      // a season's own page says which season its button marks; a season is opened from the series' card by its row
      await choose(page, media.tide, 3);
      assert.match(await page.locator('.dhead__actions').innerText(), /Mark whole season 3 watched/, 'what the button marks is said');
      await choose(page, media.tide, null);
      await page.getByRole('button', { name: 'Open Season 2' }).click();
      await onShow(page, media.tide, 2);
      assert.equal((await hero(page)).season, '2');
    }));

  it('keeps the chosen season in the address: reloading shows it again, and a strange address shows the whole series', () =>
    withPage(async (page) => {
      await open(page, media.tide, 2);
      await page.reload();
      await onShow(page, media.tide, 2);
      assert.equal(await chip(page, 'Season 2').getAttribute('aria-selected'), 'true');
      for (const bad of ['9', 'abc', '-1', '2.5', '']) {
        await page.goto(`${stack.base}/#/media/${media.tide.id}?season=${bad}`);
        await onShow(page, media.tide, null);
      }
      await page.goto(`${stack.base}/#/media/${media.tide.id}?season=0`);
      await onShow(page, media.tide, null); // there is no Specials season here
    }));

  it('keeps the history of the page short: choosing seasons does not add a step to go back through', () =>
    withPage(async (page) => {
      await page.goto(`${stack.base}/#/library`);
      await page.locator('.lib-head__title').waitFor();
      await page.goto(`${stack.base}/#${route(media.tide, null)}`);
      await onShow(page, media.tide, null);
      for (const season of [1, 2, 3, 1]) await choose(page, media.tide, season);
      await page.goBack();
      await page.locator('.lib-head__title').waitFor();
    }));

  it('opening another title shows its pictures at once: nothing of the title that was on show stays under them', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      await page.evaluate(() => {
        window.__underMax = 0;
        new MutationObserver(() => {
          window.__underMax = Math.max(window.__underMax, document.querySelectorAll('.swap__layer--under').length);
        }).observe(document.body, { subtree: true, childList: true });
      });
      for (const [m, season] of [[media.orchard, null], [media.club, null], [media.tide, 2], [media.orchard, 3], [media.tide, null]]) {
        await page.goto(`${stack.base}/#${route(m, season)}`);
        await onShow(page, m, season);
      }
      assert.equal(await page.evaluate(() => window.__underMax), 0, 'no picture of the title before was kept under the new one: only a season fades');
    }));

  it('reads from the keyboard: the arrow keys, Home and End move between the whole series and the seasons', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      await chip(page, 'Whole series').focus();
      await page.keyboard.press('ArrowRight');
      await onShow(page, media.tide, 1);
      await page.keyboard.press('ArrowRight');
      await onShow(page, media.tide, 2);
      await page.keyboard.press('End');
      await onShow(page, media.tide, 3);
      await page.keyboard.press('ArrowRight');
      await onShow(page, media.tide, null); // wraps round
      await page.keyboard.press('ArrowLeft');
      await onShow(page, media.tide, 3);
      await page.keyboard.press('Home');
      await onShow(page, media.tide, null);
      assert.equal(await page.locator('.seasonchip:focus').count(), 1, 'the focus follows the choice');
    }));

  it('moves nothing but opacity when a season is chosen: no blur, no scaling', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      const seen = await page.evaluate(async () => {
        const target = [...document.querySelectorAll('.seasonchip')].find((c) => c.querySelector('.seasonchip__label')?.textContent === 'Season 2');
        target.click();
        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
        const props = new Set();
        let count = 0;
        for (const a of document.getAnimations()) {
          const el = a.effect?.target;
          if (!(el instanceof Element) || !el.closest('.dhead, .sbody')) continue;
          if (!el.closest('.swap, .swap-in, .dhead__swap, .sbody__top, .eps')) continue;
          count += 1;
          if (a.transitionProperty) props.add(a.transitionProperty);
          else for (const k of a.effect.getKeyframes()) for (const p of Object.keys(k)) if (!['offset', 'easing', 'composite', 'computedOffset'].includes(p)) props.add(p);
        }
        const swapped = [...document.querySelectorAll('.swap__layer, .swap-in, .dhead__swap, .sbody__top, .eps, .dhead__poster, .dhead__art')];
        const blurred = swapped.filter((e) => {
          const cs = getComputedStyle(e);
          return /blur/.test(cs.filter) || /blur/.test(cs.backdropFilter ?? '');
        }).length;
        return { count, props: [...props], blurred };
      });
      assert.ok(seen.count > 0, 'something fades in (otherwise this checks nothing)');
      assert.deepEqual(seen.props, ['opacity'], 'only opacity is animated');
      assert.equal(seen.blurred, 0, 'no blur on anything that is swapped');
    }));

  it('makes the chosen season plain to see: a filled chip with a mark of its own, so colour is not all there is', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      for (const season of [null, 1, 2, 3]) {
        await choose(page, media.tide, season);
        const looks = await page.locator('.seasonchip').evaluateAll((els) =>
          els.map((el) => {
            const cs = getComputedStyle(el);
            const mark = getComputedStyle(el, '::before');
            return {
              label: el.querySelector('.seasonchip__label').textContent,
              on: el.getAttribute('aria-selected') === 'true',
              fill: cs.backgroundColor,
              border: cs.borderTopColor,
              text: cs.color,
              hasDot: mark.content !== 'none' && mark.display !== 'none',
              hasIcon: !!el.querySelector('svg'),
            };
          }),
        );
        const on = looks.filter((l) => l.on);
        const off = looks.filter((l) => !l.on);
        assert.equal(on.length, 1, `${labelOf(season)}: exactly one chip is on`);
        assert.equal(on[0].label, labelOf(season));
        for (const other of off) {
          assert.notEqual(on[0].fill, other.fill, `${labelOf(season)}: the fill of the chosen chip differs from ${other.label}`);
          assert.notEqual(on[0].border, other.border, `${labelOf(season)}: and so does its border`);
          assert.notEqual(on[0].text, other.text, `${labelOf(season)}: and its text`);
        }
        assert.ok(on[0].hasDot || on[0].hasIcon, `${labelOf(season)}: the chosen chip has a mark, apart from its colours`);
        assert.ok(off.every((l) => !l.hasDot), 'no other chip has the mark');
      }
    }));

  it('keeps the series’ backdrop behind every season, because TMDB has none for a season and none is made up', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      assert.ok(d.backdrop, 'the series has a backdrop');
      assert.ok(d.seasons.every((s) => !s.backdrop), 'no season has a backdrop of its own');
      await open(page, media.tide);
      for (const season of [null, 1, 2, 3, null]) {
        await choose(page, media.tide, season);
        assert.equal(artKey(await attrOf(page, '.dhead__art .swap__layer--over img', 'src')), d.backdrop, `${labelOf(season)}: the series’ backdrop`);
      }
    }));
});

// ---- watching changes the counters of the season and of the series, apart -------------------------------

describe('watching: the numbers of a season and of the series stay separate', () => {
  it('marks episodes watched in one season: that season and the series change, the others do not', () =>
    withPage(async (page) => {
      await open(page, media.tide, 1);
      // through the page: the first episode of Season 1
      await page.getByRole('button', { name: 'Mark S01E01 as watched' }).click();
      await waitFor(async () => (await counters(page)).watched === '1', { label: 'the Season 1 counters to follow' });
      // and through the engine: the second
      const eps = await episodesOfTitle(media.tide);
      const second = eps.find((e) => e.season === 1 && e.number === 2);
      await stack.api('episode_watched', { id: second.id, watched: true });

      // what the engine changed on its own reaches the page a moment later (the engine's announcements are
      // gathered for a little over a tenth of a second, so that a burst of them repaints the page once)
      await open(page, media.tide, 1);
      await waitFor(async () => (await counters(page)).watched === '2' && (await page.locator('.seasonchip__count').allTextContents())[0] === '2/8', { label: 'the page to show the second episode as well' });
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '2', unwatched: '2' });
      await choose(page, media.tide, 2);
      assert.deepEqual(await counters(page), { metadata: '5', local: '3', watched: '0', unwatched: '3' }, 'Season 2 is as it was');
      await choose(page, media.tide, null);
      assert.deepEqual(await counters(page), { metadata: '15', local: '8', watched: '2', unwatched: '6' });
      assert.deepEqual(await page.locator('.seasonchip__count').allTextContents(), ['2/8', '2/4', '0/3', '0/1']);
    }));

  it('the stored numbers agree with the page, season by season', async () => {
    const d = await details(media.tide);
    assert.deepEqual(d.seasons.map((s) => s.stats), [
      { metadata: 6, local: 4, watched: 2, unwatched: 2, watchedOffDisk: 0 },
      { metadata: 5, local: 3, watched: 0, unwatched: 3, watchedOffDisk: 0 },
      { metadata: 4, local: 1, watched: 0, unwatched: 1, watchedOffDisk: 0 },
    ]);
    assert.deepEqual(d.stats, { metadata: 15, local: 8, watched: 2, unwatched: 6, watchedOffDisk: 0 });
  });

  it('adds a title to the favorites from a season’s page, and stays on that season', () =>
    withPage(async (page) => {
      await open(page, media.tide, 2);
      const heart = page.getByRole('button', { name: /favorites$/ });
      assert.equal(await heart.getAttribute('aria-pressed'), 'false');
      await heart.click();
      await waitFor(async () => (await details(media.tide)).favorite === true, { label: 'the title to be a favorite' });
      await waitFor(async () => (await page.getByRole('button', { name: /favorites$/ }).getAttribute('aria-pressed')) === 'true', { label: 'the heart to fill' });
      assert.equal(await chip(page, 'Season 2').getAttribute('aria-selected'), 'true', 'still on Season 2');
      assert.equal((await hero(page)).season, '2');
      await page.getByRole('button', { name: /favorites$/ }).click();
      await waitFor(async () => (await details(media.tide)).favorite === false, { label: 'the title to be no favorite' });
    }));

  it('a season’s button says which season it marks, and is not the series-wide one', () =>
    withPage(async (page) => {
      await open(page, media.tide, 3);
      const label = await page.locator('.dhead__actions').innerText();
      assert.match(label, /Mark whole season 3 watched/);
      assert.doesNotMatch(label, /Mark all watched|whole series/);
    }));
});

// ---- playback is not touched by choosing a season -------------------------------------------------------

describe('playback is never touched by choosing a season', () => {
  it('an episode keeps playing while seasons are chosen, and no player command is sent', () =>
    withPage(async (page) => {
      const eps = (await episodesOfTitle(media.tide)).filter((e) => e.available);
      const playing = eps.find((e) => e.season === 1 && e.number === 3);
      await stack.api('player_open', { episodeId: playing.id, startAt: null });
      try {
        await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start', timeout: 15_000 });
        const before = await stack.api('player_snapshot');
        await open(page, media.tide);
        const sent = recordCommands(page);
        for (const season of [1, 2, 3, null, 2, 1]) await choose(page, media.tide, season);
        await sleep(600);
        const after = await stack.api('player_snapshot');
        assert.equal(after.state, 'playing', 'still playing');
        assert.equal(after.episodeId, playing.id, 'the same episode');
        assert.ok(after.position >= before.position, 'the position only moved on');
        assert.deepEqual(
          sent.filter((c) => /^player_(open|stop|command)$/.test(c)),
          [],
          'the page told the player nothing',
        );
      } finally {
        await stack.api('player_stop').catch(() => undefined);
      }
    }));

  it('the button that plays leads to the same episode whichever season is on show', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      const play = page.locator('.dhead__actions a.btn--primary');
      const wholeSeries = await play.getAttribute('href');
      assert.match(wholeSeries, /#\/watch\/\d+$/);
      for (const season of [1, 2, 3]) {
        await choose(page, media.tide, season);
        assert.equal(await page.locator('.dhead__actions a.btn--primary').getAttribute('href'), wholeSeries, `Season ${season}`);
      }
      // and it plays: from the season's page, on the engine's real player
      await page.locator('.dhead__actions a.btn--primary').click();
      await page.waitForURL(/#\/watch\/\d+$/);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start', timeout: 15_000 });
      const snapshot = await stack.api('player_snapshot');
      assert.equal(`#/watch/${snapshot.episodeId}`, wholeSeries.slice(wholeSeries.indexOf('#/watch')));
      await stack.api('player_stop');
    }));

  it('an episode of a chosen season plays from its row', () =>
    withPage(async (page) => {
      await open(page, media.tide, 2);
      const row = (await episodeRows(page)).find((r) => r.num === 'S02E02');
      assert.ok(row?.play, 'S02E02 is on the disk');
      await page.getByRole('link', { name: /^Play S02E02/ }).click();
      await page.waitForURL(/#\/watch\/\d+$/);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start', timeout: 15_000 });
      const eps = await episodesOfTitle(media.tide);
      assert.equal((await stack.api('player_snapshot')).episodeId, eps.find((e) => e.season === 2 && e.number === 2).id);
      await stack.api('player_stop');
    }));
});

// ---- tests 13 and 15: an anime whose seasons are entries of their own (AniList) -----------------------

describe('an anime whose seasons are entries of their own on AniList', () => {
  it('13. finds the seasons through the sequel links, each with its own entry’s details', async () => {
    const d = await details(media.orchard);
    assert.deepEqual(d.seasons.map((s) => s.season), [1, 2, 3]);
    assert.deepEqual(d.seasons.map((s) => s.externalId), ['9401', '9402', '9403']);
    assert.deepEqual(d.seasons.map((s) => s.sourceType), ['provider', 'sequel', 'sequel']);
    assert.ok(d.seasons.every((s) => s.provider === 'anilist'));
    assert.deepEqual(d.seasons.map((s) => s.rating), [8, 8.6, 7.8]);
    assert.deepEqual(d.seasons.map((s) => s.releaseYear), [2019, 2020, 2022]);
    assert.deepEqual(d.seasons.map((s) => s.stats.metadata), [12, 12, 13]);
    assert.deepEqual(d.seasons.map((s) => s.stats.local), [3, 2, 1]);
    assert.equal(new Set(d.seasons.map((s) => s.poster)).size, 3, 'a picture of its own for each');
    assert.equal(d.stats.metadata, 37, 'the series adds up its seasons: 12 + 12 + 13');
    assert.equal(d.stats.local, 6);
  });

  it('13. shows the second season with its own poster, description, date and score, and says where they are from', () =>
    withPage(async (page) => {
      const d = await details(media.orchard);
      await open(page, media.orchard);
      assert.deepEqual(await page.locator('.seasonchip__label').allTextContents(), ['Whole series', 'Season 1', 'Season 2', 'Season 3']);
      const whole = await hero(page);
      await choose(page, media.orchard, 2);
      const h = await hero(page);
      assert.equal(h.title, whole.title, 'the title of the series is the series’');
      assert.equal(h.description, ORCHARD[2].description);
      assert.equal(h.poster, seasonOf(d, 2).poster);
      assert.notEqual(h.poster, whole.poster);
      assert.match(h.meta, /8\.6 rating/);
      assert.match(h.meta, /2020/);
      assert.equal(h.aired, 'Aired 4 Oct 2020');
      assert.equal(seasonOf(d, 2).sourceType, 'sequel', 'found through the sequel links');
      assert.equal(seasonOf(d, 2).externalId, '9402');
      assert.deepEqual(await counters(page), { metadata: '12', local: '2', watched: '0', unwatched: '2' });
      assert.deepEqual(h.tagged, [], 'all its own');
      // the first season is the entry the series itself was matched to
      await choose(page, media.orchard, 1);
      assert.equal(seasonOf(d, 1).sourceType, 'provider');
      await choose(page, media.orchard, 3);
      assert.match((await hero(page)).meta, /7\.8 rating/);
      assert.equal((await hero(page)).description, ORCHARD[3].description);
      assert.deepEqual(await counters(page), { metadata: '13', local: '1', watched: '0', unwatched: '1' });
      // the whole series again, unchanged by all of that
      await choose(page, media.orchard, null);
      const back = await hero(page);
      assert.equal(back.description, whole.description);
      assert.equal(back.poster, whole.poster);
      assert.deepEqual(await counters(page), { metadata: '37', local: '6', watched: '0', unwatched: '6' });
    }));

  it('13. follows the season with its own backdrop too: the entry’s banner, kept apart from its poster', () =>
    withPage(async (page) => {
      const d = await details(media.orchard);
      assert.ok(d.seasons.every((s) => s.backdrop && s.poster && s.backdrop !== s.poster), 'a poster and a backdrop of its own, two pictures');
      assert.equal(new Set(d.seasons.map((s) => s.backdrop)).size, 3);
      await open(page, media.orchard);
      for (const season of [1, 2, 3, 2]) {
        await choose(page, media.orchard, season);
        assert.equal(artKey(await attrOf(page, '.dhead__art .swap__layer--over img', 'src')), seasonOf(d, season).backdrop, `Season ${season}: its backdrop`);
        assert.equal((await hero(page)).poster, seasonOf(d, season).poster, `Season ${season}: its poster`);
      }
    }));

  it('15. never makes a season of the OVA, the film or the spin-off', async () => {
    const d = await details(media.orchard);
    const ids = d.seasons.map((s) => s.externalId);
    for (const other of Object.values(ORCHARD_OTHERS)) assert.ok(!ids.includes(String(other.id)), `${other.title.english} is not a season`);
    assert.equal(d.seasons.length, 3, 'no fourth season, no specials');
    assert.equal(d.stats.metadata, 12 + 12 + 13, 'their episodes are not added to the series’');
    const seen = await lookups();
    assert.equal(seen['anilist details 9410'], undefined, 'the OVA was never fetched for the series');
    assert.equal(seen['anilist details 9412'], undefined, 'nor the spin-off');
    // the film is a title of its own, with no seasons
    const film = await details(media.film);
    assert.equal(film.category, 'anime-movie');
    assert.equal(film.seasons.length, 0);
    assert.ok(!d.seasons.some((s) => s.poster === film.poster), 'the film’s poster is not a season’s');
    assert.equal((await stack.api('media_episodes', { id: media.film.id })).filter((e) => e.available).length, 1);
    assert.equal(d.stats.local, 6, 'and its file is not counted among the series’ episodes');
  });

  it('15. shows no season bar for the film, and none of the series’ seasons names the film', () =>
    withPage(async (page) => {
      await open(page, media.film);
      assert.equal(await page.locator('.seasonbar').count(), 0);
      assert.equal(await page.locator('.spanel').count(), 0);
      await open(page, media.orchard);
      const names = await page.locator('.seasonchip__label').allTextContents();
      assert.deepEqual(names, ['Whole series', 'Season 1', 'Season 2', 'Season 3']);
      // what the person sees of the seasons (the bar, the panel, the episodes) never names them ...
      await choose(page, media.orchard, 2);
      const ofSeasons = [await page.locator('.seasonbar').innerText(), await page.locator('.sbody').innerText()].join('\n');
      for (const word of ['Night Bloom', 'Picnic', 'Little Lanterns']) assert.ok(!ofSeasons.includes(word), `the seasons do not mention ${word}`);
      // ... they are in the shelf of related titles, each saying how it relates, as titles of their own
      await choose(page, media.orchard, null);
      const related = page.locator('[aria-label$="in your library"]');
      const labels = await related.evaluateAll((els) => els.map((e) => ({ label: e.getAttribute('aria-label'), inSeasons: !!e.closest('.sbody, .seasonbar') })));
      const find = (word) => labels.find((l) => l.label.includes(word));
      assert.ok(find('Picnic Special')?.label.endsWith('not in your library'), 'the OVA is a related title that is not in the library');
      assert.ok(find('Little Lanterns')?.label.endsWith('not in your library'), 'so is the spin-off');
      assert.ok(labels.length >= 2 && labels.every((l) => !l.inSeasons), 'none of them is among the seasons');
      // the film follows the second season on AniList, and is no season either: it is the title of its own it was matched as
      assert.ok(!find('Night Bloom'), 'the film hangs off the second season, not the series’ own entry, so the series’ shelf does not list it');
      await page.goto(`${stack.base}/#/media/${media.film.id}`);
      await page.locator('.dhead__title', { hasText: 'Night Bloom' }).waitFor();
      assert.equal(await page.locator('.seasonbar').count(), 0, 'and it has no seasons');
    }));

  it('says what is not a season: a season command on a title that is not an anime is refused', async () => {
    await assert.rejects(stack.api('season_match_set', { mediaId: media.tide.id, season: 2, externalId: '9422' }), (e) => e.code === 'invalid_input');
    await assert.rejects(stack.api('season_match_candidates', { mediaId: media.tide.id, season: 2, query: 'Tidewater' }), (e) => e.code === 'invalid_input');
  });
});

// ---- test 14: an anime whose provider knows nothing of its seasons --------------------------------------

describe('an anime whose provider offers no separate details for its seasons', () => {
  it('14. has seasons from the files alone, and borrows everything from the series, in words', () =>
    withPage(async (page) => {
      const d = await details(media.club);
      assert.deepEqual(d.seasons.map((s) => s.season), [1, 2]);
      assert.ok(d.seasons.every((s) => s.provider === null && !s.poster && !s.overview), 'no details of their own');
      await open(page, media.club);
      await choose(page, media.club, 2);
      const h = await hero(page);
      assert.equal(seasonOf(d, 2).provider, null, 'the provider has no entry for this season');
      assert.equal(h.poster, d.poster, 'the series’ poster, never a broken one');
      assert.equal(h.posterOrigin, 'series');
      assert.equal(h.posterPill, 'Series poster');
      assert.equal(h.description, d.description);
      assert.equal(h.descriptionOrigin, 'series');
      assert.equal(h.about, 'About the series · Season 2 has no description of its own');
      assert.deepEqual(h.tagged.sort(), ['rating', 'release year']);
      assert.deepEqual([h.posterOrigin, h.descriptionOrigin, h.aboutOrigin], ['series', 'series', 'series']);
      assert.equal(h.aired, null);
      assert.deepEqual(await counters(page), { metadata: 'Unknown', local: '2', watched: '0', unwatched: '2' }, 'the provider lists no episodes for it, and that is said');
      assert.deepEqual(await seasonActions(page), ['Match this season…'], 'only a manual association can help here');
      const broken = await page.evaluate(() => [...document.querySelectorAll('.dhead img')].filter((i) => !(i.complete && i.naturalWidth > 0)).length);
      assert.equal(broken, 0);
    }));

  it('14. lets the person associate the season with an entry by hand, and only that season changes', () =>
    withPage(async (page) => {
      const before = await details(media.club);
      await open(page, media.club, 2);
      await page.getByRole('button', { name: 'Match this season…' }).click();
      const dialog = page.getByRole('dialog');
      await dialog.getByText('Choose the entry for Season 2').waitFor();
      const candidate = dialog.getByRole('radio').filter({ hasText: 'Paper Lantern Club 2nd Season' });
      await candidate.first().waitFor({ timeout: 20_000 });
      await candidate.first().click();
      await dialog.getByRole('button', { name: 'Use for Season 2' }).click();
      await page.locator('.toast', { hasText: 'Season 2 is now' }).waitFor();
      await dialog.waitFor({ state: 'detached' });

      // the page shows the entry's details, and says whose choice it is
      await waitFor(async () => seasonOf(await details(media.club), 2).sourceType === 'manual', { label: 'the season to be matched by hand' });
      await waitFor(async () => (await seasonActions(page)).includes('Use automatic matching'), { label: 'the page to offer taking the match back' });
      await faded(page);
      const h = await hero(page);
      const after = await details(media.club);
      assert.equal(seasonOf(after, 2).externalId, String(CLUB[2].id));
      assert.equal(seasonOf(after, 2).sourceType, 'manual');
      assert.equal(h.poster, seasonOf(after, 2).poster);
      assert.notEqual(h.poster, after.poster);
      assert.equal(h.description, CLUB[2].description);
      assert.match(h.meta, /7\.9 rating/);
      assert.match(h.meta, /2022/);
      assert.deepEqual(h.tagged, []);
      assert.equal(h.aired, 'Aired 2 Jul 2022');
      assert.deepEqual(await seasonActions(page), ['Refresh this season', 'Change this season’s match…', 'Use automatic matching']);

      // nothing else moved: the series, the other season, the files and what was watched
      assert.deepEqual({ ...after, seasons: undefined }, { ...before, seasons: undefined }, 'the series’ own details');
      assert.deepEqual(seasonOf(after, 1), seasonOf(before, 1), 'Season 1');
      assert.deepEqual(after.stats, before.stats);
      await choose(page, media.club, 1);
      assert.equal(seasonOf(await details(media.club), 1).provider, null, 'Season 1 still has nothing of its own');
    }));

  it('14. keeps the association through a refresh of the whole title, and lets it go when asked', () =>
    withPage(async (page) => {
      await stack.api('media_refresh', { mediaId: media.club.id, fields: null });
      let s2 = seasonOf(await details(media.club), 2);
      assert.equal(s2.sourceType, 'manual', 'a refresh does not undo a choice');
      assert.equal(s2.externalId, String(CLUB[2].id));

      await open(page, media.club, 2);
      await page.getByRole('button', { name: 'Use automatic matching' }).click();
      await page.locator('.toast', { hasText: 'uses automatic matching again' }).waitFor();
      await waitFor(async () => seasonOf(await details(media.club), 2).provider === null, { label: 'the season to have nothing of its own again' });
      s2 = seasonOf(await details(media.club), 2);
      assert.equal(s2.provider, null);
      assert.ok(!s2.poster);
      await waitFor(async () => (await hero(page)).posterOrigin === 'series', { label: 'the page to show the series’ poster again' });

      // and once more, by the engine this time: this is the state the later runs look for
      await stack.api('season_match_set', { mediaId: media.club.id, season: 2, externalId: String(CLUB[2].id) });
      s2 = seasonOf(await details(media.club), 2);
      assert.equal(s2.sourceType, 'manual');
      assert.equal(s2.rating, 7.9);
    }));

  it('keeps what was watched and which files belong to which season, through all of that', async () => {
    const eps = await episodesOfTitle(media.club);
    assert.deepEqual(
      eps.filter((e) => e.available).map((e) => `S${e.season}E${e.number}`),
      ['S1E1', 'S1E2', 'S2E1', 'S2E2'],
    );
    const d = await details(media.tide);
    assert.equal(d.stats.watched, 2, 'the two Tidewater episodes marked earlier are still watched');
  });
});

// ---- refreshing one season, and finding a new episode ---------------------------------------------------

describe('refreshing one season, and a new episode', () => {
  it('refreshing a season asks the provider for that season alone, and changes nothing else', () =>
    withPage(async (page) => {
      const before = await details(media.tide);
      const asked = await lookups();
      await open(page, media.tide, 2);
      await page.getByRole('button', { name: 'Refresh this season' }).click();
      await page.locator('.toast', { hasText: /Season 2 (refreshed|is already up to date)/ }).waitFor();
      const changed = delta(asked, await lookups());
      assert.equal(changed['tmdb /tv/9501/season/2'], 1, 'Season 2 was asked for, once');
      assert.equal(changed['tmdb /tv/9501/season/1'], undefined, 'Season 1 was not');
      assert.equal(changed['tmdb /tv/9501/season/3'], undefined, 'nor Season 3');
      assert.equal(changed['tmdb /tv/{id}'], undefined, 'nor the series itself');
      assert.ok(!Object.keys(changed).some((k) => k.startsWith('anilist')), 'AniList was not asked');

      const after = await details(media.tide);
      assert.deepEqual(seasonOf(after, 1), seasonOf(before, 1));
      assert.deepEqual(seasonOf(after, 3), seasonOf(before, 3));
      assert.deepEqual({ ...after, seasons: undefined }, { ...before, seasons: undefined }, 'the series is as it was');
      const second = { ...seasonOf(after, 2), metadataUpdatedAt: 0 };
      assert.deepEqual(second, { ...seasonOf(before, 2), metadataUpdatedAt: 0 }, 'Season 2 has the same details: the provider said the same');
      assert.ok(seasonOf(after, 2).metadataUpdatedAt >= seasonOf(before, 2).metadataUpdatedAt, 'and it says when it was last asked');
      assert.equal(after.stats.watched, before.stats.watched, 'what was watched is kept');
    }));

  it('refreshing an anime season asks about that season’s entry alone', () =>
    withPage(async (page) => {
      const before = await details(media.orchard);
      const asked = await lookups();
      await open(page, media.orchard, 2);
      await page.getByRole('button', { name: 'Refresh this season' }).click();
      await page.locator('.toast', { hasText: /Season 2 (refreshed|is already up to date)/ }).waitFor();
      const changed = delta(asked, await lookups());
      assert.equal(changed['anilist details 9402'], 1);
      assert.equal(changed['anilist details 9401'], undefined);
      assert.equal(changed['anilist details 9403'], undefined);
      const after = await details(media.orchard);
      assert.deepEqual(seasonOf(after, 1), seasonOf(before, 1));
      assert.deepEqual(seasonOf(after, 3), seasonOf(before, 3));
      assert.equal(after.title, before.title);
      assert.equal(after.stats.metadata, 37);
    }));

  it('11. finds a new episode of a season and puts it in that season, with its details left alone', () =>
    withPage(async (page) => {
      const before = await details(media.tide);
      writeVideo(clips, path.join(stack.library, 'Tidewater Signals (2018),series', 'Season 2', 'Tidewater Signals S02E04.mkv'));
      await rescan();
      await waitFor(async () => seasonOf(await details(media.tide), 2).stats.local === 4, { label: 'the new file to be a fourth episode of Season 2' });
      const after = await details(media.tide);
      assert.deepEqual(seasonOf(after, 2).stats, { metadata: 5, local: 4, watched: 0, unwatched: 4, watchedOffDisk: 0 });
      assert.deepEqual(seasonOf(after, 1).stats, seasonOf(before, 1).stats);
      assert.deepEqual(seasonOf(after, 3).stats, seasonOf(before, 3).stats);
      assert.deepEqual({ ...seasonOf(after, 2), stats: null }, { ...seasonOf(before, 2), stats: null }, 'Season 2’s own details did not move');
      assert.equal(after.poster, before.poster);
      assert.equal(after.stats.local, before.stats.local + 1);
      assert.equal(after.stats.watched, before.stats.watched, 'what was watched is kept');
      assert.equal((await stack.api('library_list', { query: { limit: 50 } })).items.length, 4, 'no title was added');

      await open(page, media.tide, 2);
      assert.deepEqual(await counters(page), { metadata: '5', local: '4', watched: '0', unwatched: '4' });
      const rows = await episodeRows(page);
      assert.equal(rows.length, 5);
      assert.deepEqual(rows.map((r) => !r.absent), [true, true, true, true, false]);
      assert.equal(rows[3].title, 'Ice Watch 4', 'the provider’s name for it, from what was stored');
    }));
});

// ---- layout ---------------------------------------------------------------------------------------------

describe('the season screens fit the window', () => {
  for (const width of [1440, 860, 420]) {
    it(`keep every text inside its box at ${width}px wide, with no sideways scroll`, async () => {
      const page = await newPage(browser, { width, height: 900 });
      const failures = [];
      try {
        const pages = [
          ['series', media.tide, null],
          ['season with a name', media.tide, 2],
          ['announced season', media.tide, 3],
          ['anime season', media.orchard, 2],
          ['borrowed season', media.club, 1],
        ];
        for (const [name, m, season] of pages) {
          await open(page, m, season);
          await page.evaluate(() => document.fonts?.ready).catch(() => undefined);
          await sleep(250);
          failures.push(...(await auditPage(page, { label: `[${name} @${width}]` })));
          const wide = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
          if (wide) failures.push(`[${name} @${width}] the page scrolls sideways`);
        }
        noPageProblems(page);
      } finally {
        await page.context().close();
      }
      assert.deepEqual(failures, []);
    });
  }
});

// ---- the second run: closed and opened again, with the network ------------------------------------------

/** What the engine stores about a title that the later runs must find again, as it was. */
async function snapshot(m) {
  return { details: await details(m), episodes: await episodesOfTitle(m) };
}

describe('closed and opened again', () => {
  before(async () => {
    known.tide = await snapshot(media.tide);
    known.orchard = await snapshot(media.orchard);
    known.club = await snapshot(media.club);
    known.film = await snapshot(media.film);
    known.library = (await stack.api('library_list', { query: { limit: 50 } })).items.map((i) => [i.id, i.title]);
    const demo = stack.demo;
    await stack.stop({ keep: true });
    stack = await startStack({ port: 5201, mockPort: 4201, args: ['--empty'], demo });
  });

  it('11. keeps every season’s details exactly as they were', async () => {
    for (const name of ['tide', 'orchard', 'club', 'film']) {
      const now = await snapshot(media[name]);
      assert.deepEqual(now.details, known[name].details, `${name}: details and seasons`);
      assert.deepEqual(now.episodes, known[name].episodes, `${name}: episodes`);
    }
    assert.deepEqual((await stack.api('library_list', { query: { limit: 50 } })).items.map((i) => [i.id, i.title]), known.library, 'no title was added or lost');
  });

  it('11. shows the saved season pages without asking a provider anything', () =>
    withPage(async (page) => {
      for (const [m, season] of [[media.tide, null], [media.tide, 1], [media.tide, 2], [media.tide, 3], [media.orchard, 2], [media.orchard, 3], [media.club, 2], [media.club, 1]]) {
        await open(page, m, season);
        const d = known[m === media.tide ? 'tide' : m === media.orchard ? 'orchard' : 'club'].details;
        const h = await hero(page);
        const s = season == null ? null : seasonOf(d, season);
        assert.equal(h.poster, s?.poster || d.poster, `${m.title} ${labelOf(season)}: poster`);
        assert.deepEqual(await counters(page), asCounters(s ? s.stats : d.stats), `${m.title} ${labelOf(season)}: counters`);
        const loaded = await page.evaluate(() => [...document.querySelectorAll('.dhead img')].every((i) => i.complete && i.naturalWidth > 0));
        assert.ok(loaded, `${m.title} ${labelOf(season)}: the pictures came from the saved copies`);
      }
      await sleep(1500);
      assert.deepEqual(await lookups(), {}, 'the fake providers were not asked about a title, a season or a picture');
    }));

  it('11. shows the second season’s own pictures and text, as before', () =>
    withPage(async (page) => {
      await open(page, media.tide, 2);
      const h = await hero(page);
      assert.equal(h.seasonName, 'The Long Winter');
      assert.equal(h.description, S[2].overview);
      assert.match(h.meta, /8\.6 rating/);
      assert.equal(h.poster, seasonOf(known.tide.details, 2).poster);
    }));

  it('14. still has the season the person associated by hand', () =>
    withPage(async (page) => {
      await open(page, media.club, 2);
      const s2 = seasonOf(known.club.details, 2);
      assert.equal(s2.sourceType, 'manual');
      assert.equal(s2.externalId, '9422');
      assert.deepEqual(await seasonActions(page), ['Refresh this season', 'Change this season’s match…', 'Use automatic matching']);
      assert.equal((await hero(page)).description, CLUB[2].description);
    }));
});

// ---- the third run: no network at all -------------------------------------------------------------------

describe('closed and opened again, with no network', () => {
  const OFFLINE_NOISE = [/Failed to load resource/];
  before(async () => {
    const demo = stack.demo;
    await stack.stop({ keep: true });
    stack = await startStack({ port: 5202, mockPort: 4202, args: ['--empty', '--no-mock'], demo });
    await waitFor(async () => (await stack.api('connectivity_get')).online === false, { timeout: 30_000, label: 'the engine to notice it is offline' });
  });

  it('12. shows every season from what was saved, pictures included', () =>
    withPage(
      async (page) => {
        for (const [m, season, key] of [[media.tide, null, 'tide'], [media.tide, 1, 'tide'], [media.tide, 2, 'tide'], [media.tide, 3, 'tide'], [media.orchard, 2, 'orchard'], [media.orchard, 3, 'orchard'], [media.club, 2, 'club']]) {
          await open(page, m, season);
          const d = known[key].details;
          const s = season == null ? null : seasonOf(d, season);
          const h = await hero(page);
          assert.equal(h.poster, s?.poster || d.poster, `${m.title} ${labelOf(season)}: poster`);
          assert.deepEqual(await counters(page), asCounters(s ? s.stats : d.stats), `${m.title} ${labelOf(season)}: counters`);
          assert.equal(await page.locator('.status-chip--offline').count(), 1, 'the page says it is offline, quietly');
          const loaded = await page.evaluate(() => [...document.querySelectorAll('.dhead img')].every((i) => i.complete && i.naturalWidth > 0));
          assert.ok(loaded, `${m.title} ${labelOf(season)}: the saved pictures show`);
        }
        await open(page, media.tide, 2);
        const h = await hero(page);
        assert.equal(h.seasonName, 'The Long Winter');
        assert.equal(h.description, S[2].overview);
        assert.match(h.meta, /8\.6 rating/);
        assert.equal(h.aired, 'Aired 14 Nov 2020');
      },
      { allow: OFFLINE_NOISE },
    ));

  it('12. lets seasons be chosen over and over with no network, like any other time', () =>
    withPage(
      async (page) => {
        await open(page, media.tide);
        const sent = recordCommands(page);
        for (const season of [1, 2, 3, null, 3, 2, 1, null]) await choose(page, media.tide, season);
        assert.deepEqual(sent, []);
      },
      { allow: OFFLINE_NOISE },
    ));

  it('12. says plainly that a season cannot be refreshed now, and keeps what it has', () =>
    withPage(
      async (page) => {
        await open(page, media.tide, 2);
        await page.getByRole('button', { name: 'Refresh this season' }).click();
        await page.locator('.toast', { hasText: 'That did not work' }).waitFor({ timeout: 20_000 });
        await sleep(300);
        const after = await details(media.tide);
        assert.deepEqual(after, known.tide.details, 'nothing was lost, nothing was made up');
        const h = await hero(page);
        assert.equal(h.description, S[2].overview);
        assert.equal(h.poster, seasonOf(known.tide.details, 2).poster);
      },
      { allow: OFFLINE_NOISE },
    ));

  it('14. still has the season associated by hand, and a new local file still joins its season', () =>
    withPage(
      async (page) => {
        const s2 = seasonOf(await details(media.club), 2);
        assert.equal(s2.sourceType, 'manual');
        assert.equal(s2.externalId, String(CLUB[2].id));
        await open(page, media.club, 2);
        assert.deepEqual(await seasonActions(page), ['Refresh this season', 'Change this season’s match…', 'Use automatic matching']);
        // a file added now is found and put in its season; the season's details stay as they were
        mkdirSync(path.join(stack.library, 'Paper Lantern Club,anime', 'Season 2'), { recursive: true });
        writeVideo(clips, path.join(stack.library, 'Paper Lantern Club,anime', 'Season 2', 'Paper Lantern Club S02E03.mkv'));
        await rescan();
        await waitFor(async () => seasonOf(await details(media.club), 2).stats.local === 3, { label: 'the new file to join Season 2' });
        const after = seasonOf(await details(media.club), 2);
        assert.equal(after.sourceType, 'manual');
        assert.equal(after.poster, s2.poster);
        assert.equal(after.rating, s2.rating);
        assert.equal(seasonOf(await details(media.club), 1).stats.local, 2);
      },
      { allow: OFFLINE_NOISE },
    ));
});
