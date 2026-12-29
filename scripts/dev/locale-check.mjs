#!/usr/bin/env node
// The numeric-locale checks, against the real desktop window.
//
//   node scripts/dev/locale-check.mjs --bin target/debug/noir [--before OLD_NOIR] [--probe liblocale-probe.so]
//                                     [--out DIR] [--locpath DIR] [--only R,A,B,C,D,E]
//
// R  reproduces the bug on an unfixed binary (--before) and shows the old LC_NUMERIC=C workaround
// A  a desktop launcher's environment: a session locale, no LC_NUMERIC, no wrapper
// B  a terminal's: the same program started by hand under another language
// C  regional locales (de, fr, ar) set the ways a person can set them, mixed ones included
// D  English and Arabic keyboard input while a film plays, and no locale change after start-up
// E  nothing else broke: playback, progress that survives a restart, settings, search, scanning, artwork
//
// Everything is temporary: the X server, the home folder, the data folder, and the generated locales
// (a private LOCPATH, so no system locale is installed or changed). The binary must be built with the
// `e2e` feature (see scripts/dev/real-window.mjs). Exit status is 1 when any check fails.
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createLibrary, ensureClips } from '../lib/demo-library.mjs';
import { noirWindow, removeQuietly, run, screenshot, sleep, startApp, startDisplay, waitFor } from './real-window.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => (argv.includes(name) ? argv[argv.indexOf(name) + 1] : fallback);
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'debug', 'noir')));
const before = opt('--before') && path.resolve(opt('--before'));
const probe = opt('--probe') && path.resolve(opt('--probe'));
const out = path.resolve(opt('--out', mkdtempSync(path.join(tmpdir(), 'noir-locale-'))));
const only = new Set((opt('--only', 'R,A,B,C,D,E') || '').split(',').filter(Boolean));
mkdirSync(out, { recursive: true });

// ---------------------------------------------------------------------------------------------
// results
// ---------------------------------------------------------------------------------------------
const results = [];
function check(id, name, ok, detail = '') {
  results.push({ id, name, ok: Boolean(ok), detail: String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${id.padEnd(4)} ${name}${detail ? `\n          ${String(detail).split('\n').join('\n          ')}` : ''}`);
  return Boolean(ok);
}

// ---------------------------------------------------------------------------------------------
// the private locales, the demo library, the mock providers
// ---------------------------------------------------------------------------------------------
const LOCALES = ['en_US', 'de_DE', 'fr_FR', 'ar_SA', 'ar_EG'];
const locpath = path.resolve(opt('--locpath', path.join(out, 'locales')));
mkdirSync(locpath, { recursive: true });
for (const name of LOCALES) {
  const target = path.join(locpath, `${name}.UTF-8`);
  if (!existsSync(target)) {
    const r = run('localedef', ['-i', name, '-f', 'UTF-8', target]);
    if (!existsSync(target)) throw new Error(`could not generate ${name}.UTF-8 (${r.err}); the locale sources are /usr/share/i18n/locales`);
  }
}

const work = mkdtempSync(path.join(tmpdir(), 'noir-locale-work-'));
const libraryDir = path.join(work, 'library');
const clips = ensureClips(path.join(work, 'clips'));
console.log(`demo library: ${createLibrary(libraryDir, clips)} video files`);

const mockPort = 4300 + Math.floor(Math.random() * 400);
const mock = spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' });
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

const display = await startDisplay();

/** The environment a program started by a person has: only what the check names. */
const providers = {
  NOIR_TMDB_API_BASE: `http://127.0.0.1:${mockPort}/3`,
  NOIR_TMDB_IMAGE_BASE: `http://127.0.0.1:${mockPort}/img`,
  NOIR_ANILIST_API_BASE: `http://127.0.0.1:${mockPort}/graphql`,
  TMDB_API_KEY: 'mock-key-not-a-real-credential-0000',
};

let launches = 0;
async function launch(label, locale = {}, { binary = bin, dataDir, withProbe = true } = {}) {
  const probeLog = path.join(out, `${label}.setlocale.log`);
  writeFileSync(probeLog, '');
  const app = await startApp({
    bin: binary,
    display,
    dataDir: dataDir ?? mkdtempSync(path.join(work, 'data-')),
    label,
    logDir: out,
    env: {
      LOCPATH: locpath,
      RUST_LOG: 'info',
      ...providers,
      ...(probe && withProbe ? { LD_PRELOAD: probe, LOCALE_PROBE_LOG: probeLog } : {}),
      ...locale,
    },
  });
  app.probeLog = probeLog;
  app.locale = locale;
  launches++;
  await app.ready();
  return app;
}

// ---------------------------------------------------------------------------------------------
// what the person does
// ---------------------------------------------------------------------------------------------
const library = async (app) => {
  await app.engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await app.engine('scan_status')).some((s) => s.state === 'running'), { timeout: 120_000, interval: 400, label: 'the first scan' });
  await app.engine('onboarding_complete');
};
const episodesOf = async (app, title = 'Quiet Company') => {
  const page = await app.engine('library_list', { query: { search: title, limit: 5 } });
  const media = page.items.find((m) => m.title.toLowerCase().includes(title.toLowerCase()));
  if (!media) throw new Error(`"${title}" is not in the library`);
  const eps = await app.engine('media_episodes', { id: media.id });
  return { media, episodes: eps.filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number) };
};
const snapshot = (app) => app.engine('player_snapshot');
const command = (app, c) => app.engine('player_command', { command: c });
const playUntil = (app, test, label, timeout = 30_000) =>
  waitFor(async () => {
    const s = await snapshot(app);
    return test(s) ? s : null;
  }, { timeout, interval: 250, label });

/** Opens an episode and waits until the picture is really moving. */
async function play(app, episode, startAt = null) {
  await app.engine('player_open', { episodeId: episode.id, startAt });
  return playUntil(app, (s) => s.state === 'playing' && s.position > 1.2, 'the film to play and its position to advance');
}

// ---------------------------------------------------------------------------------------------
// locale bookkeeping
// ---------------------------------------------------------------------------------------------
/** The locale a category gets from an environment: LC_ALL, then the category's own variable, then LANG. */
const effective = (locale, category) => locale.LC_ALL || locale[category] || locale.LANG || 'C';
const CATEGORIES = ['LC_CTYPE', 'LC_TIME', 'LC_COLLATE', 'LC_MONETARY', 'LC_MESSAGES'];

/** Asks the probe (preloaded in the app) for the state of the app's locale categories. */
async function categoriesOf(app) {
  if (!probe) return null;
  const marks = () => readFileSync(app.probeLog, 'utf8').split('\n').filter((l) => l.startsWith(`[${app.pid}] state:`)).length;
  const had = marks();
  process.kill(app.pid, 'SIGUSR2');
  await waitFor(() => marks() > had, { timeout: 5_000, label: 'the locale state dump' });
  const line = readFileSync(app.probeLog, 'utf8').split('\n').filter((l) => l.startsWith(`[${app.pid}] state:`)).pop();
  return Object.fromEntries([...line.matchAll(/(LC_[A-Z]+)=(\S+)/g)].map((m) => [m[1], m[2]]));
}

/** The whole claim: libmpv's category is "C", every other one is what the user's environment says. */
async function expectOnlyNumericIsC(id, app) {
  const state = await categoriesOf(app);
  if (!state) return;
  const wrong = CATEGORIES.filter((c) => state[c] !== effective(app.locale, c));
  check(id, 'only LC_NUMERIC is "C"; the user\'s other categories are untouched', state.LC_NUMERIC === 'C' && wrong.length === 0, JSON.stringify(state));
}

/** libmpv's refusal appears on the app's own output. */
/** The picture is ready: the page paints it (the default) or a native surface does (NOIR_VIDEO_SURFACE=native). */
const picture = (status) => status.surface === 'stream' || status.surface === 'native';

const refused = (app) => app.output().includes('Non-C locale detected');

/** Starts, checks the player, plays, takes a screenshot, stops: the check every locale gets. */
async function everyLocale(id, label, locale, { shot = false } = {}) {
  const app = await launch(label, locale);
  try {
    const status = await app.engine('player_status');
    check(id, `${label}: libmpv is available and the picture is set up`, status.available && picture(status) && !refused(app), JSON.stringify({ available: status.available, surface: status.surface, version: status.version, reason: status.reason }));
    await library(app);
    const { episodes } = await episodesOf(app);
    const s = await play(app, episodes[0]);
    check(id, `${label}: a film plays and its position advances`, s.state === 'playing' && s.position > 1.2, `position ${s.position.toFixed(2)} s of ${s.duration}`);
    if (shot) {
      await app.evaluate("(location.hash = '#/watch/' + " + episodes[0].id + ", true)");
      await sleep(2500);
      screenshot(display, path.join(out, `${label}.png`));
    }
    await expectOnlyNumericIsC(id, app);
    check(id, `${label}: libmpv never complained about the locale`, !refused(app), refused(app) ? app.output() : '');
  } catch (e) {
    check(id, `${label}: ran to the end`, false, e.stack ?? e.message);
  } finally {
    await app.stop();
  }
}

// ---------------------------------------------------------------------------------------------
// R: the bug, on the unfixed binary
// ---------------------------------------------------------------------------------------------
if (only.has('R')) {
  if (!before) {
    check('R', 'reproduction skipped: no unfixed binary given (--before)', true, 'this proves nothing about the bug');
  } else {
    let app = await launch('R1-unfixed-en_US', { LANG: 'en_US.UTF-8' }, { binary: before });
    try {
      const status = await app.engine('player_status');
      check('R1', 'the UNFIXED app, started with a normal desktop locale (en_US.UTF-8), has no player', !status.available && status.surface === 'none' && refused(app), JSON.stringify({ available: status.available, surface: status.surface, reason: status.reason }));
    } finally {
      await app.stop();
    }
    app = await launch('R2-unfixed-workaround', { LANG: 'en_US.UTF-8', LC_NUMERIC: 'C' }, { binary: before });
    try {
      const status = await app.engine('player_status');
      check('R2', 'the same app with the old workaround LC_NUMERIC=C starts its player (what you saw)', status.available && picture(status) && !refused(app), JSON.stringify({ available: status.available, surface: status.surface }));
    } finally {
      await app.stop();
    }
  }
}

// ---------------------------------------------------------------------------------------------
// A, B: launchers and terminals
// ---------------------------------------------------------------------------------------------
if (only.has('A')) {
  await everyLocale('A', 'A-launcher-session-en_US', { LANG: 'en_US.UTF-8', XDG_SESSION_TYPE: 'x11', XDG_CURRENT_DESKTOP: 'i3' }, { shot: true });
}
if (only.has('B')) {
  await everyLocale('B', 'B-terminal-ar_SA', { LANG: 'ar_SA.UTF-8' });
}

// ---------------------------------------------------------------------------------------------
// C: regional locales, set the ways a person can set them
// ---------------------------------------------------------------------------------------------
if (only.has('C')) {
  const cases = [
    ['C1-LC_ALL-de_DE', { LC_ALL: 'de_DE.UTF-8' }],
    ['C2-LC_ALL-ar_SA', { LC_ALL: 'ar_SA.UTF-8' }],
    ['C3-LC_ALL-ar_EG', { LC_ALL: 'ar_EG.UTF-8' }],
    ['C4-LANG-en-LC_NUMERIC-fr', { LANG: 'en_US.UTF-8', LC_NUMERIC: 'fr_FR.UTF-8' }],
    ['C5-mixed-categories', { LANG: 'de_DE.UTF-8', LC_MESSAGES: 'ar_SA.UTF-8', LC_CTYPE: 'en_US.UTF-8', LC_NUMERIC: 'ar_EG.UTF-8' }],
    ['C6-no-locale-at-all', {}],
    ['C7-LC_ALL-C.UTF-8', { LC_ALL: 'C.UTF-8' }],
  ];
  for (const [label, locale] of cases) await everyLocale('C', label, locale);
}

// ---------------------------------------------------------------------------------------------
// D: English keys and Arabic text while a film plays
//
// NOT TESTED: the layout-switch key itself. The sandbox's X server ignores every keymap it is given
// (setxkbmap, xkbcomp and xdotool's key remapping all have no effect), so no second layout can be
// loaded and no Arabic key event can be produced. What is tested instead is what matters to this
// program: English keys reach the window while the film plays, Arabic text can be entered in it,
// the film is unaffected, and nothing in the process calls setlocale() to change a locale at any
// moment after start-up (the tracer sees every call, so a layout switch that did would show).
// ---------------------------------------------------------------------------------------------
if (only.has('D')) {
  const app = await launch('D-keyboard-input', { LANG: 'ar_SA.UTF-8' });
  const x = display.env;
  const writes = () => (probe ? readFileSync(app.probeLog, 'utf8').split('\n').filter((l) => /setlocale\(LC_[A-Z]+, "/.test(l)).length : null);
  try {
    await library(app);
    const { episodes } = await episodesOf(app);
    await play(app, episodes[0]);
    run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$', 'windowfocus'], x);
    await app.evaluate("(() => { const i = document.createElement('input'); i.id = 'layout-probe'; i.style.cssText = 'position:fixed;top:0;left:0;z-index:99999'; document.body.appendChild(i); i.focus(); return document.activeElement === i; })()");
    const typed = async (text) => {
      await app.evaluate("(() => { const i = document.getElementById('layout-probe'); i.value = ''; i.focus(); return true; })()");
      run('xdotool', ['type', '--delay', '80', text], x);
      await sleep(500);
      return app.evaluate("document.getElementById('layout-probe').value");
    };
    // Arabic cannot come from keys here (the X server ignores keymap changes), so it is inserted the way an
    // input method inserts it: as text, through the browser's editing command
    const inserted = async (text) =>
      app.evaluate(`(() => { const i = document.getElementById('layout-probe'); i.value = ''; i.focus(); document.execCommand('insertText', false, ${JSON.stringify(text)}); return i.value; })()`);
    const writesBefore = writes();
    const positionBefore = (await snapshot(app)).position;
    const english = await typed('noir');
    const arabic = await inserted('نوار');
    const english2 = await typed('film');
    const arabic2 = await inserted('فيلم');
    check('D', 'English typed on the keyboard arrives as typed', english === 'noir' && english2 === 'film', JSON.stringify({ english, english2 }));
    check('D', 'Arabic text can be entered in the window (inserted as text; the X server here cannot produce Arabic key events)', arabic === 'نوار' && arabic2 === 'فيلم', JSON.stringify({ arabic, arabic2 }));
    const after = await snapshot(app);
    check('D', 'the film kept playing through all of it', after.state === 'playing' && after.position > positionBefore + 1, `${positionBefore.toFixed(2)} s -> ${after.position.toFixed(2)} s`);
    if (probe) check('D', 'nothing called setlocale() to change a locale during the input (the tracer saw every call)', writes() === writesBefore, `${writesBefore} writes before, ${writes()} after`);
    await command(app, { type: 'pause' });
    await playUntil(app, (s) => s.state === 'paused', 'the pause to take effect');
    await command(app, { type: 'resume' });
    await playUntil(app, (s) => s.state === 'playing', 'playback to resume');
    check('D', 'pause and resume still work', true);
    await expectOnlyNumericIsC('D', app);
    check('D', 'libmpv never complained about the locale', !refused(app));
  } catch (e) {
    check('D', 'ran to the end', false, e.stack ?? e.message);
  } finally {
    await app.stop();
  }
}

// ---------------------------------------------------------------------------------------------
// E: nothing else broke
// ---------------------------------------------------------------------------------------------
if (only.has('E')) {
  const dataDir = mkdtempSync(path.join(work, 'data-persist-'));
  let app = await launch('E-regression-1', { LANG: 'en_US.UTF-8' }, { dataDir });
  let saved;
  try {
    check('E', 'start-up: the engine answers and the database is created', (await app.engine('settings_get')) !== null && existsSync(dataDir));
    await library(app);
    const page = await app.engine('library_list', { query: { limit: 50 } });
    check('E', 'scanning: the demo library is in the database', page.items.length >= 8, `${page.items.length} titles`);
    await waitFor(async () => (await app.engine('library_list', { query: { limit: 50 } })).items.some((m) => m.poster), { timeout: 60_000, interval: 500, label: 'artwork from the mock providers' });
    check('E', 'metadata: artwork arrived from the (mock) providers', true);
    const hits = await app.engine('search', { text: 'Night', limit: 10 });
    check('E', 'search finds titles', hits.length >= 1, `${hits.length} hits for "Night"`);
    // 20-second clips: a resume point has to be possible at all
    await app.engine('settings_update', { patch: { player: { seekStepSeconds: 7, resumeMinSeconds: 3 } } });
    check('E', 'settings: a change is stored and read back', (await app.engine('settings_get')).player.seekStepSeconds === 7);
    const { episodes } = await episodesOf(app);
    await play(app, episodes[0]);
    // 9 s: far enough from the end of a 20-second clip that a resume point is offered (the last 10 s count as "nearly finished")
    await command(app, { type: 'seekAbsolute', seconds: 9 });
    const seeked = await playUntil(app, (s) => s.position >= 8.5, 'the seek');
    check('E', 'playback: seeking moves the position', seeked.position >= 8.5 && seeked.position < 13, `${seeked.position.toFixed(2)} s`);
    await command(app, { type: 'pause' });
    const paused = await playUntil(app, (s) => s.state === 'paused', 'the pause');
    saved = paused.position;
    await sleep(1200);
    const still = await snapshot(app);
    check('E', 'playback: pausing holds the position', Math.abs(still.position - paused.position) < 0.2, `${paused.position.toFixed(2)} -> ${still.position.toFixed(2)}`);
    await app.engine('player_stop');
    const after = (await app.engine('media_episodes', { id: episodes[0].mediaId })).find((e) => e.id === episodes[0].id);
    check('E', 'progress is saved when playback stops', Math.abs(after.progress.positionSeconds - saved) < 1.5, `saved ${after.progress.positionSeconds.toFixed(2)} s, was at ${saved.toFixed(2)} s`);
    app.rememberEpisode = episodes[0];
    app.saved = saved;
    const lastEpisode = episodes[0];
    await app.stop();

    app = await launch('E-regression-2-restart', { LANG: 'en_US.UTF-8' }, { dataDir });
    const again = (await app.engine('media_episodes', { id: lastEpisode.mediaId })).find((e) => e.id === lastEpisode.id);
    check('E', 'progress survives a restart of the application', Math.abs(again.progress.positionSeconds - saved) < 1.5, `${again.progress.positionSeconds.toFixed(2)} s`);
    const resumed = await play(app, lastEpisode);
    check('E', 'playing it again resumes where it stopped', resumed.resumedFrom !== null && Math.abs(resumed.resumedFrom - saved) < 1.5, `resumedFrom ${resumed.resumedFrom}`);
    check('E', 'libmpv never complained about the locale', !refused(app));
  } catch (e) {
    check('E', 'ran to the end', false, e.stack ?? e.message);
  } finally {
    await app.stop();
  }
}

// ---------------------------------------------------------------------------------------------
await display.stop();
mock.kill('SIGTERM');
removeQuietly(work);
const failed = results.filter((r) => !r.ok);
writeFileSync(path.join(out, 'results.json'), JSON.stringify({ binary: bin, unfixed: before ?? null, launches, results }, null, 2));
console.log(`\n${results.length - failed.length} of ${results.length} checks passed (${launches} app launches). Evidence: ${out}`);
process.exit(failed.length ? 1 : 0);
