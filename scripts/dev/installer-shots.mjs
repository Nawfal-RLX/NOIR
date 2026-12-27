#!/usr/bin/env node
// The pictures the Windows installer shows on its "A look inside NOIR" pages, taken from the REAL application: the
// shell binary you give it, on a display of its own (Xvfb + i3), real libmpv, fake providers and a demo library of
// invented titles with generated artwork (tests/fixtures). Nothing here touches the real library, the real settings
// or the real display: the X server, the home folder and the data folder are all temporary, so this is the
// "installer preview profile" the pictures come from. Every picture is a photograph of that window: nothing is
// drawn, composed or retouched by this script.
//
//   node scripts/dev/installer-shots.mjs --bin path/to/noir --out /some/folder [--size 1440x900]
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): that is the channel
// the script uses to run JavaScript in the window and read the answer back.
//
// The five screens, in the order the installer shows them (one file each, `<out>/shot-1-home.png` ...):
//   1. home: "Continue watching" with progress marks, new arrivals, favourites
//   2. library: the poster shelf
//   3. one season of a series, with the season's own poster and the season buttons ("The Long Winter")
//   4. the episode list: thumbnails, a watched mark, a partly watched one with its progress
//   5. the player, playing a file of the demo library: subtitles on the picture, the controls showing
// A report (`installer-shots.json`) says what each picture shows and what the window reported while it was taken.
import { spawn } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureClips, createLibrary, writeVideo } from '../lib/demo-library.mjs';
import { extraCatalog, extraLibrary } from '../../tests/fixtures/seasons.mjs';
import { startApp, startDisplay, waitFor, sleep, screenshot, removeQuietly, run } from './real-window.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const outDir = path.resolve(opt('--out', process.cwd()));
const [width, height] = opt('--size', '1440x900').split('x').map(Number);
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_E2E_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so the script cannot run JavaScript in its window. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};
const pictures = [];

const work = mkdtempSync(path.join(tmpdir(), 'noir-shots-'));
const children = [];

// ---- the world the window lives in ----------------------------------------------------------------------
const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips);
for (const entry of extraLibrary()) for (const file of entry.files) writeVideo(clips, path.join(libraryDir, entry.folder, file));

/**
 * One file of the library is a real picture instead of the test pattern: a slow push-in on the backdrop of an
 * (invented) series, 40 seconds, with a subtitle track, so the player picture shows a film and not a test card. The
 * subtitle track is part of that demo file, like the subtitles of any release: its line is set a little above the
 * bottom edge (a style the file carries), which keeps it clear of the controls when they are showing. The player,
 * the controls and the subtitle drawing are the application's own.
 */
const showcase = path.join(work, 'clips', 'showcase.mkv');
{
  const art = path.join(root, 'tests', 'fixtures', 'art', 'moonlit-orchard-s1-backdrop.png');
  const ass = path.join(work, 'clips', 'showcase.ass');
  writeFileSync(
    ass,
    [
      '[Script Info]', 'ScriptType: v4.00+', 'PlayResX: 1280', 'PlayResY: 720', 'WrapStyle: 0', '',
      '[V4+ Styles]',
      'Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding',
      'Style: Default,DejaVu Sans,40,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2.2,1,2,60,60,170,1', '',
      '[Events]',
      'Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text',
      'Dialogue: 0,0:00:01.00,0:00:39.00,Default,,0,0,0,,Every lantern here remembers a name.',
      '',
    ].join('\n'),
  );
  const r = run('ffmpeg', [
    '-hide_banner', '-loglevel', 'error', '-y',
    '-loop', '1', '-framerate', '24', '-t', '40', '-i', art,
    '-f', 'lavfi', '-t', '40', '-i', 'sine=frequency=110:sample_rate=48000',
    '-i', ass,
    '-vf', "scale=1920:1080,zoompan=z='1+0.00018*on':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=1280x720:fps=24,format=yuv420p",
    '-map', '0:v', '-map', '1:a', '-map', '2:s',
    '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '24', '-g', '48', '-c:a', 'aac', '-b:a', '64k', '-c:s', 'ass',
    '-metadata:s:a:0', 'language=eng', '-metadata:s:s:0', 'language=eng',
    showcase,
  ]);
  if (!r.ok) throw new Error(`ffmpeg failed: ${r.err}`);
}
const orchardFile = path.join(libraryDir, 'Moonlit Orchard,anime', 'Season 1', 'Moonlit Orchard S01E01.mkv');
copyFileSync(showcase, orchardFile);
{
  // old enough that the scanner's "still being written" check does not hold it back (a copy is stamped with the time of the copy)
  const old = new Date(Date.now() - 30 * 60_000);
  utimesSync(orchardFile, old, old);
}

const catalogFile = path.join(work, 'catalog.json');
writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
const mockPort = 5100 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort), MOCK_CATALOG_EXTRA: catalogFile }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

const display = await startDisplay({ width, height });
const app = await startApp({
  bin,
  display,
  dataDir: path.join(work, 'data'),
  label: 'installer-shots',
  logDir: outDir,
  env: {
    RUST_LOG: 'info',
    NOIR_TMDB_API_BASE: `http://127.0.0.1:${mockPort}/3`,
    NOIR_TMDB_IMAGE_BASE: `http://127.0.0.1:${mockPort}/img`,
    NOIR_ANILIST_API_BASE: `http://127.0.0.1:${mockPort}/graphql`,
    TMDB_API_KEY: 'mock-key-not-a-real-credential-0000',
  },
});

const ui = (expr, opts) => app.evaluate(expr, opts);
const engine = (command, args) => app.engine(command, args);
const go = (hash) => ui(`(() => { location.hash = ${JSON.stringify(hash)}; return true; })()`);
const snapshot = () => engine('player_snapshot');
const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 30_000 });
/** Moves the pointer inside the window (the player shows its controls when it moves) and rests it off the picture. */
const pointer = (x, y) => run('xdotool', ['mousemove', String(x), String(y)], display.env);

/** Everything on the page that is a picture is in place (nothing half loaded), and the cross-fades are over. */
const picturesReady = (what) =>
  waitFor(
    async () =>
      (await ui(`(() => {
        const imgs = [...document.images].filter((i) => i.offsetParent !== null);
        const loading = imgs.filter((i) => !i.complete || i.naturalWidth === 0).length;
        const fading = document.querySelectorAll('.swap__layer--under').length;
        return loading === 0 && fading === 0;
      })()`).catch(() => false)) === true,
    { timeout: 20_000, interval: 250, label: `the pictures of ${what}` },
  ).catch(() => {});

const noErrors = () =>
  ui(`(() => {
    if (window.__errors) return true;
    window.__errors = [];
    window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message));
    window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason)));
    return true;
  })()`);

/** Takes the picture once the page has settled; the window paints in software, so it needs a moment. */
async function shoot(name, what, { wait = 1500 } = {}) {
  await sleep(wait);
  const file = path.join(outDir, `${name}.png`);
  screenshot(display, file);
  pictures.push({ file: `${name}.png`, shows: what });
  return file;
}

/** Scrolls whatever scrolls (the nearest scrollable parent of `selector`) by `dy`, or so that `selector` is `offset` px below the top. */
const scrollWith = (selector, { dy = null, offset = 24 }) =>
  ui(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return false;
    let node = el.parentElement;
    while (node && !(node.scrollHeight > node.clientHeight + 4 && /(auto|scroll)/.test(getComputedStyle(node).overflowY))) node = node.parentElement;
    const scroller = node ?? document.scrollingElement;
    const dy = ${JSON.stringify(dy)};
    if (dy !== null) scroller.scrollTop += dy;
    else scroller.scrollTop += el.getBoundingClientRect().top - scroller.getBoundingClientRect().top - ${offset};
    return true;
  })()`);
const scrollTo = (selector, offset = 24) => scrollWith(selector, { offset });

let exitCode = 0;
try {
  await app.ready(90_000);
  await noErrors();
  await engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 240_000, interval: 500, label: 'the first scan' });
  await engine('onboarding_complete');
  await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 180_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  // the clips are short: remember a place in them from the first few seconds on, and never run into the next episode
  await engine('settings_update', { patch: { player: { resumeMinSeconds: 3, autoplayNext: false } } });

  const page = await engine('library_list', { query: { limit: 100 } });
  const titles = page.items.map((m) => m.title);
  console.log(`[shots] the library: ${titles.length} titles: ${titles.join(', ')}`);
  const find = (needle) => page.items.find((m) => m.title.toLowerCase().includes(needle));
  const episodesOf = async (needle) => {
    const item = find(needle);
    if (!item) return [];
    const list = await engine('media_episodes', { id: item.id });
    return list.filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number);
  };
  check('the demo library holds the titles the pictures need', ['quiet company', 'tidewater signals', 'kinoko station', 'the glass harbor', 'iron garden academy', 'night ferry'].every((t) => find(t)), titles.join(', '));

  /** Watches `episode` up to `seconds`, then leaves: the engine keeps the place, and the home page lists it. */
  const watchTo = async (episode, seconds) => {
    await go(`#/watch/${episode.id}`);
    await settle('playing');
    await engine('player_command', { command: { type: 'seekAbsolute', seconds } });
    await waitFor(async () => (await snapshot()).position >= seconds - 0.6, { label: `the seek to ${seconds} s` });
    await go('#/');
    await waitFor(async () => (await snapshot())?.state === 'idle', { label: 'playback to stop', timeout: 20_000 });
  };
  const first = async (needle, n = 0, season) => (await episodesOf(needle)).filter((e) => season == null || e.season === season)[n];

  // what this person has been watching, oldest first: the home page puts the latest first
  const quiet = await episodesOf('quiet company');
  const tide = await episodesOf('tidewater signals');
  const history = [
    [await first('night ferry', 1), 6.5],
    [await first('iron garden academy', 2), 15],
    [await first('the glass harbor'), 7],
    [await first('kinoko station', 3), 8],
    [tide.find((e) => e.season === 2 && e.number === 1), 8],
    [quiet[1], 11],
  ];
  for (const [episode, seconds] of history) {
    if (!episode) throw new Error('an episode the history needs is missing from the library');
    await watchTo(episode, seconds);
  }
  // the first episode of Quiet Company is finished
  await engine('episode_watched', { id: quiet[0].id, watched: true });
  check('the places in six films and episodes were remembered', (await engine('home')).continueWatching.length >= 5, JSON.stringify((await engine('home')).continueWatching.map((c) => c.media.title)));

  // ---- 1. home ---------------------------------------------------------------------------------------------
  await go('#/');
  await picturesReady('the home page');
  pointer(width - 4, height - 4);
  // a little scroll, as a person makes: the captions under the first row of "Continue watching" come into view
  await scrollWith('#continue-title', { dy: 44 });
  await shoot('shot-1-home', 'Home: Continue watching with progress marks, below the featured title');

  // ---- 2. the library --------------------------------------------------------------------------------------
  await go('#/library');
  await picturesReady('the library');
  await shoot('shot-2-library', 'Library: the poster shelf of the demo library');

  // ---- 3. a season of a series -----------------------------------------------------------------------------
  const tideItem = find('tidewater signals');
  await go(`#/media/${tideItem.id}?season=2`);
  await waitFor(async () => (await ui(`!!document.querySelector('.dhead[data-scope="season"][data-season="2"]')`).catch(() => false)) === true, { label: 'Season 2 of Tidewater Signals', timeout: 20_000 });
  await picturesReady('the season page');
  await shoot('shot-3-season', 'A series season by season: "The Long Winter", Season 2 of Tidewater Signals, with its own poster');

  // ---- 4. the episode list ---------------------------------------------------------------------------------
  const quietItem = find('quiet company');
  await go(`#/media/${quietItem.id}`);
  await waitFor(async () => (await ui(`!!document.querySelector('#episodes-title')`).catch(() => false)) === true, { label: 'the episode list', timeout: 20_000 });
  await picturesReady('the episode list');
  await scrollTo('#episodes-title', 18);
  await picturesReady('the episode list, scrolled');
  await shoot('shot-4-episodes', 'Episodes: thumbnails, a watched mark, and a partly watched episode with its progress');

  // ---- 5. the player ---------------------------------------------------------------------------------------
  const orchard = await episodesOf('moonlit orchard');
  const showEpisode = orchard.find((e) => e.season === 1 && e.number === 1);
  check('the file the player shows is in the library', !!showEpisode, JSON.stringify(orchard.map((e) => [e.season, e.number, e.title])));
  await go(`#/watch/${showEpisode.id}`);
  await settle('playing');
  await engine('player_command', { command: { type: 'seekAbsolute', seconds: 9 } });
  await waitFor(async () => (await snapshot()).position >= 8.5, { label: 'the seek to 9 s' });
  await sleep(3600); // the controls fade after a while: they come back with the pointer
  pointer(Math.round(width * 0.55), Math.round(height * 0.55));
  await sleep(150);
  pointer(Math.round(width * 0.56), Math.round(height * 0.57));
  await sleep(500);
  await shoot('shot-5-player', 'The player: a file of the demo library playing, with its subtitle and the controls showing', { wait: 300 });
  check('the player was playing when the picture was taken', (await snapshot()).state === 'playing', JSON.stringify(await snapshot()));

  const errors = await ui('window.__errors').catch((e) => [String(e)]);
  check('the page reported no script errors', JSON.stringify(errors) === '[]', JSON.stringify(errors));
} catch (e) {
  check('the pictures were taken', false, e && e.stack ? e.stack : String(e));
} finally {
  await app.stop().catch(() => {});
  await display.stop().catch(() => {});
  for (const c of children) {
    try {
      c.kill('SIGTERM');
    } catch {
      /* gone */
    }
  }
  const failed = results.filter((r) => !r.ok);
  console.log(`\n${pictures.length} pictures, ${results.length - failed.length}/${results.length} checks passed${failed.length ? `; failed: ${failed.map((f) => f.name).join(' | ')}` : ''}`);
  writeFileSync(path.join(outDir, 'installer-shots.json'), JSON.stringify({ bin: path.basename(bin), display: `${width}x${height}`, pictures, results }, null, 2));
  exitCode = failed.length ? 1 : 0;
  removeQuietly(work);
}
process.exit(exitCode);
