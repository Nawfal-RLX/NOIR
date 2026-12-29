#!/usr/bin/env node
// The screenshot of the film in the REAL desktop window: the shell binary you give it, on a display of its own (Xvfb +
// the i3 window manager), real libmpv painting the film into the window, the real GTK "Save" dialog. Nothing here touches
// the real library, the real settings or the real display: the X server, the home folder and the data folder are all
// temporary.
//
//   node scripts/dev/real-window-screenshot.mjs --bin path/to/noir --out /some/folder
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): that is the channel the
// script uses to run JavaScript in the window and read the answer back. Keys are sent through the X server (xdotool), like
// a person's, and the pictures are taken of the X screen, like a person looking at it.
//
// What it does, and checks, in order:
//   1. Ctrl+Shift+S while a film plays: the real Save dialog opens, titled "Save Screenshot"; behind it the page has hidden
//      every control (read from the page) and the film is paused on one frame (read from the engine) and stays there
//   2. the screen itself, while the dialog is open: the strip of the window where the controls are shows only the film (it
//      is compared with the saved picture, and, as a control, with the screen while the controls were showing)
//   3. a path typed into the dialog: the file is written there, it is a PNG of the film's own size, it is that frame of the
//      clip (brightness, as in tests/e2e/screenshot.test.mjs), the film plays on, the controls are back, a note says so
//   4. the dialog opens in the folder used last with a name made from the title, the episode and the time: Enter alone saves
//   5. Escape in the dialog: nothing is saved, the film plays on
//   6. a film that was paused stays paused
//   7. full screen (the window manager's own state): the same, and the window is still full screen afterwards
//   8. a shortcut chosen in Settings (written to the engine, as the Settings screen does) is the one that works from then on
//   9. the Arabic keyboard layout, with the same physical key
//  10. the window still answers, the program still runs, the page reported no script errors
// Pictures of the screen are written next to the report. It exits with 1 if anything failed.
//
// This is X11 under i3 on a virtual display with GTK's dialog. It says nothing about Windows (the native Windows Save dialog
// has never been run from a script like this one) or about a compositing window manager or Wayland.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureClips, createLibrary } from '../lib/demo-library.mjs';
import { I3_CONFIG, startApp, startDisplay, waitFor, sleep, screenshot, noirWindow, removeQuietly, run } from './real-window.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'screenshot-window');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_E2E_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so the script cannot run JavaScript in its window. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

const SCREEN = { width: 1440, height: 900 };
const FPS = 24; // the demo clips are 24 frames a second, 320x180
const FILM = { width: 320, height: 180 };
const OVERLAYS = '.player__top,.player__bottom,.player__scrim,.osd-live,.player__busy,.resume-chip,.upnext,.player__panel,.toasts,.menu';

const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};
const note = (text) => console.log(`      ${text}`);

const work = mkdtempSync(path.join(tmpdir(), 'noir-shot-win-'));
const pictures = path.join(work, 'pictures'); // where the pictures go
mkdirSync(pictures);
const frames = path.join(work, 'frames');
mkdirSync(frames);
const children = [];

// two-minute clips: the film must still be playing at the last step
const clips = ensureClips(path.join(work, 'clips'), 120);
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series'] });

const mockPort = 4900 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

// ---- looking at pictures, with ffmpeg ---------------------------------------------------------------------------------
function pngSize(file) {
  const b = readFileSync(file);
  if (b.length < 24 || b.readUInt32BE(0) !== 0x89504e47) return null;
  return { width: b.readUInt32BE(16), height: b.readUInt32BE(20) };
}
const psnr = (a, b, graph) => {
  const r = spawnSync('ffmpeg', ['-hide_banner', '-i', a, '-i', b, '-lavfi', graph, '-f', 'null', '-'], { encoding: 'utf8' });
  const m = /average:(inf|[\d.]+)/.exec(r.stderr);
  if (!m) throw new Error(`ffmpeg could not compare ${a} with ${b}: ${r.stderr.slice(-300)}`);
  return m[1] === 'inf' ? Infinity : Number(m[1]);
};
/** Which frame of the clip a picture is, by brightness: the best one, the runner-up, and the frame's time. */
function whichFrame(clip, picture, position, tag) {
  const first = Math.max(0, Math.round(position * FPS) - 4);
  const prefix = path.join(frames, `${tag}-${first}`);
  const r = spawnSync('ffmpeg', ['-v', 'error', '-y', '-ss', String((first - 0.5) / FPS), '-i', clip, '-frames:v', '9', '-fps_mode', 'passthrough', `${prefix}-%02d.png`], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(r.stderr);
  const scores = [];
  for (let i = 1; i <= 9; i++) scores.push({ frame: first + i - 1, db: psnr(picture, `${prefix}-0${i}.png`, '[0:v]format=gray[a];[1:v]format=gray[b];[a][b]psnr') });
  scores.sort((a, b) => b.db - a.db);
  return { best: scores[0], runnerUp: scores[1], time: scores[0].frame / FPS };
}

/** One whole run: a display, the app, the checks. */
async function main() {
  const display = await startDisplay({ width: SCREEN.width, height: SCREEN.height, i3Config: I3_CONFIG });
  const x = display.env;
  const app = await startApp({
    bin,
    display,
    dataDir: path.join(work, 'data'),
    label,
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
  const shot = (what) => screenshot(display, path.join(outDir, `${label}-${what}.png`));
  const snapshot = () => engine('player_snapshot');
  const settle = (state, timeout = 30_000) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout });
  const settingsNow = () => engine('settings_get');

  // ---- what a person does ----------------------------------------------------------------------------------------------
  const win = () => noirWindow(display);
  const focusNoir = () => run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$', 'windowfocus'], x);
  const press = async (k) => {
    focusNoir();
    await sleep(200);
    run('xdotool', ['key', '--clearmodifiers', k], x);
  };
  const wake = async () => {
    const w = win();
    const mx = Math.round(w.x + w.width / 2);
    const my = Math.round(w.y + w.height / 2);
    run('xdotool', ['mousemove', String(mx), String(my - 40)], x);
    await sleep(150);
    run('xdotool', ['mousemove', String(mx + 6), String(my - 34)], x);
    await sleep(450);
  };
  /** A dialog of the given title, if one is open: its window id, where it is on the screen, and what the window manager was told about it. */
  const dialog = (title = 'Save Screenshot') => {
    const id = run('xdotool', ['search', '--onlyvisible', '--name', `^${title}$`], x).out.split('\n').filter(Boolean).pop();
    if (!id) return null;
    const info = run('xwininfo', ['-id', id], x).out;
    const num = (l) => Number((info.match(new RegExp(`${l}:\\s+(-?\\d+)`)) ?? [])[1]);
    const props = run('xprop', ['-id', id, 'WM_TRANSIENT_FOR', '_NET_WM_STATE'], x).out;
    const transient = /WM_TRANSIENT_FOR\(WINDOW\): window id # (0x[0-9a-f]+)/i.exec(props);
    return {
      id,
      x: num('Absolute upper-left X'),
      y: num('Absolute upper-left Y'),
      width: num('Width'),
      height: num('Height'),
      transientFor: transient ? Number(transient[1]) : null,
      modal: /_NET_WM_STATE_MODAL/.test(props),
    };
  };
  const dialogOpens = (what, title) => waitFor(() => dialog(title), { timeout: 20_000, interval: 150, label: what });
  const dialogCloses = (what, title) => waitFor(() => !dialog(title), { timeout: 20_000, interval: 150, label: what });
  const typeIntoDialog = async (text) => {
    const d = dialog();
    run('xdotool', ['windowfocus', d.id], x);
    await sleep(300);
    run('xdotool', ['key', '--clearmodifiers', 'ctrl+a'], x);
    await sleep(120);
    run('xdotool', ['type', '--clearmodifiers', '--delay', '25', text], x);
    await sleep(350);
  };
  const keyInDialog = async (key, title) => {
    const d = dialog(title);
    run('xdotool', ['windowfocus', d.id], x);
    await sleep(250);
    run('xdotool', ['key', '--clearmodifiers', key], x);
  };

  // ---- what the page and the engine say --------------------------------------------------------------------------------
  const capturing = () => ui(`document.documentElement.classList.contains('is-capturing')`);
  const overlaysShown = () =>
    ui(`[...document.querySelectorAll(${JSON.stringify(OVERLAYS)})].filter((el) => getComputedStyle(el).visibility !== 'hidden').map((el) => el.className)`);
  const controlsVisible = () => ui(`(() => { const b = document.querySelector('.player__bottom'); return !!b && getComputedStyle(b).visibility === 'visible' && Number(getComputedStyle(b).opacity) > 0.9; })()`);
  const toastText = () => ui(`(() => [...document.querySelectorAll('.toast')].map((t) => t.innerText.replace(/\\s+/g, ' ')).join(' | '))()`);
  const dismissToasts = () => ui(`(() => { document.querySelectorAll('.toast__close').forEach((b) => b.click()); return true; })()`);
  const fullscreenIs = (want, what) => waitFor(() => win()?.fullscreen === want, { timeout: 8_000, interval: 100, label: what });
  const picturesNow = () => readdirSync(pictures).filter((f) => !f.startsWith('.')).sort();

  // ---- what is on the screen ---------------------------------------------------------------------------------------------
  /** Where the film is on the screen: 16:9, as wide as the window, with bars above and below. */
  const filmPlace = () => {
    const w = win();
    const height = Math.round((w.width * FILM.height) / FILM.width);
    return { x: w.x, width: w.width, top: w.y + Math.round((w.height - height) / 2), height };
  };
  /**
   * The parts of the film's place that a dialog leaves free: the columns to its left and right. A comparison of the screen with
   * a picture of the film is made there (the dialog is large, and in the middle).
   */
  const freeColumns = (dlg) => {
    const f = filmPlace();
    const columns = [];
    const leftWidth = dlg ? dlg.x - f.x : 0;
    const rightWidth = dlg ? f.x + f.width - (dlg.x + dlg.width) : 0;
    if (leftWidth >= 60) columns.push({ x: f.x, width: leftWidth });
    if (rightWidth >= 60) columns.push({ x: dlg.x + dlg.width, width: rightWidth });
    return columns;
  };
  /** Brightness PSNR between those columns of a picture of the screen and the same columns of a picture of the film stretched over its place. */
  const columnsAgainst = (screenFile, picture, columns) => {
    const f = filmPlace();
    const each = columns.map((c) => {
      const graph = `[0:v]crop=${c.width}:${f.height}:${c.x}:${f.top},format=gray[a];[1:v]scale=${f.width}:${f.height}:flags=bicubic,crop=${c.width}:${f.height}:${c.x - f.x}:0,format=gray[b];[a][b]psnr`;
      return psnr(screenFile, picture, graph);
    });
    return each.length ? Math.min(...each) : NaN;
  };
  /** Which frame of the clip is on the screen, judged by those columns: the best, and the runner-up. */
  const frameOnScreen = (screenFile, clip, around, columns, tag) => {
    const first = Math.max(0, Math.round(around * FPS) - 4);
    const prefix = path.join(frames, `${tag}-${first}`);
    const r = spawnSync('ffmpeg', ['-v', 'error', '-y', '-ss', String((first - 0.5) / FPS), '-i', clip, '-frames:v', '9', '-fps_mode', 'passthrough', `${prefix}-%02d.png`], { encoding: 'utf8' });
    if (r.status !== 0) throw new Error(r.stderr);
    const scores = [];
    for (let i = 1; i <= 9; i++) scores.push({ frame: first + i - 1, db: columnsAgainst(screenFile, `${prefix}-0${i}.png`, columns) });
    scores.sort((a, b) => b.db - a.db);
    return { best: scores[0], runnerUp: scores[1] };
  };

  try {
    await app.ready(90_000);
    await engine('root_add', { path: libraryDir, label: null });
    await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
    await engine('onboarding_complete');
    await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
    await engine('settings_update', { patch: { player: { autoplayNext: false, resumeMinSeconds: 3 } } });
    const page = await engine('library_list', { query: { limit: 50 } });
    const show = page.items.find((m) => m.title.toLowerCase().includes('quiet company'));
    const episodes = show ? (await engine('media_episodes', { id: show.id })).filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number) : [];
    check('the demo library has an episode to watch', episodes.length >= 1, JSON.stringify(page.items.map((m) => m.title)));
    const episode = episodes[0];
    await ui(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
    await sleep(2500);
    await app.ready(90_000);
    await ui(`(() => { window.__errors = []; window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message)); window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason))); return true; })()`);

    /** Opens the episode from the start and waits until it plays past `seconds`. */
    const open = async (seconds = 6) => {
      await engine('player_stop').catch(() => {});
      await engine('episode_watched', { id: episode.id, watched: false });
      // the player screen opens a film when it appears: leave it first, or the same address changes nothing
      await go('#/');
      await sleep(700);
      await go(`#/watch/${episode.id}`);
      await settle('playing');
      await waitFor(async () => (await snapshot()).position >= seconds, { label: `the film to reach ${seconds} s`, timeout: 40_000 });
      await sleep(300);
    };
    const keepsStill = async (what, ms = 1500) => {
      const a = await snapshot();
      await sleep(ms);
      const b = await snapshot();
      check(what, a.state === 'paused' && b.state === 'paused' && a.position === b.position, `${a.state} ${a.position} -> ${b.state} ${b.position}`);
      return b;
    };

    // ---- the controls, for comparison: paused, controls showing, nothing else -------------------------------------------
    await open(8);
    await press('space');
    await settle('paused');
    await wake();
    check('(for comparison) the controls are showing on a paused film', await controlsVisible());
    // the engine can give a picture of this very frame: a capture that is cancelled at once, kept as the reference
    const reference = path.join(work, 'reference.png');
    const refShot = await engine('player_capture_frame');
    await engine('player_capture_finish', { token: refShot.token, destination: reference });
    const withControls = shot('0-controls-showing');
    await press('space');
    await settle('playing');
    await engine('player_stop').catch(() => {});

    // ---- 1-3. the chord, the dialog, a typed path ------------------------------------------------------------------------
    await open(8);
    await wake();
    check('the controls are showing before the key', await controlsVisible());
    const typed = path.join(pictures, 'typed-in-the-dialog.png');
    await press('ctrl+shift+s');
    const d1 = await dialogOpens('the Save dialog');
    check('Ctrl+Shift+S opens the real Save dialog (titled "Save Screenshot")', !!d1);
    check('... it is a modal child of the NOIR window (transient for it), which is what a window manager needs to show it above a full-screen window', d1.transientFor === Number(win().id) && d1.modal, JSON.stringify({ dialog: d1, noir: win().id }));
    await sleep(500);
    check('... and the page has hidden the interface (class on the page)', (await capturing()) === true);
    const left = await overlaysShown();
    check('... every control, shading, note and panel is hidden', JSON.stringify(left) === '[]', JSON.stringify(left));
    const frozen = await keepsStill('... and the film is paused and stays on that frame while the dialog is open');
    const dialogRect = dialog();
    const dialogShot = shot('1-dialog-open');
    const columns = freeColumns(dialogRect);
    note(`the dialog is ${dialogRect.width}x${dialogRect.height} at ${dialogRect.x},${dialogRect.y}; the film shows in ${columns.length} free column(s) beside it`);
    check('... part of the film is left uncovered beside the dialog, to look at', columns.length >= 1, JSON.stringify(dialogRect));
    const withControlsDb = columnsAgainst(withControls, reference, columns);

    await typeIntoDialog(typed);
    await keyInDialog('Return');
    await dialogCloses('the dialog to close').catch(async () => {
      note('the dialog was still open after Enter: pressing it once more (an open completion list takes the first one)');
      await keyInDialog('Return');
      await dialogCloses('the dialog to close');
    });
    check('Enter in the dialog closes it', !dialog());
    await waitFor(() => existsSync(typed), { timeout: 15_000, label: 'the picture to be saved' }).then(
      () => check('the picture is saved where it was typed', true),
      (e) => check('the picture is saved where it was typed', false, `${e.message}; ${JSON.stringify(picturesNow())}`),
    );
    await settle('playing', 20_000).then(
      () => check('the film plays on by itself', true),
      async (e) => check('the film plays on by itself', false, `${e.message}; ${JSON.stringify(await snapshot())}`),
    );
    check('the interface is back (nothing hidden any more)', (await capturing()) === false);
    check('a note says where it went', /Screenshot saved/.test(await toastText()), await toastText());
    await wake();
    check('the controls come back', await controlsVisible());
    if (existsSync(typed)) {
      check('the file is a PNG of the film\'s own size (320x180)', JSON.stringify(pngSize(typed)) === JSON.stringify(FILM), JSON.stringify(pngSize(typed)));
      const m = whichFrame(episode.filePath, typed, frozen.position, 'typed');
      note(`frame ${m.best.frame} of the clip (${m.time.toFixed(3)} s); the film stopped at ${frozen.position.toFixed(3)} s; brightness ${m.best.db.toFixed(1)} dB (next best ${m.runnerUp.db.toFixed(1)} dB)`);
      const offset = (m.time - frozen.position) * FPS;
      check('the picture is the frame the film stopped on (this window: the frame at the stopped time, or the one next to it)', offset > -1.6 && offset < 1.6 && m.best.db >= 38 && m.best.db > m.runnerUp.db + 8, `offset ${offset.toFixed(2)} frames; ${m.best.db.toFixed(1)} dB vs ${m.runnerUp.db.toFixed(1)} dB`);
      // and the screen, while the dialog was open, showed that very frame, and nothing of the interface over it
      const onScreen = columnsAgainst(dialogShot, typed, columns);
      note(`the part of the film left uncovered beside the dialog, against the saved picture: ${onScreen.toFixed(1)} dB (the same part with the controls showing, against its own frame: ${withControlsDb.toFixed(1)} dB)`);
      check(
        'the screen showed only the film while the dialog was open (what is visible of it is the saved picture, with no controls or shading on it)',
        columns.length >= 1 && onScreen > withControlsDb + 4,
        `${onScreen.toFixed(1)} dB with the dialog open, ${withControlsDb.toFixed(1)} dB with the controls showing`,
      );
      const seen = frameOnScreen(dialogShot, episode.filePath, frozen.position, columns, 'screen');
      note(`the frame on the screen while the dialog was open: ${seen.best.frame} (${(seen.best.frame / FPS).toFixed(3)} s), ${seen.best.db.toFixed(1)} dB, next best ${seen.runnerUp.db.toFixed(1)} dB; the saved picture is frame ${m.best.frame}; the engine's clock said ${frozen.position.toFixed(3)} s (frame ${Math.round(frozen.position * FPS)})`);
      check('the saved picture is the frame that was on the screen', seen.best.frame === m.best.frame, `the screen showed frame ${seen.best.frame}, the file is frame ${m.best.frame}`);
    }
    shot('2-after-saving');
    await dismissToasts();

    // ---- 4. the folder used last, a name made from the film: Enter alone ------------------------------------------------
    await wake();
    await press('ctrl+shift+s');
    await dialogOpens('the second Save dialog');
    await sleep(500);
    const second = await snapshot();
    check('the film is paused again for the second picture', second.state === 'paused', second.state);
    shot('3-second-dialog');
    await keyInDialog('Return');
    await dialogCloses('the second dialog to close').catch(async () => {
      await keyInDialog('Return');
      await dialogCloses('the second dialog to close');
    });
    await sleep(800);
    const named = picturesNow().filter((f) => f !== 'typed-in-the-dialog.png');
    check('Enter alone saves into the folder used last, under a name made from the title, the episode and the time', named.length === 1 && /^Quiet Company - S01E01 - \d\d-\d\d-\d\d\.png$/.test(named[0]), JSON.stringify(picturesNow()));
    check('... and the engine remembers the folder', (await settingsNow()).screenshot.lastDirectory === pictures, (await settingsNow()).screenshot.lastDirectory);
    await settle('playing', 20_000).catch(() => {});
    await dismissToasts();

    // ---- 5. Escape --------------------------------------------------------------------------------------------------------
    const beforeCancel = picturesNow();
    await press('ctrl+shift+s');
    await dialogOpens('the third Save dialog');
    await sleep(400);
    check('the film is paused while the dialog is open', (await snapshot()).state === 'paused');
    await keyInDialog('Escape');
    await dialogCloses('the dialog to close after Escape');
    await settle('playing', 20_000).then(
      () => check('Escape in the dialog: the film plays on', true),
      async (e) => check('Escape in the dialog: the film plays on', false, `${e.message}; ${JSON.stringify(await snapshot())}`),
    );
    await sleep(600);
    check('... nothing was saved', JSON.stringify(picturesNow()) === JSON.stringify(beforeCancel), JSON.stringify(picturesNow()));
    check('... the interface is back, and no note says anything was saved', (await capturing()) === false && !/Screenshot saved/.test(await toastText()), await toastText());

    // ---- 6. a film that was paused stays paused ---------------------------------------------------------------------------
    await press('space');
    await settle('paused');
    const pausedAt = await snapshot();
    await press('ctrl+shift+s');
    await dialogOpens('the Save dialog on a paused film');
    await sleep(400);
    check('(paused film) the interface is hidden while the dialog is open', (await capturing()) === true && JSON.stringify(await overlaysShown()) === '[]');
    await keyInDialog('Escape');
    await dialogCloses('the dialog to close');
    await sleep(1500);
    const stillPaused = await snapshot();
    check('(paused film) it is left paused, on the same frame', stillPaused.state === 'paused' && stillPaused.position === pausedAt.position, `${pausedAt.state} ${pausedAt.position} -> ${stillPaused.state} ${stillPaused.position}`);
    check('(paused film) its controls are back', (await capturing()) === false && (await controlsVisible()));
    await press('space');
    await settle('playing');

    // ---- 7. full screen ---------------------------------------------------------------------------------------------------
    await press('f');
    await fullscreenIs(true, 'F to put the window into full screen');
    await sleep(1000);
    await wake();
    const fsPath = path.join(pictures, 'in-full-screen.png');
    // what the window manager does with the window's full-screen state around the dialog: every change, with its time
    const fsLog = [];
    let fsLast = win()?.fullscreen;
    const fsStart = Date.now();
    fsLog.push(`${0}ms:${fsLast}`);
    const fsPoll = setInterval(() => {
      const now = win()?.fullscreen;
      if (now !== fsLast) {
        fsLast = now;
        fsLog.push(`${Date.now() - fsStart}ms:${now}`);
      }
    }, 80);
    await ui(`(() => { window.__keys = []; window.addEventListener('keydown', (e) => window.__keys.push({ code: e.code, key: e.key, ctrl: e.ctrlKey, shift: e.shiftKey, alt: e.altKey, meta: e.metaKey, prevented: e.defaultPrevented, target: e.target && (e.target.tagName + '.' + e.target.className) }), true); return true; })()`);
    await press('ctrl+shift+s');
    await dialogOpens('the Save dialog in full screen').catch(async (e) => {
      note(`keys the page heard: ${JSON.stringify(await ui('window.__keys').catch(() => null))}; capturing=${await capturing().catch(() => '?')}; window ${JSON.stringify(win())}`);
      throw e;
    });
    await sleep(500);
    check('(full screen) the interface is hidden and the film paused while the dialog is open', (await capturing()) === true && JSON.stringify(await overlaysShown()) === '[]' && (await snapshot()).state === 'paused');
    const fsDialog = dialog();
    check('(full screen) the dialog is on screen, inside the screen, over the full-screen window', !!fsDialog && fsDialog.x >= 0 && fsDialog.y >= 0 && fsDialog.x + fsDialog.width <= SCREEN.width + 2 && win()?.fullscreen === true, JSON.stringify(fsDialog));
    shot('4-fullscreen-dialog');
    await typeIntoDialog(fsPath);
    await keyInDialog('Return');
    await dialogCloses('the dialog to close').catch(async () => {
      await keyInDialog('Return');
      await dialogCloses('the dialog to close');
    });
    await waitFor(() => existsSync(fsPath), { timeout: 15_000, label: 'the picture to be saved in full screen' }).then(
      () => check('(full screen) the picture is saved', JSON.stringify(pngSize(fsPath)) === JSON.stringify(FILM), JSON.stringify(pngSize(fsPath))),
      (e) => check('(full screen) the picture is saved', false, e.message),
    );
    await settle('playing', 20_000).then(
      () => check('(full screen) the film plays on', true),
      (e) => check('(full screen) the film plays on', false, e.message),
    );
    clearInterval(fsPoll);
    note(`full-screen state of the NOIR window over time (from the key press): ${fsLog.join(' -> ')}`);
    check('(full screen) the window is still in full screen, and the interface is back', win()?.fullscreen === true && (await capturing()) === false, JSON.stringify(win()));

    // the "choose a folder" dialog (adding a library folder) has the same problem and the same cure: in full screen too
    const FOLDER_TITLE = 'Choose Your Media Folder';
    const askFolder = () =>
      ui(`(() => { window.__folder = undefined; window.__TAURI_INTERNALS__.invoke('choose_folder', { request: { title: ${JSON.stringify(FOLDER_TITLE)}, directory: ${JSON.stringify(pictures)} } }).then((v) => { window.__folder = { v }; }, (e) => { window.__folder = { e: String(e) }; }); return true; })()`);
    await askFolder();
    await dialogOpens('the folder dialog in full screen', FOLDER_TITLE).then(
      () => check('(full screen) the "choose a folder" dialog shows too, as a modal child of the window', !!dialog(FOLDER_TITLE) && dialog(FOLDER_TITLE).transientFor === Number(win().id) && dialog(FOLDER_TITLE).modal && win().fullscreen, JSON.stringify(dialog(FOLDER_TITLE))),
      (e) => check('(full screen) the "choose a folder" dialog shows too, as a modal child of the window', false, e.message),
    );
    if (dialog(FOLDER_TITLE)) {
      shot('5-folder-dialog');
      await keyInDialog('Escape', FOLDER_TITLE);
      await dialogCloses('the folder dialog to close', FOLDER_TITLE);
      const cancelled = await waitFor(() => ui('window.__folder'), { timeout: 10_000, label: 'the answer of the folder dialog' }).catch(() => null);
      check('(full screen) cancelling the folder dialog answers "nothing chosen"', cancelled && cancelled.v === null, JSON.stringify(cancelled));
    }
    await askFolder();
    await dialogOpens('the folder dialog again', FOLDER_TITLE).catch(() => {});
    if (dialog(FOLDER_TITLE)) {
      await keyInDialog('Return', FOLDER_TITLE); // the folder offered (the pictures folder) is the one selected
      await dialogCloses('the folder dialog to close', FOLDER_TITLE).catch(() => {});
      const chosen = await waitFor(() => ui('window.__folder'), { timeout: 10_000, label: 'the answer of the folder dialog' }).catch(() => null);
      check('(full screen) choosing in the folder dialog answers with that folder', chosen && typeof chosen.v === 'string' && path.resolve(chosen.v) === path.resolve(pictures), JSON.stringify(chosen));
    }
    await press('f');
    await fullscreenIs(false, 'F to leave full screen');
    await sleep(600);
    await dismissToasts();

    // ---- 8. a shortcut chosen in Settings ---------------------------------------------------------------------------------
    await engine('settings_update', { patch: { screenshot: { shortcut: 'Ctrl+Alt+K' } } });
    await sleep(800);
    await press('ctrl+shift+s');
    await sleep(1800);
    check('(chosen shortcut) the old one does nothing now', !dialog() && (await snapshot()).state === 'playing');
    await press('ctrl+alt+k');
    await dialogOpens('the Save dialog from the chosen shortcut').then(
      () => check('(chosen shortcut) Ctrl+Alt+K opens the Save dialog', true),
      (e) => check('(chosen shortcut) Ctrl+Alt+K opens the Save dialog', false, e.message),
    );
    if (dialog()) {
      await keyInDialog('Escape');
      await dialogCloses('the dialog to close');
    }
    await settle('playing', 20_000).catch(() => {});
    await engine('settings_update', { patch: { screenshot: { shortcut: 'Ctrl+Shift+S' } } });
    await sleep(800);

    // ---- 9. the Arabic keyboard layout, the same physical key -------------------------------------------------------------
    const layout = run('setxkbmap', ['-display', display.display, '-layout', 'ara'], x);
    check('(Arabic layout) the keyboard layout could be switched to Arabic', layout.ok, layout.err);
    if (layout.ok) {
      await sleep(500);
      focusNoir();
      await sleep(250);
      // the physical S key, which on this layout is the letter س
      run('xdotool', ['key', '--clearmodifiers', 'ctrl+shift+Arabic_seen'], x);
      await dialogOpens('the Save dialog with the Arabic layout').then(
        () => check('(Arabic layout) the same physical key (س) opens the Save dialog', true),
        (e) => check('(Arabic layout) the same physical key (س) opens the Save dialog', false, e.message),
      );
      run('setxkbmap', ['-display', display.display, '-layout', 'us'], x);
      await sleep(400);
      if (dialog()) {
        await keyInDialog('Escape');
        await dialogCloses('the dialog to close');
      }
      await settle('playing', 20_000).catch(() => {});
    }

    // ---- 10. still alive --------------------------------------------------------------------------------------------------
    check('the window still answers', (await ui('1 + 1', { timeout: 8_000 }).catch(() => null)) === 2);
    const errors = await ui('window.__errors').catch((e) => [String(e)]);
    check('the page reported no script errors', JSON.stringify(errors) === '[]', JSON.stringify(errors));
    check('the program is still running', app.exited() === null, JSON.stringify(app.exited()));
  } catch (e) {
    check('the check ran to the end', false, e && e.stack ? e.stack : String(e));
    try {
      shot('error');
    } catch {
      /* no screen */
    }
  } finally {
    await app.stop().catch(() => {});
    await display.stop().catch(() => {});
  }
}

try {
  await main();
} finally {
  for (const c of children) {
    try {
      c.kill('SIGTERM');
    } catch {
      /* gone */
    }
  }
  const failed = results.filter((r) => !r.ok);
  console.log(`\n${results.length - failed.length}/${results.length} checks passed${failed.length ? `; failed: ${failed.map((f) => f.name).join(' | ')}` : ''}`);
  writeFileSync(path.join(outDir, `${label}.json`), JSON.stringify({ bin, screen: SCREEN, results }, null, 2));
  removeQuietly(work);
  process.exitCode = failed.length ? 1 : 0;
}
process.exit(process.exitCode ?? 0);
