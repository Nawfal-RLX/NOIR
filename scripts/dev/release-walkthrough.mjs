#!/usr/bin/env node
// A walk through the season and episode work in the REAL desktop window: the shell binary you give it (the release
// build), on a display of its own (Xvfb + i3), pointed at fake providers and a library of tiny real videos. Nothing
// here touches the real library, the real settings or the real display: the X server, the home folder and the data
// folder are all temporary, and the providers are fakes that live on this computer.
//
//   node scripts/dev/release-walkthrough.mjs --bin target/release/noir --out /some/folder
//
// What it does, in order, and what it checks after each step (what the page shows, and what the engine stores):
//   1. opens the screens one after the other (home, library, discoveries, settings, a series) and watches for page errors
//   2. the whole series shows the card of numbers; Season 1 and Season 2 show none
//   3. the two season buttons are at the very end of a season's page, reached by scrolling, and work there
//   4. "Mark whole season 2 watched" marks Season 2 and leaves Season 1 and Season 3 as they were; and takes it back
//   5. "Mark all watched" on the whole series marks every season; and takes it back
//   6. an episode with no file is marked watched; the application is closed and opened again; it is still watched;
//      the file is added later; it is still watched
//   7. the score of each episode: the right number beside the right episode, nothing beside an episode without one
//   8. the same, with no network at all, and a season marked with no network
// Pictures of the screen at the key moments are written next to the report. It exits with 1 if anything failed.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startApp, startDisplay, waitFor, sleep, screenshot, removeQuietly } from './real-window.mjs';
import { ensureClips, writeVideo } from '../lib/demo-library.mjs';
import { TIDEWATER_EPISODE_SCORES, extraCatalog, extraLibrary } from '../../tests/fixtures/seasons.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'walkthrough');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

const work = mkdtempSync(path.join(tmpdir(), 'noir-walk-'));
const children = [];
const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const pad = (n) => String(n).padStart(2, '0');
const code = (season, number) => `S${pad(season)}E${pad(number)}`;

// ---- the world the window lives in ----------------------------------------------------------------------
const catalogFile = path.join(work, 'catalog.json');
writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
for (const entry of extraLibrary()) for (const file of entry.files) writeVideo(clips, path.join(libraryDir, entry.folder, file));
const tideFile = (season, number) => path.join(libraryDir, 'Tidewater Signals (2018),series', `Season ${season}`, `Tidewater Signals ${code(season, number)}.mkv`);

const mockPort = 4700 + Math.floor(Math.random() * 200);
let mock = null;
async function startMock() {
  mock = spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], {
    env: { ...process.env, MOCK_PORT: String(mockPort), MOCK_CATALOG_EXTRA: catalogFile },
    stdio: 'ignore',
  });
  children.push(mock);
  await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });
}
const stopMock = async () => {
  try {
    mock?.kill('SIGTERM');
  } catch {
    /* gone */
  }
  await sleep(500);
};
await startMock();

const display = await startDisplay({ width: 1440, height: 900 });
const dataDir = path.join(work, 'data');
const envFor = (online) => ({
  RUST_LOG: 'info',
  NOIR_TMDB_API_BASE: `http://127.0.0.1:${mockPort}/3`,
  NOIR_TMDB_IMAGE_BASE: `http://127.0.0.1:${mockPort}/img`,
  NOIR_ANILIST_API_BASE: `http://127.0.0.1:${mockPort}/graphql`,
  TMDB_API_KEY: 'mock-key-not-a-real-credential-0000',
});
let app = null;
let generation = 0;
async function launch() {
  generation += 1;
  app = await startApp({ bin, display, dataDir, label: `${label}-${generation}`, logDir: outDir, env: envFor() });
  await app.ready(90_000);
  // errors the page reports from now on
  await app.evaluate(`(() => {
    if (window.__errors) return true;
    window.__errors = [];
    window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message));
    window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason)));
    return true;
  })()`);
}
const shot = (name) => screenshot(display, path.join(outDir, `${label}-${name}.png`));

// ---- the page, from outside ---------------------------------------------------------------------------
const ui = (expr, opts) => app.evaluate(expr, opts);
const waitUi = (expr, what, timeout = 20_000) => waitFor(async () => (await ui(expr).catch(() => false)) === true, { timeout, interval: 200, label: what });
const go = (hash) => ui(`(() => { location.hash = ${JSON.stringify(hash)}; return true; })()`);
const onShow = (season) =>
  waitUi(season == null ? `!!document.querySelector('.dhead[data-scope="series"]')` : `!!document.querySelector('.dhead[data-scope="season"][data-season="${season}"]')`, `the page to show ${season == null ? 'the whole series' : `Season ${season}`}`);
async function openTitle(id, season) {
  await go(`#/media/${id}${season == null ? '' : `?season=${season}`}`);
  await onShow(season);
  // the cross-fade between two pictures is over
  await waitUi(`document.querySelectorAll('.swap__layer--under').length === 0`, 'the picture cross-fade to end', 10_000).catch(() => {});
}
const clickButton = (name) =>
  ui(`(() => {
    const b = [...document.querySelectorAll('button')].find((x) => ((x.getAttribute('aria-label') || x.textContent || '').trim()) === ${JSON.stringify(name)});
    if (!b || b.disabled) return false;
    b.click();
    return true;
  })()`);
const clickChip = (season) =>
  ui(`(() => {
    const want = ${JSON.stringify(season == null ? 'Whole series' : `Season ${season}`)};
    const c = [...document.querySelectorAll('.seasonchip')].find((x) => x.querySelector('.seasonchip__label')?.textContent.trim() === want);
    if (!c) return false;
    c.click();
    return true;
  })()`);
const rowsOnPage = () =>
  ui(`[...document.querySelectorAll('.eps .ep')].map((li) => ({
    num: li.querySelector('.ep__num')?.textContent.trim() ?? null,
    rating: li.querySelector('.ep__rating')?.getAttribute('data-rating') ?? null,
    text: li.textContent,
    watched: li.getAttribute('data-watched') === 'true',
    onDisk: li.getAttribute('data-on-disk') === 'true',
  }))`);
const ratingsOnPage = async () => Object.fromEntries((await rowsOnPage()).map((r) => [r.num, r.rating]));
const text = (selector) => ui(`document.querySelector(${JSON.stringify(selector)})?.textContent.trim() ?? null`);
const count = (selector) => ui(`document.querySelectorAll(${JSON.stringify(selector)}).length`);
const counterNumbers = async () => {
  const out = {};
  for (const k of ['metadata', 'local', 'watched', 'unwatched']) out[k] = await text(`.spanel--series [data-block="series"] [data-counter="${k}"]`);
  return out;
};
const chipNumbers = async () => {
  const t = await ui(`document.querySelector('.seasonchip[aria-selected="true"]')?.getAttribute('title') ?? null`);
  const m = /: (\d+) on your disk, (\d+) watched(?:, (\d+) more watched without a file)?, (\d+) still to watch, (?:(\d+) listed|episode count not listed)$/.exec(t ?? '');
  return m ? { metadata: m[5] ?? 'Unknown', local: m[1], watched: String(Number(m[2]) + Number(m[3] ?? 0)), unwatched: m[4] } : { error: t };
};

// ---- the engine, from outside -------------------------------------------------------------------------
const engine = (command, args) => app.engine(command, args);
const episodesOf = async (id) => (await engine('media_episodes', { id })).sort((a, b) => a.season - b.season || a.number - b.number);
const episodeOf = async (id, season, number) => (await episodesOf(id)).find((e) => e.season === season && e.number === number);
const marksOf = async (id) => Object.fromEntries((await episodesOf(id)).map((e) => [code(e.season, e.number), e.progress.watched]));
const progressOfSeason = async (id, season) => (await episodesOf(id)).filter((e) => e.season === season).map((e) => ({ code: code(e.season, e.number), ...e.progress }));
const idle = async () => !(await engine('scan_status')).some((s) => s.state === 'running');
async function rescan() {
  await engine('scan_start', { rootId: null });
  await sleep(500);
  await waitFor(idle, { timeout: 90_000, interval: 300, label: 'the scan to finish' });
}

const expectedScores = {};
for (const [season, list] of Object.entries(TIDEWATER_EPISODE_SCORES)) {
  const n = { 1: 6, 2: 5, 3: 4 }[season];
  for (let i = 1; i <= n; i += 1) expectedScores[code(Number(season), i)] = list[i - 1] ? list[i - 1][0].toFixed(1) : null;
}
const scoresOfSeason = (season) => Object.fromEntries(Object.entries(expectedScores).filter(([k]) => k.startsWith(`S${pad(season)}`)));

let exitCode = 0;
try {
  await launch();
  await engine('root_add', { path: libraryDir, label: null });
  await waitFor(idle, { timeout: 180_000, interval: 500, label: 'the first scan' });
  await engine('onboarding_complete');
  await ui(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  await ui(`(() => { window.__errors = []; window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message)); window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason))); return true; })()`);
  await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'matching to finish' });

  const items = (await engine('library_list', { query: { limit: 50 } })).items;
  const pick = (re, category) => items.find((i) => re.test(i.title) && (!category || i.category === category));
  const tide = pick(/^Tidewater Signals/);
  const orchard = pick(/^Moonlit Orchard/, 'anime');
  const club = pick(/^Paper Lantern Club/);
  check('the demo library has the three titles', tide && orchard && club, items.map((i) => i.title).join(', '));
  await waitFor(async () => (await episodeOf(tide.id, 1, 1))?.rating === 8.7 && (await episodeOf(tide.id, 2, 4))?.rating === 9.4, { timeout: 60_000, label: 'the seasons of Tidewater Signals to be fetched' });
  await sleep(1500);

  // ---- 1. the screens --------------------------------------------------------------------------------
  for (const hash of ['#/', '#/library', '#/discoveries', '#/settings', `#/media/${tide.id}`, `#/media/${orchard.id}`, '#/library', '#/']) {
    await go(hash);
    await sleep(900);
  }
  await openTitle(tide.id, null);
  shot('1-whole-series');
  check('opening every screen in turn raised no page error', same(await ui('window.__errors'), []), JSON.stringify(await ui('window.__errors')));

  // ---- 2. the card -----------------------------------------------------------------------------------
  const d0 = await engine('media_details', { id: tide.id });
  check('the whole series shows the card of numbers', (await count('.spanel--series')) === 1);
  check('the card says the series’ numbers: 15 listed, 8 on disk, 0 watched, 8 to watch', same(await counterNumbers(), { metadata: '15', local: '8', watched: '0', unwatched: '8' }), JSON.stringify(await counterNumbers()));
  const table = await ui(`[...document.querySelectorAll('.sbreak tbody tr')].map((r) => [r.getAttribute('data-season'), ...['listed', 'local', 'watched', 'unwatched'].map((k) => r.querySelector('[data-cell="' + k + '"]')?.textContent.trim())])`);
  check('and, apart from them, the numbers of each season', same(table, [['1', '6', '4', '0', '4'], ['2', '5', '3', '0', '3'], ['3', '4', '1', '0', '1']]), JSON.stringify(table));
  check('the whole series has no season buttons at its end', (await count('.sactions')) === 0);
  for (const season of [1, 2]) {
    await clickChip(season);
    await onShow(season);
    check(`Season ${season} shows no card (no counters, no table, no "About" panel)`, (await count('.spanel')) === 0 && (await count('.sbody [data-counter]')) === 0 && (await count('.sbreak')) === 0);
    check(`Season ${season} has its poster, description, information and episodes`, (await count('.dhead__poster')) === 1 && (await count('.dhead__desc')) === 1 && (await count('.dhead .meta-row')) === 1 && (await count('.eps .ep')) === (season === 1 ? 6 : 5));
  }

  // ---- 3. the buttons at the end ---------------------------------------------------------------------
  await clickChip(1);
  await onShow(1);
  const end = await ui(`(() => {
    const scroller = document.querySelector('main.shell__content');
    scroller.scrollTo({ top: scroller.scrollHeight });
    return new Promise((resolve) => setTimeout(() => {
      const box = document.querySelector('.sactions');
      const last = [...document.querySelectorAll('.eps .ep')].pop();
      const b = box.getBoundingClientRect();
      resolve({
        top: b.top, bottom: b.bottom, innerHeight: window.innerHeight, lastBottom: last.getBoundingClientRect().bottom,
        buttons: [...box.querySelectorAll('button')].map((x) => x.textContent.trim()),
        atEnd: scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 2,
        inHead: !!document.querySelector('.dhead__actions')?.textContent.match(/Refresh this season|match/i),
      });
    }, 400));
  })()`);
  shot('3-season-end');
  check('Season 1’s buttons are below its last episode, in view at the end of the page, and not in its head', end.atEnd && end.top > end.lastBottom && end.bottom <= end.innerHeight + 1 && !end.inHead, JSON.stringify(end));
  check('they are "Refresh this season" (a TMDB season is not matched by hand)', same(end.buttons, ['Refresh this season']), JSON.stringify(end.buttons));
  const askedBefore = JSON.parse(await (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`)).text()).stats;
  check('"Refresh this season" can be clicked there', await clickButton('Refresh this season'));
  await waitFor(async () => {
    const now = JSON.parse(await (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`)).text()).stats;
    return (now['tmdb /tv/9501/season/1'] ?? 0) > (askedBefore['tmdb /tv/9501/season/1'] ?? 0);
  }, { timeout: 20_000, label: 'the provider to be asked about Season 1' }).then(
    () => check('and it asks the provider about Season 1 alone', true),
    (e) => check('and it asks the provider about Season 1 alone', false, e.message),
  );
  await openTitle(orchard.id, 2);
  const orchardButtons = await ui(`[...document.querySelectorAll('.sactions__row button')].map((x) => x.textContent.trim())`);
  check('an anime season has both: "Refresh this season" and "Change this season’s match…" / "Match this season…"', orchardButtons.length >= 2 && orchardButtons[0] === 'Refresh this season' && /match/i.test(orchardButtons[1]), JSON.stringify(orchardButtons));

  // ---- 4. a season ---------------------------------------------------------------------------------
  await engine('media_watched', { id: tide.id, watched: false, season: null });
  await engine('episode_watched', { id: (await episodeOf(tide.id, 1, 1)).id, watched: true });
  const before1 = await progressOfSeason(tide.id, 1);
  const before3 = await progressOfSeason(tide.id, 3);
  await openTitle(tide.id, 2);
  check('on Season 2 the button says which season it marks: "Mark whole season 2 watched"', (await ui(`document.querySelector('.dhead__actions')?.textContent`)).includes('Mark whole season 2 watched'));
  await clickButton('Mark whole season 2 watched');
  await waitFor(async () => (await marksOf(tide.id))[code(2, 5)] === true, { timeout: 15_000, label: 'Season 2 to be marked' });
  await sleep(700);
  const m = await marksOf(tide.id);
  check('all five episodes of Season 2 are watched (three with files, two without)', [1, 2, 3, 4, 5].every((n) => m[code(2, n)] === true));
  check('Season 1 is exactly as it was (only its first episode watched)', same(await progressOfSeason(tide.id, 1), before1) && m.S01E01 === true && m.S01E02 === false);
  check('Season 3 is exactly as it was', same(await progressOfSeason(tide.id, 3), before3));
  check('the button now offers to take it back: "Mark whole season 2 unwatched"', (await ui(`document.querySelector('.dhead__actions')?.textContent`)).includes('Mark whole season 2 unwatched'));
  check('the numbers on the page moved at once, for Season 2 only', same(await chipNumbers(), { metadata: '5', local: '3', watched: '5', unwatched: '0' }), JSON.stringify(await chipNumbers()));
  await clickChip(1);
  await onShow(1);
  check('Season 1 still shows 1 watched, 3 to watch', same(await chipNumbers(), { metadata: '6', local: '4', watched: '1', unwatched: '3' }), JSON.stringify(await chipNumbers()));
  await clickChip(null);
  await onShow(null);
  check('the series shows 1 + 5 = 6 watched', same(await counterNumbers(), { metadata: '15', local: '8', watched: '6', unwatched: '4' }), JSON.stringify(await counterNumbers()));
  await clickChip(2);
  await onShow(2);
  await clickButton('Mark whole season 2 unwatched');
  await waitFor(async () => (await marksOf(tide.id))[code(2, 5)] === false, { timeout: 15_000, label: 'Season 2 to be unmarked' });
  check('taking it back changes Season 2 alone', same(await progressOfSeason(tide.id, 1), before1) && same(await progressOfSeason(tide.id, 3), before3));

  // ---- 5. the whole series ---------------------------------------------------------------------------
  await engine('media_watched', { id: tide.id, watched: false, season: null });
  await openTitle(tide.id, null);
  check('the whole series says "Mark all watched"', (await ui(`document.querySelector('.dhead__actions')?.textContent`)).includes('Mark all watched'));
  await clickButton('Mark all watched');
  await waitFor(async () => Object.values(await marksOf(tide.id)).every(Boolean), { timeout: 15_000, label: 'every episode to be marked' });
  const all = await marksOf(tide.id);
  check('every season is marked: 15 of 15 episodes', Object.keys(all).length === 15 && Object.values(all).every(Boolean));
  const d1 = await engine('media_details', { id: tide.id });
  check('and the engine counts them: 8 on disk + 7 without a file', same([d1.stats.watched, d1.stats.watchedOffDisk, d1.stats.unwatched], [8, 7, 0]), JSON.stringify(d1.stats));
  check('and the other titles were not touched', (await episodesOf(orchard.id)).every((e) => !e.progress.watched) && (await episodesOf(club.id)).every((e) => !e.progress.watched));
  check('the card shows 15 watched, 0 to watch', same(await counterNumbers(), { metadata: '15', local: '8', watched: '15', unwatched: '0' }), JSON.stringify(await counterNumbers()));
  await clickButton('Mark all unwatched');
  await waitFor(async () => Object.values(await marksOf(tide.id)).every((w) => !w), { timeout: 15_000, label: 'every mark to be taken away' });
  check('"Mark all unwatched" takes them all away', true);

  // ---- 6. an episode with no file --------------------------------------------------------------------
  await openTitle(tide.id, 1);
  const missing = await episodeOf(tide.id, 1, 5);
  check('Season 1 episode 5 has no file', missing.available === false && missing.fileCount === 0);
  const enabled = await ui(`(() => { const b = document.querySelector('button[aria-label="Mark S01E05 as watched"]'); return !!b && !b.disabled; })()`);
  check('its watched button is on', enabled);
  await clickButton('Mark S01E05 as watched');
  await waitFor(async () => (await episodeOf(tide.id, 1, 5)).progress.watched === true, { timeout: 15_000, label: 'the episode to be marked' });
  shot('6-watched-without-a-file');
  const e5 = await episodeOf(tide.id, 1, 5);
  check('it is watched, and still has no file', e5.progress.watched && !e5.available && e5.fileCount === 0);
  check('Season 1 counts it apart from the files on the disk: 4 on disk, 1 watched', same(await chipNumbers(), { metadata: '6', local: '4', watched: '1', unwatched: '4' }), JSON.stringify(await chipNumbers()));

  await app.stop();
  await launch();
  await waitFor(async () => (await engine('library_list', { query: { limit: 5 } })).items.length > 0, { timeout: 30_000, label: 'the library after opening again' });
  const afterRestart = await episodeOf(tide.id, 1, 5);
  check('the application was closed and opened again: the episode is still watched', afterRestart.progress.watched === true && afterRestart.available === false);
  await openTitle(tide.id, 1);
  check('and the page shows it as watched', (await rowsOnPage()).find((r) => r.num === 'S01E05')?.watched === true);

  writeVideo(clips, tideFile(1, 5));
  await rescan();
  await waitFor(async () => (await episodeOf(tide.id, 1, 5)).available === true, { timeout: 30_000, label: 'the new file to join its episode' });
  const e5b = await episodeOf(tide.id, 1, 5);
  check('the file is added later: the episode has its file, and is still watched', e5b.available && e5b.progress.watched && e5b.fileCount === 1);
  await sleep(1200);
  check('and the page shows both: a play button, and watched', await ui(`(() => { const li = document.querySelector('#ep-${e5b.id}'); return !!li && li.getAttribute('data-watched') === 'true' && li.getAttribute('data-on-disk') === 'true' && !!li.querySelector('a.ep__play'); })()`));
  await engine('media_watched', { id: tide.id, watched: false, season: null });

  // ---- 7. the score of each episode ------------------------------------------------------------------
  for (const season of [1, 2, 3]) {
    await openTitle(tide.id, season);
    const rows = await rowsOnPage();
    const shown = Object.fromEntries(rows.map((r) => [r.num, r.rating]));
    check(`Season ${season}: every episode shows its own score, and none shows a made-up one`, same(shown, scoresOfSeason(season)), JSON.stringify(shown));
    const bad = rows.filter((r) => r.rating == null && /★|N\/A|\b0\.0\b/.test(r.text));
    check(`Season ${season}: nothing at all beside an episode without a score`, bad.length === 0, JSON.stringify(bad.map((r) => r.num)));
    if (season === 1) shot('7-scores-season-1');
  }
  await openTitle(tide.id, null);
  const whole = await ratingsOnPage();
  check('the whole series shows each score with the right season (S02E01 is 8.2, not Season 1’s 8.7)', same(whole, expectedScores) && whole.S02E01 === '8.2' && whole.S01E01 === '8.7', JSON.stringify(whole));
  let none = true;
  for (const [t, seasons] of [[orchard, [1, 2, 3]], [club, [1, 2]]]) for (const s of seasons) {
    await openTitle(t.id, s);
    if ((await count('.ep__rating')) !== 0) none = false;
  }
  check('an anime listed by AniList shows no episode score (AniList has none, and none is made up)', none);

  // ---- 8. with no network at all ---------------------------------------------------------------------
  await app.stop();
  await stopMock();
  await launch();
  await waitFor(async () => (await engine('connectivity_get')).online === false, { timeout: 45_000, label: 'the engine to notice it is offline' });
  for (const season of [1, 2, 3]) {
    await openTitle(tide.id, season);
    check(`offline, Season ${season} shows the saved scores`, same(await ratingsOnPage(), scoresOfSeason(season)));
  }
  await openTitle(tide.id, 1);
  const offlineSeen = (await count('.status-chip--offline')) === 1;
  check('and the page says, quietly, that it is offline', offlineSeen);
  shot('8-offline');
  await openTitle(tide.id, 2);
  const o1 = await progressOfSeason(tide.id, 1);
  const o3 = await progressOfSeason(tide.id, 3);
  await clickButton('Mark whole season 2 watched');
  await waitFor(async () => (await marksOf(tide.id))[code(2, 5)] === true, { timeout: 15_000, label: 'Season 2 to be marked offline' });
  check('a season can be marked with no network, and only that season', same(await progressOfSeason(tide.id, 1), o1) && same(await progressOfSeason(tide.id, 3), o3));
  await clickButton('Mark whole season 2 unwatched');
  await waitFor(async () => (await marksOf(tide.id))[code(2, 5)] === false, { timeout: 15_000, label: 'Season 2 to be unmarked' });
  check('the window raised no page error in the last session', same(await ui('window.__errors'), []), JSON.stringify(await ui('window.__errors')));
} catch (e) {
  check('the walkthrough ran to its end', false, e?.stack ?? String(e));
} finally {
  const failed = results.filter((r) => !r.ok);
  writeFileSync(path.join(outDir, `${label}.json`), JSON.stringify({ bin, label, at: new Date().toISOString(), checks: results.length, failed: failed.length, results }, null, 2));
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed${failed.length ? `, ${failed.length} FAILED` : ''}`);
  exitCode = failed.length ? 1 : 0;
  try {
    await app?.stop();
  } catch {
    /* gone */
  }
  for (const c of children) {
    try {
      c.kill('SIGTERM');
    } catch {
      /* gone */
    }
  }
  await display.stop();
  removeQuietly(work);
}
process.exit(exitCode);
