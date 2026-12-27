#!/usr/bin/env node
// Full screen in the REAL desktop window: the shell binary you give it, on a display of its own (Xvfb + the i3 window
// manager), real libmpv, a demo library of real (tiny) videos. Nothing here touches the real library, the real settings
// or the real display: the X server, the home folder and the data folder are all temporary.
//
//   node scripts/dev/real-window-fullscreen.mjs --bin path/to/noir --out /some/folder
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): that is the channel the
// script uses to run JavaScript in the window and read the answer back. Keys and the mouse are sent through the X server
// (xdotool), like a person's, and what the window manager did is read from the window itself (`_NET_WM_STATE_FULLSCREEN`
// and its size on the screen), not from what the page says.
//
// It runs the same checks twice, in the two ways i3 can hold the window:
//   tiled     i3's default: the window fills the screen anyway, so only the full-screen *state* tells the two apart
//   floating  a window of 1000x700 in the middle: full screen has to make it the size of the screen, and leaving has to
//             give it back its size
// and, in each:
//   1. F puts the window into full screen: the window manager's state says so, it fills the screen, the player's button
//      says "Leave full screen", the film keeps playing and the picture on the screen is not black
//   2. F again leaves it; the window has its old size
//   3. F then Esc leaves full screen and stays in the player; a second Esc leaves the player
//   4. a double click on the picture enters full screen, another leaves it
//   5. a click on the "Full screen" button enters it, a click on "Leave full screen" leaves it
//   6. the window manager changes it on its own (i3-msg, which is what Mod+f does): the player's button follows, both ways;
//      Esc then leaves full screen without leaving the player, and F leaves it at the first press
//   7. leaving the player while in full screen leaves full screen
//   8. the window still answers, and the page reported no script errors
// Pictures of the screen are written next to the report. It exits with 1 if anything failed.
//
// This is X11 under i3 on a virtual display. It says nothing about Windows (the Windows build has not been run through a
// script like this one) or about a compositing window manager or Wayland.
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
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
const label = opt('--label', 'fullscreen-window');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_E2E_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so the script cannot run JavaScript in its window. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

const SCREEN = { width: 1440, height: 900 };
const FLOAT = { width: 1000, height: 700 };
/** a window that is held floating by i3, in the middle of the screen */
const FLOATING_CONFIG = `${I3_CONFIG}for_window [class="(?i)^noir$"] floating enable, resize set ${FLOAT.width} ${FLOAT.height}, move position center
for_window [title="^NOIR$"] floating enable, resize set ${FLOAT.width} ${FLOAT.height}, move position center
`;

const results = [];
let current = '';
const check = (name, ok, detail = '') => {
  const full = `${current}: ${name}`;
  results.push({ name: full, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${full}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};

const work = mkdtempSync(path.join(tmpdir(), 'noir-fullscreen-win-'));
const children = [];

// two-minute clips: the film must still be playing at the last step
const clips = ensureClips(path.join(work, 'clips'), 120);
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series'] });

const mockPort = 4900 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

/** One whole run: a display, the app, the checks. */
async function runVariant(name, i3Config) {
  current = name;
  const display = await startDisplay({ width: SCREEN.width, height: SCREEN.height, i3Config });
  const x = display.env;
  const app = await startApp({
    bin,
    display,
    dataDir: path.join(work, `data-${name}`),
    label: `${label}-${name}`,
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
  const shot = (what) => screenshot(display, path.join(outDir, `${label}-${name}-${what}.png`));
  const snapshot = () => engine('player_snapshot');
  const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 30_000 });

  // ---- what a person does: keys and the mouse, through the X server -------------------------------------------------
  const focusNoir = () => run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$', 'windowfocus'], x);
  const press = async (k) => {
    focusNoir();
    await sleep(200);
    run('xdotool', ['key', '--clearmodifiers', k], x);
  };
  const win = () => noirWindow(display);
  const middle = () => {
    const w = win();
    return { x: Math.round(w.x + w.width / 2), y: Math.round(w.y + w.height / 2) };
  };
  /** Moves the mouse over the picture so the player shows its controls. */
  const wake = async () => {
    const m = middle();
    run('xdotool', ['mousemove', String(m.x), String(m.y - 40)], x);
    await sleep(150);
    run('xdotool', ['mousemove', String(m.x + 6), String(m.y - 34)], x);
    await sleep(350);
  };
  const doubleClick = async () => {
    const m = middle();
    run('xdotool', ['mousemove', String(m.x), String(m.y)], x);
    await sleep(150);
    run('xdotool', ['click', '--repeat', '2', '--delay', '90', '1'], x);
  };
  const clickButton = async (ariaLabel) => {
    await wake();
    const r = await ui(`(() => { const b = document.querySelector('[aria-label="${ariaLabel}"]'); if (!b) return null; const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    if (!r) throw new Error(`there is no "${ariaLabel}" button on the screen`);
    const w = win();
    run('xdotool', ['mousemove', String(Math.round(w.x + r.x)), String(Math.round(w.y + r.y))], x);
    await sleep(150);
    run('xdotool', ['click', '1'], x);
  };
  // ---- what the window manager did (read from the window) and what the page shows --------------------------------------
  const fullscreenIs = (want, what) => waitFor(() => win()?.fullscreen === want, { timeout: 8_000, interval: 100, label: what });
  const fills = (w) => w && w.x === 0 && w.y === 0 && w.width === SCREEN.width && w.height === SCREEN.height;
  const sameSize = (a, b) => a && b && Math.abs(a.width - b.width) <= 2 && Math.abs(a.height - b.height) <= 2;
  const describe = (w) => (w ? `${w.width}x${w.height} at ${w.x},${w.y}${w.fullscreen ? ', full screen' : ''}` : 'no window');
  const buttonSays = async () => {
    await wake();
    return ui(`(() => document.querySelector('[aria-label="Leave full screen"]') ? 'leave' : document.querySelector('[aria-label="Full screen"]') ? 'enter' : 'none')()`);
  };
  const colours = (file) => {
    // how many different colours the middle of the screen has: a black picture has one, the test picture has hundreds
    const r = run('convert', [file, '-gravity', 'center', '-crop', `${SCREEN.width / 2}x${SCREEN.height / 2}+0+0`, '+repage', '-format', '%k', 'info:']);
    return Number(r.out);
  };
  const hash = () => ui('location.hash');
  /** Opens the first episode and waits until it plays; every step starts from a film that is playing in the middle of its length. */
  const open = async (episode) => {
    await go(`#/watch/${episode.id}`);
    await settle('playing');
    await engine('player_command', { command: { type: 'seekAbsolute', seconds: 20 } });
    await waitFor(async () => (await snapshot()).position >= 19.5, { label: 'the seek to 20 s' });
  };

  try {
    await app.ready(90_000);
    await engine('root_add', { path: libraryDir, label: null });
    await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
    await engine('onboarding_complete');
    await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
    await engine('settings_update', { patch: { player: { autoplayNext: false } } });
    const page = await engine('library_list', { query: { limit: 50 } });
    const show = page.items.find((m) => m.title.toLowerCase().includes('quiet company'));
    const episodes = show ? (await engine('media_episodes', { id: show.id })).filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number) : [];
    check('the demo library has an episode to watch', episodes.length >= 1, JSON.stringify(page.items.map((m) => m.title)));
    const episode = episodes[0];
    await ui(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
    await sleep(2500);
    await app.ready(90_000);
    await ui(`(() => { window.__errors = []; window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message)); window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason))); return true; })()`);

    await open(episode);
    await sleep(800);
    const windowed = await waitFor(() => win(), { label: 'the window' });
    console.log(`[${label}] ${name}: the window to begin with: ${describe(windowed)}`);
    if (name === 'floating') check(`the window starts smaller than the screen (${FLOAT.width}x${FLOAT.height}, held floating by i3)`, windowed.width < SCREEN.width && windowed.height < SCREEN.height && !windowed.fullscreen, describe(windowed));
    else check('the window starts filling the screen, not in full screen', fills(windowed) && !windowed.fullscreen, describe(windowed));
    check('the player says "Full screen" (not yet in it)', (await buttonSays()) === 'enter');
    await sleep(500);
    shot('1-windowed');

    // ---- 1. F ------------------------------------------------------------------------------------------------------
    await press('f');
    await fullscreenIs(true, 'F to put the window into full screen').then(
      () => check('F puts the window into full screen (the window manager says so)', true),
      (e) => check('F puts the window into full screen (the window manager says so)', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(1200);
    const full = win();
    check('... and the window fills the whole screen', fills(full), describe(full));
    check('... and the player says "Leave full screen"', (await buttonSays()) === 'leave');
    const p0 = (await snapshot()).position;
    await sleep(2500);
    const p1 = await snapshot();
    check('... and the film goes on playing', p1.state === 'playing' && p1.position - p0 >= 1.5, `${p0.toFixed(1)} s -> ${p1.position.toFixed(1)} s, ${p1.state}`);
    const fsShot = shot('2-fullscreen');
    const n = colours(fsShot);
    check('... and the picture on the screen is not black', n >= 50, `${n} different colours in the middle of the screen`);

    // ---- 2. F again ------------------------------------------------------------------------------------------------
    await press('f');
    await fullscreenIs(false, 'F to leave full screen').then(
      () => check('F again leaves full screen', true),
      (e) => check('F again leaves full screen', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(1000);
    const back = win();
    check('... and the window is the size it was', sameSize(back, windowed), `${describe(back)} (was ${describe(windowed)})`);
    check('... and the player says "Full screen" again', (await buttonSays()) === 'enter');
    shot('3-left');

    // ---- 3. F then Esc, Esc ----------------------------------------------------------------------------------------
    await press('f');
    await fullscreenIs(true, 'F to put the window into full screen');
    await sleep(500);
    await press('Escape');
    await fullscreenIs(false, 'Esc to leave full screen').then(
      () => check('Esc leaves full screen', true),
      (e) => check('Esc leaves full screen', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(600);
    check('... and stays in the player', String(await hash()).startsWith('#/watch/'), await hash());
    await press('Escape');
    await waitFor(async () => !String(await hash()).startsWith('#/watch/'), { timeout: 8_000, label: 'the second Esc to leave the player' }).then(
      () => check('a second Esc leaves the player', true),
      async (e) => check('a second Esc leaves the player', false, `${e.message}; ${await hash()}`),
    );

    // ---- 4. double click -------------------------------------------------------------------------------------------
    await open(episode);
    await sleep(600);
    await doubleClick();
    await fullscreenIs(true, 'a double click to put the window into full screen').then(
      () => check('a double click on the picture enters full screen', true),
      (e) => check('a double click on the picture enters full screen', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(900);
    await doubleClick();
    await fullscreenIs(false, 'a double click to leave full screen').then(
      () => check('another double click leaves it', true),
      (e) => check('another double click leaves it', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(600);
    check('... and the film is not left paused by the clicks', (await snapshot()).state === 'playing', JSON.stringify(await snapshot()));

    // ---- 5. the button ---------------------------------------------------------------------------------------------
    await clickButton('Full screen').catch((e) => check('the "Full screen" button could be pressed', false, e.message));
    await fullscreenIs(true, 'the button to put the window into full screen').then(
      () => check('the "Full screen" button enters full screen', true),
      (e) => check('the "Full screen" button enters full screen', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(900);
    await clickButton('Leave full screen').catch((e) => check('the "Leave full screen" button could be pressed', false, e.message));
    await fullscreenIs(false, 'the button to leave full screen').then(
      () => check('the "Leave full screen" button leaves it', true),
      (e) => check('the "Leave full screen" button leaves it', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(600);

    // ---- 6. the window manager on its own (i3's `fullscreen toggle`, which is what Mod+f does) ------------------------
    const i3Fullscreen = async (on) => {
      focusNoir();
      await sleep(200);
      run('i3-msg', ['fullscreen', on ? 'enable' : 'disable'], x);
      await fullscreenIs(on, `i3 to ${on ? 'put the window into' : 'take the window out of'} full screen`);
    };
    const buttonFollows = (want) => waitFor(async () => (await buttonSays()) === want, { timeout: 6_000, interval: 300, label: `the button to say "${want}"` });
    const expect = async (name, step) => {
      try {
        await step();
        check(name, true);
      } catch (e) {
        check(name, false, `${e.message}; ${describe(win())}; hash ${await hash()}`);
      }
    };
    await expect("i3 puts the window into full screen by itself: the player's button follows", async () => {
      await i3Fullscreen(true);
      await buttonFollows('leave');
    });
    await expect('... and Esc then leaves full screen (it does not leave the player)', async () => {
      await press('Escape');
      await fullscreenIs(false, 'Esc to leave the full screen i3 made');
      await sleep(600);
      if (!String(await hash()).startsWith('#/watch/')) throw new Error('the player was left');
    });
    await expect('... and the button says "Full screen" again', () => buttonFollows('enter'));
    await expect('i3 takes it out again by itself: the button follows', async () => {
      await i3Fullscreen(true);
      await buttonFollows('leave');
      await i3Fullscreen(false);
      await buttonFollows('enter');
    });
    await expect('F leaves a full screen that i3 made, at the first press', async () => {
      await i3Fullscreen(true);
      await buttonFollows('leave');
      await press('f');
      await fullscreenIs(false, 'F to leave the full screen i3 made');
    });
    await sleep(600);

    // ---- 7. leaving the player in full screen ----------------------------------------------------------------------
    await press('f');
    await fullscreenIs(true, 'F to put the window into full screen');
    await sleep(500);
    await go('#/');
    await fullscreenIs(false, 'leaving the player to leave full screen').then(
      () => check('leaving the player while in full screen leaves full screen', true),
      (e) => check('leaving the player while in full screen leaves full screen', false, `${e.message}; ${describe(win())}`),
    );
    await sleep(600);
    shot('4-after-leaving-the-player');

    // ---- 8. still alive --------------------------------------------------------------------------------------------
    check('the window still answers', (await ui('1 + 1', { timeout: 8_000 }).catch(() => null)) === 2);
    const errors = await ui('window.__errors').catch((e) => [String(e)]);
    check('the page reported no script errors', JSON.stringify(errors) === '[]', JSON.stringify(errors));
    check('the program is still running', app.exited() === null, JSON.stringify(app.exited()));
  } catch (e) {
    check('the check ran to the end', false, e && e.stack ? e.stack : String(e));
  } finally {
    await app.stop().catch(() => {});
    await display.stop().catch(() => {});
  }
}

try {
  await runVariant('tiled', I3_CONFIG);
  await runVariant('floating', FLOATING_CONFIG);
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
