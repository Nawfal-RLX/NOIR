// What the details page does with a series and its seasons, in a real browser against the fake providers:
//
//   1. the card of numbers belongs to the whole series: a season's page has none
//   2. the two season buttons ("Refresh this season", "Change this season's match...") end the season's page
//   3. a season's "mark watched" button marks that season and no other; the whole series' button marks all
//   4. an episode can be marked watched with no file on the disk, and the mark outlives everything
//   5. each episode shows its own TMDB score, and nothing at all when it has none
//   6. the technical details are in the development log, never on the page
//
// Every provider here is a fake that lives on this computer (scripts/mock-providers.mjs): nothing is asked of
// TMDB or AniList, and what these tests show says nothing about how the real services answer. What is checked
// is what the person sees (the page, in a real browser) and what the engine stores (its own commands), side
// by side, so that the two cannot drift apart unnoticed.
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { TIDEWATER, TIDEWATER_EPISODE_SCORES, extraCatalog, extraLibrary } from '../fixtures/seasons.mjs';
import { auditPage } from './layoutAudit.mjs';
import { launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

const scratch = mkdtempSync(path.join(tmpdir(), 'noir-episodes-'));
const catalogFile = path.join(scratch, 'catalog.json');
writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
// the fake providers read this when they start (scripts/mock-providers.mjs)
process.env.MOCK_CATALOG_EXTRA = catalogFile;

const PORTS = { port: 5203, mockPort: 4203 };
let stack;
let browser;
let clips;
const media = {};

const pad = (n) => String(n).padStart(2, '0');
const code = (season, number) => `S${pad(season)}E${pad(number)}`;
const details = (m) => stack.api('media_details', { id: m.id });
const seasonOf = (d, n) => d.seasons.find((s) => s.season === n);
const episodesOf = async (m) => (await stack.api('media_episodes', { id: m.id })).sort((a, b) => a.season - b.season || a.number - b.number);
const episodeOf = async (m, season, number) => (await episodesOf(m)).find((e) => e.season === season && e.number === number);
/** `{ S01E01: true, ... }`: what the engine says is watched. */
const marksOf = async (m) => Object.fromEntries((await episodesOf(m)).map((e) => [code(e.season, e.number), e.progress.watched]));
/** What the engine stores about watching, per episode, for one season: to see that a season was left alone. */
const progressOfSeason = async (m, season) => (await episodesOf(m)).filter((e) => e.season === season).map((e) => ({ code: code(e.season, e.number), ...e.progress }));
const clearMarks = (m) => stack.api('media_watched', { id: m.id, watched: false, season: null });

// ---- the fake providers' counters ----------------------------------------------------------------------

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

const route = (m, season) => `/media/${m.id}${season == null ? '' : `?season=${season}`}`;
const labelOf = (season) => (season == null ? 'Whole series' : `Season ${season}`);
const faded = (page) => waitFor(async () => (await page.locator('.swap__layer--under').count()) === 0, { timeout: 8000, label: 'the cross-fade to finish' });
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
  return { metadata: m[5] ?? 'Unknown', local: m[1], watched: String(Number(m[2]) + Number(m[3] ?? 0)), unwatched: m[4], onDiskWatched: m[2], offDiskWatched: m[3] ?? '0' };
}
/** The numbers of what is on show: the whole series says them in its card, a season through its chip. */
async function counters(page) {
  if ((await attrOf(page, '.sbody', 'data-scope')) === 'season') {
    const { metadata, local, watched, unwatched } = numbersOfChip(await attrOf(page, '.seasonchip[aria-selected="true"]', 'title'));
    return { metadata, local, watched, unwatched };
  }
  const out = {};
  for (const k of ['metadata', 'local', 'watched', 'unwatched']) out[k] = await textOf(page, `.spanel--series [data-block="series"] [data-counter="${k}"]`);
  return out;
}
const asCounters = (s) => ({ metadata: s.metadata == null ? 'Unknown' : String(s.metadata), local: String(s.local), watched: String((s.watched ?? 0) + (s.watchedOffDisk ?? 0)), unwatched: String(s.unwatched) });
const seasonActions = (page) => page.locator('.sactions__row button').allTextContents();

async function rows(page) {
  return page.locator('.eps .ep').evaluateAll((lis) =>
    lis.map((li) => ({
      num: li.querySelector('.ep__num')?.textContent?.trim() ?? null,
      rating: li.querySelector('.ep__rating')?.getAttribute('data-rating') ?? null,
      ratingText: li.querySelector('.ep__rating')?.textContent?.trim() ?? null,
      text: li.textContent ?? '',
      watched: li.getAttribute('data-watched') === 'true',
      onDisk: li.getAttribute('data-on-disk') === 'true',
      absent: li.classList.contains('ep--absent'),
    })),
  );
}
const ratingsOnPage = async (page) => Object.fromEntries((await rows(page)).map((r) => [r.num, r.rating]));
const rowOf = (page, label) => page.locator('.eps .ep').filter({ has: page.locator('.ep__num', { hasText: new RegExp(`^${label}$`) }) });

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
/** Closes the application and opens it again on what it learned, the way a person would. */
async function restart(args) {
  const demo = stack.demo;
  await stack.stop({ keep: true });
  stack = await startStack({ ...PORTS, args, demo });
  if (!args.includes('--no-mock')) await waitFor(async () => (await stack.api('connectivity_get')).online === true, { timeout: 30_000, label: 'the engine to see the network' });
  else await waitFor(async () => (await stack.api('connectivity_get')).online === false, { timeout: 30_000, label: 'the engine to notice it is offline' });
}

/**
 * The score of each Tidewater Signals episode as the fake TMDB gives it (tests/fixtures/seasons.mjs), as the
 * page shows it: one decimal, or `null` where nobody has rated the episode. Changed by the refresh test.
 */
const expectedScores = {};
for (const [season, list] of Object.entries(TIDEWATER_EPISODE_SCORES)) {
  for (let n = 1; n <= TIDEWATER.seasons[season].listed; n += 1) {
    const score = list[n - 1] ?? null;
    expectedScores[code(Number(season), n)] = score ? score[0].toFixed(1) : null;
  }
}
const tideFileOf = (season, number) => path.join(stack.library, 'Tidewater Signals (2018),series', `Season ${season}`, `Tidewater Signals ${code(season, number)}.mkv`);

// ---- the library the tests start from -------------------------------------------------------------------

before(async () => {
  stack = await startStack({ ...PORTS, args: ['--empty'] });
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
  media.club = pick('Paper Lantern Club', (i) => /^Paper Lantern Club/.test(i.title));
  // the details of the seasons (and with them the scores of their episodes) are fetched in the background after a match
  await waitFor(
    async () => {
      const eps = await episodesOf(media.tide);
      const tide = await details(media.tide);
      return eps.find((e) => e.season === 1 && e.number === 1)?.rating === 8.7 && eps.find((e) => e.season === 2 && e.number === 4)?.rating === 9.4 && seasonOf(tide, 1)?.poster && seasonOf(tide, 2)?.poster;
    },
    { timeout: 60_000, label: 'the seasons of Tidewater Signals to be fetched' },
  );
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  rmSync(scratch, { recursive: true, force: true });
});

// ---- 2. the card of the whole series ---------------------------------------------------------------------

describe('the card of numbers is the whole series’', () => {
  it('shows the series’ own numbers, and the numbers of each season apart from them', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      const d = await details(media.tide);
      assert.equal(await page.locator('.spanel--series').count(), 1, 'the card is on the whole series');
      assert.deepEqual(await counters(page), asCounters(d.stats));
      assert.deepEqual(asCounters(d.stats), { metadata: '15', local: '8', watched: '0', unwatched: '8' });
      // the numbers of the series and the table of its seasons are two things, not one list
      const apart = await page.evaluate(() => {
        const series = document.querySelector('.spanel--series [data-block="series"]');
        const table = document.querySelector('.spanel--series .sbreak');
        return { series: !!series, table: !!table, nested: !!series && !!table && (series.contains(table) || table.contains(series)) };
      });
      assert.deepEqual(apart, { series: true, table: true, nested: false });
      const table = await page.locator('.sbreak tbody tr').evaluateAll((trs) =>
        trs.map((r) => {
          const cell = (k) => r.querySelector(`[data-cell="${k}"]`)?.textContent?.trim() ?? null;
          return { season: Number(r.getAttribute('data-season')), listed: cell('listed'), local: cell('local'), watched: cell('watched'), unwatched: cell('unwatched') };
        }),
      );
      assert.deepEqual(
        table.map((r) => r.season),
        d.seasons.map((s) => s.season),
      );
      for (const row of table) {
        const s = seasonOf(d, row.season);
        assert.equal(row.listed, String(s.stats.metadata), `Season ${row.season}: listed`);
        assert.equal(row.local, String(s.stats.local), `Season ${row.season}: on disk`);
        assert.equal(row.unwatched, String(s.stats.unwatched), `Season ${row.season}: to watch`);
        assert.match(row.watched, new RegExp(`^${s.stats.watched + (s.stats.watchedOffDisk ?? 0)}\\b`), `Season ${row.season}: watched`);
      }
      assert.equal(await page.locator('.stats--season').count(), 0, 'no card of one season');
    }));

  it('has no card on a season: its page is the poster, the description, the information and the episodes', () =>
    withPage(async (page) => {
      for (const [m, season, listed] of [[media.tide, 1, 6], [media.tide, 2, 5], [media.tide, 3, 4], [media.orchard, 2, null], [media.club, 2, null]]) {
        await open(page, m, season);
        const where = `${m.title} season ${season}`;
        assert.equal(await page.locator('.spanel').count(), 0, `${where}: no card`);
        assert.equal(await page.locator('.sbody [data-counter]').count(), 0, `${where}: no counters in the page`);
        assert.equal(await page.locator('.sbreak').count(), 0, `${where}: no table of seasons`);
        assert.equal(await page.locator('.dhead__poster').count(), 1, `${where}: the poster`);
        assert.ok((await textOf(page, '.dhead__desc')) != null, `${where}: the description`);
        assert.ok((await page.locator('.dhead .meta-row').count()) > 0, `${where}: the information`);
        const n = await page.locator('.eps .ep').count();
        if (listed != null) assert.equal(n, listed, `${where}: every listed episode is in the list`);
        else assert.ok(n > 0, `${where}: the episodes`);
      }
    }));

  it('keeps the interface free of provider details: no entry numbers, no way a season was matched, no last check', () =>
    withPage(async (page) => {
      const forbidden = /entry\s*\d{3,}|\bAniList entry\b|last (checked|refreshed|fetched)|sequel link|match(ed)? state|external ?id|provider id/i;
      for (const [m, season] of [[media.tide, null], [media.tide, 2], [media.orchard, null], [media.orchard, 2], [media.club, 2]]) {
        await open(page, m, season);
        await sleep(200);
        const text = await page.evaluate(() => document.body.innerText);
        assert.doesNotMatch(text, forbidden, `${m.title} ${labelOf(season)}`);
      }
    }));
});

// ---- 2. the buttons of a season, at the end of its page -------------------------------------------------

describe('the buttons of a season are at the end of its page', () => {
  it('comes after the whole list of episodes, and nothing comes after it', () =>
    withPage(
      async (page) => {
        await open(page, media.tide, 2);
        const where = await page.evaluate(() => {
          const box = document.querySelector('.sactions');
          const eps = [...document.querySelectorAll('.eps .ep')];
          const last = eps[eps.length - 1];
          const after = (a, b) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
          const everything = [...document.querySelectorAll('.page *, main *')].filter((el) => el !== box && !box.contains(el) && !el.contains(box));
          return {
            there: !!box,
            afterLastEpisode: !!box && !!last && after(last, box),
            nothingAfter: everything.every((el) => !after(box, el) || box.contains(el)),
            inTheHead: !!document.querySelector('.dhead .sactions, .dhead__actions .sactions'),
          };
        });
        assert.deepEqual(where, { there: true, afterLastEpisode: true, nothingAfter: true, inTheHead: false });
        assert.deepEqual(await seasonActions(page), ['Refresh this season'], 'a TMDB season is only refreshed (its entries are not chosen by hand)');
        const head = await page.locator('.dhead__actions').innerText();
        assert.doesNotMatch(head, /Refresh this season|match/i, 'the head of the page has neither button');
      },
      { size: { width: 1366, height: 1000 } },
    ));

  it('is reached by scrolling to the end of a long page, and works there', () =>
    withPage(
      async (page) => {
        await open(page, media.tide, 1);
        const sent = recordCommands(page);
        const refresh = page.getByRole('button', { name: 'Refresh this season' });
        const below = await refresh.evaluate((el) => el.getBoundingClientRect().top > window.innerHeight);
        assert.ok(below, 'on a window this small the button is below the fold: it takes scrolling to reach it');
        await page.evaluate(() => {
          const scroller = document.querySelector('main.shell__content') ?? document.scrollingElement;
          scroller.scrollTo({ top: scroller.scrollHeight });
        });
        await waitFor(() => refresh.evaluate((el) => el.getBoundingClientRect().bottom <= window.innerHeight + 1), { label: 'the buttons to be in view at the end of the page' });
        const lastRow = await page.locator('.eps .ep').last().evaluate((el) => el.getBoundingClientRect().bottom);
        const buttons = await page.locator('.sactions').evaluate((el) => el.getBoundingClientRect().top);
        assert.ok(buttons > lastRow, 'below the last episode');
        assert.ok(await refresh.isEnabled(), 'enabled');
        const before = await lookups();
        await refresh.click();
        await waitFor(() => sent.includes('season_refresh'), { label: 'the refresh to be asked for' });
        await waitFor(async () => (await lookups())['tmdb /tv/9501/season/1'] > (before['tmdb /tv/9501/season/1'] ?? 0), { label: 'the provider to be asked for that season' });
        const asked = delta(before, await lookups());
        assert.deepEqual(Object.keys(asked).filter((k) => k.startsWith('tmdb /tv/9501/season/')), ['tmdb /tv/9501/season/1'], 'that season alone');
      },
      { size: { width: 1280, height: 560 } },
    ));

  it('offers an anime season both: asking again, and choosing its entry by hand', () =>
    withPage(async (page) => {
      await open(page, media.orchard, 2);
      assert.deepEqual(await seasonActions(page), ['Refresh this season', 'Change this season’s match…']);
      assert.equal(await page.locator('.dhead__actions').getByRole('button', { name: /Refresh this season|match/i }).count(), 0, 'neither is in the head of the page');
    }));

  it('is not on the whole series, and not on a season that is only the series’ own', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      assert.equal(await page.locator('.sactions').count(), 0);
      await open(page, media.tide, 3);
      assert.ok((await page.locator('.sactions').count()) <= 1);
    }));

  it('fits at every width without anything spilling over', async () => {
    const failures = [];
    for (const width of [1366, 1000, 640, 390]) {
      const page = await newPage(browser, { width, height: 900 });
      try {
        for (const [name, m, season] of [['season', media.tide, 2], ['series', media.tide, null], ['borrowed season', media.club, 1]]) {
          await open(page, m, season);
          await sleep(250);
          failures.push(...(await auditPage(page, { label: `[${name} @${width}]` })));
          const wide = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
          if (wide) failures.push(`[${name} @${width}] the page scrolls sideways`);
        }
        noPageProblems(page);
      } finally {
        await page.context().close();
      }
    }
    assert.deepEqual(failures, []);
  });
});

// ---- 2. the technical details, in the development log ----------------------------------------------------

describe('the technical details are for the development log', () => {
  const plain = (text) => text.replace(/\x1b\[[0-9;]*m/g, '');
  const linesOf = (what) => plain(stack.log()).split('\n').filter((l) => l.includes(what));

  it('are written once per view by a development build, as fields of one structured event', async () => {
    await stack.api('diagnostics_view', { id: media.tide.id, season: 2 });
    // the engine's output reaches this process a moment after the call
    await waitFor(() => linesOf('season on screen').length >= 1, { label: 'the season to be written to the log' });
    const seasonLines = linesOf('season on screen');
    assert.equal(seasonLines.length, 1, plain(stack.log()).slice(-2000));
    for (const field of [/media_id=\d+/, /season=2\b/, /provider="?tmdb"?/, /source="?provider"?/, /last_checked=/, /listed=5\b/, /on_disk=3\b/]) assert.match(seasonLines[0], field);
    await stack.api('diagnostics_view', { id: media.tide.id, season: 2 });
    await sleep(600);
    assert.equal(linesOf('season on screen').length, 1, 'the same view again writes nothing');

    await stack.api('diagnostics_view', { id: media.tide.id, season: null });
    await waitFor(() => linesOf('series on screen').length >= 1, { label: 'the series to be written to the log' });
    const series = linesOf('series on screen');
    assert.equal(series.length, 1);
    for (const field of [/media_id=\d+/, /scope="?series"?/, /provider="?tmdb"?/, /seasons=3\b/, /listed=15\b/, /on_disk=8\b/, /last_refresh=/]) assert.match(series[0], field);
  });

  it('are not asked for by the interface that is built for release: it sends no such command', () =>
    withPage(async (page) => {
      const sent = recordCommands(page);
      await open(page, media.tide, 2);
      await choose(page, media.tide, 1);
      await choose(page, media.tide, null);
      await sleep(500);
      assert.ok(!sent.includes('diagnostics_view'), `the page sent: ${[...new Set(sent)].join(', ')}`);
    }));
});

// ---- 3. marking watched by season ------------------------------------------------------------------------

describe('marking a season watched', () => {
  before(() => clearMarks(media.tide));

  it('says which season it marks, and marks that season alone', () =>
    withPage(async (page) => {
      // Season 1 has one episode seen already; Season 3 has none
      const first = await episodeOf(media.tide, 1, 1);
      await stack.api('episode_watched', { id: first.id, watched: true });
      const before1 = await progressOfSeason(media.tide, 1);
      const before3 = await progressOfSeason(media.tide, 3);
      const beforeOthers = await Promise.all([media.orchard, media.club].map(episodesOf));

      await open(page, media.tide, 2);
      const button = page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 watched' });
      await button.click();
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 unwatched' }).waitFor();

      const marks = await marksOf(media.tide);
      for (let n = 1; n <= 5; n += 1) assert.equal(marks[code(2, n)], true, `${code(2, n)} is watched`);
      assert.deepEqual(await progressOfSeason(media.tide, 1), before1, 'Season 1 is as it was');
      assert.deepEqual(await progressOfSeason(media.tide, 3), before3, 'Season 3 is as it was');
      assert.deepEqual(await Promise.all([media.orchard, media.club].map(episodesOf)), beforeOthers, 'no other title was touched');

      const d = await details(media.tide);
      assert.deepEqual(seasonOf(d, 2).stats, { metadata: 5, local: 3, watched: 3, unwatched: 0, watchedOffDisk: 2 });
      assert.deepEqual({ ...seasonOf(d, 1).stats }, { metadata: 6, local: 4, watched: 1, unwatched: 3, watchedOffDisk: 0 });
      assert.deepEqual({ ...seasonOf(d, 3).stats }, { metadata: 4, local: 1, watched: 0, unwatched: 1, watchedOffDisk: 0 });

      // the numbers on the page moved at once, in the right place
      assert.deepEqual(await counters(page), { metadata: '5', local: '3', watched: '5', unwatched: '0' });
      await choose(page, media.tide, 1);
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '1', unwatched: '3' }, 'Season 1 on the page');
      await choose(page, media.tide, 3);
      assert.deepEqual(await counters(page), { metadata: '4', local: '1', watched: '0', unwatched: '1' }, 'Season 3 on the page');
      await choose(page, media.tide, null);
      assert.deepEqual(await counters(page), { metadata: '15', local: '8', watched: '6', unwatched: '4' }, 'the series: 1 + 5 watched; 3 + 0 + 1 of the files on the disk still to watch');
    }));

  it('takes the mark away from that season alone', () =>
    withPage(async (page) => {
      const before1 = await progressOfSeason(media.tide, 1);
      const before3 = await progressOfSeason(media.tide, 3);
      await open(page, media.tide, 2);
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 unwatched' }).click();
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 watched' }).waitFor();
      const marks = await marksOf(media.tide);
      for (let n = 1; n <= 5; n += 1) assert.equal(marks[code(2, n)], false, `${code(2, n)} is not watched`);
      assert.deepEqual(await progressOfSeason(media.tide, 1), before1);
      assert.deepEqual(await progressOfSeason(media.tide, 3), before3);
      assert.equal(marks[code(1, 1)], true, 'what was watched in Season 1 still is');
      assert.deepEqual(await counters(page), { metadata: '5', local: '3', watched: '0', unwatched: '3' });
    }));

  it('changes nothing in another season when the person moves on before the answer comes', () =>
    withPage(async (page) => {
      const before1 = await progressOfSeason(media.tide, 1);
      const before3 = await progressOfSeason(media.tide, 3);
      await open(page, media.tide, 2);
      // click, and at once go to Season 1 and then Season 3
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 watched' }).click();
      await chip(page, 'Season 1').click();
      await chip(page, 'Season 3').click();
      await onShow(page, media.tide, 3);
      await waitFor(async () => (await marksOf(media.tide))[code(2, 5)] === true, { label: 'Season 2 to be marked' });
      await sleep(600);
      const marks = await marksOf(media.tide);
      for (let n = 1; n <= 5; n += 1) assert.equal(marks[code(2, n)], true);
      assert.deepEqual(await progressOfSeason(media.tide, 1), before1, 'Season 1 is as it was');
      assert.deepEqual(await progressOfSeason(media.tide, 3), before3, 'Season 3 is as it was');
      // and what the page shows of the season it is on is that season's own
      assert.deepEqual(await counters(page), { metadata: '4', local: '1', watched: '0', unwatched: '1' });
      assert.match(await page.locator('.dhead__actions').innerText(), /Mark whole season 3 watched/);
      await choose(page, media.tide, 1);
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '1', unwatched: '3' });
      await choose(page, media.tide, 2);
      assert.deepEqual(await counters(page), { metadata: '5', local: '3', watched: '5', unwatched: '0' });
    }));

  it('leaves playback history alone, and the person’s place in an episode that was half watched', async () => {
    const eps = await episodesOf(media.tide);
    const half = eps.find((e) => e.season === 3 && e.number === 1);
    assert.equal(half.progress.watched, false);
    const history = async () => JSON.stringify(await stack.api('history_list', { limit: 200 }).catch(() => null));
    const before = await history();
    await withPage(async (page) => {
      await open(page, media.tide, 1);
      const button = page.locator('.dhead__actions').getByRole('button', { name: /^Mark whole season 1 (un)?watched$/ });
      await button.click();
      await waitFor(async () => (await marksOf(media.tide))[code(1, 6)] === true, { label: 'Season 1 to be marked' });
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 1 unwatched' }).click();
      await waitFor(async () => (await marksOf(media.tide))[code(1, 6)] === false, { label: 'Season 1 to be unmarked' });
    });
    assert.equal(await history(), before, 'the viewing history is the same');
    const after = await episodeOf(media.tide, 3, 1);
    assert.deepEqual(after.progress, half.progress, 'an episode of another season keeps its place');
  });

  it('is the whole series’ button that marks every season', () =>
    withPage(async (page) => {
      await clearMarks(media.tide);
      await open(page, media.tide);
      assert.match(await page.locator('.dhead__actions').innerText(), /Mark all watched/);
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark all watched' }).click();
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark all unwatched' }).waitFor();
      const marks = await marksOf(media.tide);
      assert.equal(Object.keys(marks).length, 15);
      assert.ok(Object.values(marks).every(Boolean), `every season is marked: ${JSON.stringify(marks)}`);
      const d = await details(media.tide);
      assert.deepEqual(d.stats, { metadata: 15, local: 8, watched: 8, unwatched: 0, watchedOffDisk: 7 });
      assert.deepEqual(await counters(page), { metadata: '15', local: '8', watched: '15', unwatched: '0' });
      const table = await page.locator('.sbreak tbody tr').evaluateAll((trs) => trs.map((r) => [r.getAttribute('data-season'), r.querySelector('[data-cell="unwatched"]')?.textContent?.trim()]));
      assert.deepEqual(table, [['1', '0'], ['2', '0'], ['3', '0']]);
      // other titles are not part of it
      assert.ok((await episodesOf(media.orchard)).every((e) => !e.progress.watched));
      assert.ok((await episodesOf(media.club)).every((e) => !e.progress.watched));

      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark all unwatched' }).click();
      await page.locator('.dhead__actions').getByRole('button', { name: 'Mark all watched' }).waitFor();
      assert.ok(Object.values(await marksOf(media.tide)).every((w) => !w));
      assert.deepEqual(await counters(page), { metadata: '15', local: '8', watched: '0', unwatched: '8' });
    }));
});

// ---- 4. watching an episode is not about its file --------------------------------------------------------

describe('an episode with no file can be watched', () => {
  before(() => clearMarks(media.tide));

  it('has a watched button that works, and counts the episode apart from the files on the disk', () =>
    withPage(async (page) => {
      const missing = await episodeOf(media.tide, 1, 5);
      assert.equal(missing.available, false, 'S01E05 has no file');
      assert.equal(missing.fileCount, 0);
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E05');
      assert.equal(await row.getAttribute('data-on-disk'), 'false');
      const button = row.getByRole('button', { name: 'Mark S01E05 as watched' });
      assert.ok(await button.isEnabled(), 'the button is on');
      await button.click();
      await row.getByRole('button', { name: 'Mark S01E05 as not watched' }).waitFor();
      assert.equal(await row.getAttribute('data-watched'), 'true');
      assert.match(await row.innerText(), /Watched/, 'the row says it was watched');
      assert.match(await row.innerText(), /Not on your disk/, 'and that the file is not here');

      const stored = await episodeOf(media.tide, 1, 5);
      assert.equal(stored.progress.watched, true);
      assert.equal(stored.available, false, 'marking it did not make it appear on the disk');
      assert.equal(stored.fileCount, 0);

      const d = await details(media.tide);
      assert.deepEqual(seasonOf(d, 1).stats, { metadata: 6, local: 4, watched: 0, unwatched: 4, watchedOffDisk: 1 });
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '1', unwatched: '4' }, 'one watched; the four on the disk are still to watch');
      await choose(page, media.tide, null);
      assert.deepEqual(await counters(page), { metadata: '15', local: '8', watched: '1', unwatched: '8' });
      assert.match(await textOf(page, '.spanel--series [data-counter-note="watched"]'), /0 on disk, 1 without a file/);
    }));

  it('takes the mark away again when asked, with the same button', () =>
    withPage(async (page) => {
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E06');
      await row.getByRole('button', { name: 'Mark S01E06 as watched' }).click();
      await row.getByRole('button', { name: 'Mark S01E06 as not watched' }).waitFor();
      assert.equal((await episodeOf(media.tide, 1, 6)).progress.watched, true);
      await row.getByRole('button', { name: 'Mark S01E06 as not watched' }).click();
      await row.getByRole('button', { name: 'Mark S01E06 as watched' }).waitFor();
      assert.equal((await episodeOf(media.tide, 1, 6)).progress.watched, false);
      assert.equal((await episodeOf(media.tide, 1, 5)).progress.watched, true, 'the other one was not touched');
    }));

  it('keeps what was watched when its file goes away, and when it comes back', () =>
    withPage(async (page) => {
      const e2 = await episodeOf(media.tide, 1, 2);
      assert.equal(e2.available, true);
      await stack.api('episode_watched', { id: e2.id, watched: true });
      const file = tideFileOf(1, 2);
      assert.ok(existsSync(file), file);

      rmSync(file);
      await rescan();
      await waitFor(async () => (await episodeOf(media.tide, 1, 2)).available === false, { label: 'the episode to be seen as missing' });
      const gone = await episodeOf(media.tide, 1, 2);
      assert.equal(gone.id, e2.id, 'the same episode, not a new one');
      assert.equal(gone.progress.watched, true, 'still watched');
      const d = await details(media.tide);
      assert.deepEqual(seasonOf(d, 1).stats, { metadata: 6, local: 3, watched: 0, unwatched: 3, watchedOffDisk: 2 });
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E02');
      assert.equal(await row.getAttribute('data-watched'), 'true');
      assert.equal(await row.getAttribute('data-on-disk'), 'false');
      assert.ok(await row.getByRole('button', { name: 'Mark S01E02 as not watched' }).isEnabled());
      assert.deepEqual(await counters(page), { metadata: '6', local: '3', watched: '2', unwatched: '3' });

      writeVideo(clips, file);
      await rescan();
      await waitFor(async () => (await episodeOf(media.tide, 1, 2)).available === true, { label: 'the episode to be back' });
      const back = await episodeOf(media.tide, 1, 2);
      assert.equal(back.id, e2.id);
      assert.equal(back.progress.watched, true, 'and still watched');
      assert.deepEqual(seasonOf(await details(media.tide), 1).stats, { metadata: 6, local: 4, watched: 1, unwatched: 3, watchedOffDisk: 1 });
    }));

  it('is the same for an episode that only the provider’s list has, in a season with no file at all', () =>
    withPage(async (page) => {
      // Season 3: one file, three episodes the provider has announced and nothing else
      await open(page, media.tide, 3);
      const row = rowOf(page, 'S03E03');
      assert.equal(await row.getAttribute('data-on-disk'), 'false');
      await row.getByRole('button', { name: 'Mark S03E03 as watched' }).click();
      await row.getByRole('button', { name: 'Mark S03E03 as not watched' }).waitFor();
      assert.equal((await episodeOf(media.tide, 3, 3)).progress.watched, true);
      await row.getByRole('button', { name: 'Mark S03E03 as not watched' }).click();
      await row.getByRole('button', { name: 'Mark S03E03 as watched' }).waitFor();
      assert.equal((await episodeOf(media.tide, 3, 3)).progress.watched, false);
    }));
});

// ---- 5. the score of each episode ------------------------------------------------------------------------

describe('the score of an episode', () => {
  it('is the episode’s own, beside the episode, and nothing at all beside an episode without one', () =>
    withPage(async (page) => {
      for (const season of [1, 2, 3]) {
        await open(page, media.tide, season);
        const list = await rows(page);
        const shown = Object.fromEntries(list.map((r) => [r.num, r.rating]));
        const wanted = Object.fromEntries(Object.entries(expectedScores).filter(([k]) => k.startsWith(`S${pad(season)}`)));
        assert.deepEqual(shown, wanted, `Season ${season}: each episode shows its own score`);
        for (const r of list) {
          if (r.rating == null) {
            assert.equal(r.ratingText, null, `${r.num}: no score element`);
            assert.doesNotMatch(r.text, /★|\bN\/A\b|\b0\.0\b|\b0\/10\b/, `${r.num}: no zero, no placeholder, no empty star`);
          } else {
            assert.equal(r.ratingText, r.rating, `${r.num}: the score as a number`);
          }
        }
      }
    }));

  it('is not the season’s or the series’ score standing in for an episode that has none', () =>
    withPage(async (page) => {
      const d = await details(media.tide);
      assert.equal(seasonOf(d, 1).rating, 7.4);
      assert.equal(seasonOf(d, 2).rating, 8.6);
      await open(page, media.tide, 1);
      assert.match(await textOf(page, '.dhead .meta-row'), /7\.4 rating/, 'the season has a score of its own, in its header');
      const one = await rows(page);
      for (const r of one.filter((r) => ['S01E03', 'S01E06'].includes(r.num))) assert.equal(r.rating, null, `${r.num} has none, though its season and its series do`);
      assert.ok(!one.some((r) => r.rating === '7.4'), 'the season’s score is on no episode');
      await open(page, media.tide, 2);
      const two = await rows(page);
      for (const r of two.filter((r) => ['S02E02', 'S02E05'].includes(r.num))) assert.equal(r.rating, null);
      assert.ok(!two.some((r) => r.rating === '8.6'), 'the season’s score is on no episode');
    }));

  it('goes with the right season when several are on one page', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      assert.deepEqual(await ratingsOnPage(page), expectedScores);
      const s = await ratingsOnPage(page);
      assert.equal(s.S01E01, '8.7');
      assert.equal(s.S02E01, '8.2', 'Season 2’s first episode is not Season 1’s');
      assert.equal(s.S02E04, '9.4');
    }));

  it('is the number the provider gave, kept in the engine with its votes', async () => {
    const eps = await episodesOf(media.tide);
    for (const e of eps) {
      const want = TIDEWATER_EPISODE_SCORES[e.season]?.[e.number - 1] ?? null;
      assert.equal(e.rating ?? null, want ? want[0] : null, `${code(e.season, e.number)}: the score`);
      assert.equal(e.voteCount ?? null, want ? want[1] : null, `${code(e.season, e.number)}: the votes`);
    }
  });

  it('is drawn small and quiet, the way the rest of an episode’s facts are', () =>
    withPage(async (page) => {
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E04');
      const look = await row.locator('.ep__rating').evaluate((el) => {
        const cs = getComputedStyle(el);
        const title = getComputedStyle(el.closest('.ep').querySelector('.ep__title'));
        return { size: parseFloat(cs.fontSize), titleSize: parseFloat(title.fontSize), title: el.getAttribute('title'), role: el.getAttribute('role'), label: el.getAttribute('aria-label') };
      });
      assert.ok(look.size <= look.titleSize, 'no bigger than the title');
      assert.match(look.title, /^Rated 9\.1 out of 10 on TMDB, 880 votes$/);
      assert.equal(look.role, 'img');
      assert.equal(look.label, 'Rated 9.1 out of 10');
    }));

  it('is asked for once: choosing seasons and reloading the page ask the provider nothing', () =>
    withPage(async (page) => {
      await open(page, media.tide);
      const before = await lookups();
      for (const season of [1, 2, 3, null, 2, 1, null, 3]) await choose(page, media.tide, season);
      await page.reload();
      await onShow(page, media.tide, 3); // the last one chosen: the address keeps it
      await sleep(800);
      assert.deepEqual(delta(before, await lookups()), {}, 'nothing was asked of the provider');
    }));

  it('is shown for no episode of an anime that AniList lists: AniList has no scores for episodes, and none is made up', () =>
    withPage(async (page) => {
      for (const [m, seasons] of [[media.orchard, [null, 1, 2, 3]], [media.club, [null, 1, 2]]]) {
        for (const season of seasons) {
          await open(page, m, season);
          assert.equal(await page.locator('.ep__rating').count(), 0, `${m.title} ${labelOf(season)}`);
          assert.ok((await page.locator('.eps .ep').count()) > 0);
        }
      }
      for (const m of [media.orchard, media.club]) assert.ok((await episodesOf(m)).every((e) => e.rating == null), `${m.title}: none stored`);
    }));

  it('is brought up to date by a refresh: a changed score changes, an episode that had none gets one', () =>
    withPage(async (page) => {
      const post = (body) => fetch(`${stack.mock}/__mock/ratings`, { method: 'POST', body: JSON.stringify(body), headers: { 'content-type': 'application/json' } });
      await post({ tv: 9501, season: 1, episode: 1, rating: 9.9, votes: 777 });
      await post({ tv: 9501, season: 1, episode: 3, rating: 7.7, votes: 12 });
      await open(page, media.tide, 1);
      assert.equal((await ratingsOnPage(page)).S01E01, '8.7', 'the page has not asked, so it still shows what it has');
      await page.getByRole('button', { name: 'Refresh this season' }).click();
      await waitFor(async () => (await ratingsOnPage(page)).S01E01 === '9.9', { timeout: 20_000, label: 'the new score to show' });
      expectedScores.S01E01 = '9.9';
      expectedScores.S01E03 = '7.7';
      const now = await ratingsOnPage(page);
      assert.equal(now.S01E03, '7.7', 'an episode that had no score has one');
      assert.equal(now.S01E02, '7.9', 'the others are as they were');
      assert.equal(now.S01E06, null, 'one that still has none still shows nothing');
      assert.equal((await episodeOf(media.tide, 1, 1)).voteCount, 777);
      await open(page, media.tide, 2);
      assert.equal((await ratingsOnPage(page)).S02E01, '8.2', 'another season was not part of it');

      // the whole title's refresh does the same for the rest
      await post({ tv: 9501, season: 2, episode: 4, rating: 8.1, votes: 40 });
      const refreshed = await stack.api('media_refresh', { mediaId: media.tide.id, fields: null });
      assert.ok(refreshed, 'the refresh ran');
      await waitFor(async () => (await episodeOf(media.tide, 2, 4)).rating === 8.1, { timeout: 30_000, label: 'the whole title’s refresh to bring the new score' });
      expectedScores.S02E04 = '8.1';
      await open(page, media.tide, 2);
      await waitFor(async () => (await ratingsOnPage(page)).S02E04 === '8.1', { label: 'the page to show the new score' });
      assert.equal((await ratingsOnPage(page)).S02E01, '8.2', 'and the rest of the season is as it was');
    }));
});

// ---- 4 and 5, after the application is closed and opened again -------------------------------------------

describe('closed and opened again', () => {
  before(async () => {
    // what the first run left: S01E05 and S01E02 marked, the first without a file
    assert.equal((await episodeOf(media.tide, 1, 5)).progress.watched, true);
    await restart(['--empty']);
  });

  it('keeps the mark of an episode that has no file', () =>
    withPage(async (page) => {
      const e5 = await episodeOf(media.tide, 1, 5);
      assert.equal(e5.progress.watched, true);
      assert.equal(e5.available, false);
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E05');
      assert.equal(await row.getAttribute('data-watched'), 'true');
      assert.deepEqual(await counters(page), { metadata: '6', local: '4', watched: '2', unwatched: '3' });
    }));

  it('shows the scores again, from what was saved, and asks the provider nothing to do it', () =>
    withPage(async (page) => {
      const before = await lookups();
      for (const season of [1, 2, 3]) {
        await open(page, media.tide, season);
        const wanted = Object.fromEntries(Object.entries(expectedScores).filter(([k]) => k.startsWith(`S${pad(season)}`)));
        assert.deepEqual(await ratingsOnPage(page), wanted, `Season ${season}`);
      }
      await sleep(600);
      assert.deepEqual(delta(before, await lookups()), {}, 'no request for a title, a season or a picture');
    }));

  it('keeps the mark through a refresh of the metadata, takes the provider’s newer scores, and never erases a score because a refresh brought none', () =>
    withPage(async (page) => {
      // the fake provider is a new one, with the scores it started with: S01E01 is 8.7 again, S01E03 has none, S02E04 is 9.4
      await stack.api('media_refresh', { mediaId: media.tide.id, fields: null });
      await waitFor(async () => (await episodeOf(media.tide, 1, 1)).rating === 8.7, { timeout: 30_000, label: 'the provider’s score to be taken' });
      expectedScores.S01E01 = '8.7';
      expectedScores.S02E04 = '9.4';
      await waitFor(async () => (await episodeOf(media.tide, 2, 4)).rating === 9.4, { timeout: 30_000, label: 'the other season to be refreshed too' });
      assert.equal((await episodeOf(media.tide, 1, 3)).rating, 7.7, 'a score the provider no longer gives is kept: a refresh does not erase what was saved');
      assert.equal((await episodeOf(media.tide, 1, 5)).progress.watched, true, 'the mark of the episode with no file is untouched');
      await open(page, media.tide, 1);
      await waitFor(async () => (await ratingsOnPage(page)).S01E01 === '8.7', { label: 'the page to show it' });
      assert.equal((await ratingsOnPage(page)).S01E03, '7.7');
      assert.equal(await rowOf(page, 'S01E05').getAttribute('data-watched'), 'true');
    }));

  it('keeps the mark when the file turns up later, and the episode can then be played', () =>
    withPage(async (page) => {
      assert.equal((await episodeOf(media.tide, 1, 5)).available, false);
      writeVideo(clips, tideFileOf(1, 5));
      await rescan();
      await waitFor(async () => (await episodeOf(media.tide, 1, 5)).available === true, { label: 'the new file to join its episode' });
      const e5 = await episodeOf(media.tide, 1, 5);
      assert.equal(e5.progress.watched, true, 'still watched');
      assert.equal(e5.fileCount, 1);
      assert.deepEqual(seasonOf(await details(media.tide), 1).stats, { metadata: 6, local: 5, watched: 2, unwatched: 3, watchedOffDisk: 0 });
      await open(page, media.tide, 1);
      const row = rowOf(page, 'S01E05');
      assert.equal(await row.getAttribute('data-on-disk'), 'true');
      assert.equal(await row.getAttribute('data-watched'), 'true');
      assert.ok((await row.locator('a.ep__play').count()) === 1, 'it has a play button now');
      assert.deepEqual(await counters(page), { metadata: '6', local: '5', watched: '2', unwatched: '3' });
    }));
});

describe('closed and opened again, with no network', () => {
  const OFFLINE_NOISE = [/Failed to load resource/];
  before(() => restart(['--empty', '--no-mock']));

  it('shows every score from what was saved', () =>
    withPage(
      async (page) => {
        for (const season of [1, 2, 3, null]) {
          await open(page, media.tide, season);
          const wanted = Object.fromEntries(Object.entries(expectedScores).filter(([k]) => season == null || k.startsWith(`S${pad(season)}`)));
          assert.deepEqual(await ratingsOnPage(page), wanted, labelOf(season));
        }
        assert.equal(await page.locator('.status-chip--offline').count(), 1, 'the page says it is offline, quietly');
      },
      { allow: OFFLINE_NOISE },
    ));

  it('lets an episode with no file be marked and unmarked with no network too', () =>
    withPage(
      async (page) => {
        await open(page, media.tide, 2);
        const row = rowOf(page, 'S02E05');
        assert.equal(await row.getAttribute('data-on-disk'), 'false');
        await row.getByRole('button', { name: 'Mark S02E05 as watched' }).click();
        await row.getByRole('button', { name: 'Mark S02E05 as not watched' }).waitFor();
        assert.equal((await episodeOf(media.tide, 2, 5)).progress.watched, true);
        assert.equal((await ratingsOnPage(page)).S02E05, null, 'and an episode that has no score still shows none');
        await row.getByRole('button', { name: 'Mark S02E05 as not watched' }).click();
        await row.getByRole('button', { name: 'Mark S02E05 as watched' }).waitFor();
        assert.equal((await episodeOf(media.tide, 2, 5)).progress.watched, false);
      },
      { allow: OFFLINE_NOISE },
    ));

  it('still marks a season, and only that season, with no network', () =>
    withPage(
      async (page) => {
        const before1 = await progressOfSeason(media.tide, 1);
        const before3 = await progressOfSeason(media.tide, 3);
        await open(page, media.tide, 2);
        await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 watched' }).click();
        await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 unwatched' }).waitFor();
        assert.deepEqual(await progressOfSeason(media.tide, 1), before1);
        assert.deepEqual(await progressOfSeason(media.tide, 3), before3);
        await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 unwatched' }).click();
        await page.locator('.dhead__actions').getByRole('button', { name: 'Mark whole season 2 watched' }).waitFor();
      },
      { allow: OFFLINE_NOISE },
    ));
});
