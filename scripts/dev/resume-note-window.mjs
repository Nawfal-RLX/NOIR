#!/usr/bin/env node
// The "Resumed at 11:04 | Start over" note in the REAL desktop window: the shell binary you give it, on a display of
// its own (Xvfb + i3), real libmpv, a demo library of tiny real videos. Nothing here touches the real library, the
// real settings or the real display: the X server, the home folder and the data folder are all temporary.
//
//   node scripts/dev/resume-note-window.mjs --bin path/to/noir --out /some/folder
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): that is the channel
// the script uses to run JavaScript in the window and read the answer back.
//
// The note is meant to say its piece and go, about three seconds after it came. It once restarted its clock every time
// the player screen was drawn again (a pause, the controls fading, buffering ...), so it could stay for a minute or
// for good. The window is asked, in the window, with the clock of the page itself (a MutationObserver stamps the
// moment the note is added to and removed from the page), so what is measured is what a person would see:
//   1. nothing else happens: the note goes by itself, after about three seconds, and does not come back
//   2. the player screen is drawn again and again meanwhile (the player is paused and played every half second):
//      the note still goes on time
//   3. "Start over" puts the film back at the beginning and takes the note away at once
//   4. the page reported no script errors
// Pictures of the screen (the note on the picture, and the picture after it went) are written next to the report.
// It exits with 1 if anything failed, which is what the build from before the fix does (that is the point of it).
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureClips, createLibrary } from '../lib/demo-library.mjs';
import { startApp, startDisplay, waitFor, sleep, screenshot, removeQuietly } from './real-window.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'resume-note-window');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_E2E_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so the script cannot run JavaScript in its window. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

/** "About three seconds", with room for a window that paints in software on a display with no graphics card. */
const MIN_MS = 2500;
const MAX_MS = 4500;
/** How long the script waits for the note to go before it calls it stuck. */
const STUCK_MS = 20_000;

const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};

const work = mkdtempSync(path.join(tmpdir(), 'noir-resume-win-'));
const children = [];

const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series'] });

const mockPort = 4900 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

const display = await startDisplay({ width: 1440, height: 900 });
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
const shot = (name) => screenshot(display, path.join(outDir, `${label}-${name}.png`));
const snapshot = () => engine('player_snapshot');
const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 30_000 });
const noteText = () => ui(`document.querySelector('.resume-chip')?.innerText ?? null`);

/** Stamps, with the page's own clock, each time the note is added to and removed from the page. */
const watchTheNote = () =>
  ui(`(() => {
    window.__errors = [];
    window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message));
    window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason)));
    window.__note = { added: [], removed: [], by: [] };
    const isNote = (n) => n.nodeType === 1 && (n.matches('.resume-chip') || n.querySelector('.resume-chip'));
    // A note also leaves when the film ends or fails (a panel takes the screen), or when the person leaves the page:
    // that is not the note going by itself, so the page says which it was.
    const cause = () => {
      const text = document.body.innerText;
      if (/Playback could not start|That was the last one|Playback stopped/.test(text)) return 'a panel took the screen';
      if (!location.hash.startsWith('#/watch/')) return 'the page was left';
      return 'itself';
    };
    new MutationObserver((records) => {
      const now = performance.now();
      for (const r of records) {
        for (const n of r.addedNodes) if (isNote(n)) window.__note.added.push(now);
        for (const n of r.removedNodes) if (isNote(n)) { window.__note.removed.push(now); window.__note.by.push(cause()); }
      }
    }).observe(document.body, { childList: true, subtree: true });
    return true;
  })()`);
const stamps = () => ui('window.__note');

let exitCode = 0;
try {
  await app.ready(90_000);
  await engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
  await engine('onboarding_complete');
  await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  // 20-second clips: a resume point has to be possible at all
  await engine('settings_update', { patch: { player: { resumeMinSeconds: 3, autoplayNext: false } } });
  const page = await engine('library_list', { query: { limit: 50 } });
  const show = page.items.find((m) => m.title.toLowerCase().includes('quiet company'));
  const episodes = show ? (await engine('media_episodes', { id: show.id })).filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number) : [];
  check('the demo library has a series to watch', episodes.length >= 2, JSON.stringify(page.items.map((m) => m.title)));
  await ui(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  await watchTheNote();

  /**
   * Watches `episode` up to 6 s, leaves, and opens it again: the engine puts it back there and the screen says so. (It
   * does not remember the first 5 seconds, and a 20-second clip then has 14 s left to play while the note is watched.)
   */
  const comeBackTo = async (episode) => {
    await engine('episode_watched', { id: episode.id, watched: false }); // a film seen to the end starts over
    await go(`#/watch/${episode.id}`);
    await settle('playing');
    await engine('player_command', { command: { type: 'seekAbsolute', seconds: 6 } });
    await waitFor(async () => (await snapshot()).position >= 5.5, { label: 'the seek to 6 s' });
    await go('#/');
    await waitFor(async () => (await snapshot())?.state === 'idle', { label: 'playback to stop', timeout: 20_000 });
    await ui('(() => { window.__note.added.length = 0; window.__note.removed.length = 0; window.__note.by.length = 0; return true; })()');
    await go(`#/watch/${episode.id}`);
    await waitFor(async () => (await stamps()).added.length >= 1, { label: 'the note to appear', timeout: 30_000, interval: 50 });
  };
  /**
   * Waits until the note has left the page; resolves with how long it was there (ms, the page's clock) and what took it
   * away, or with `ms: null` if it never left.
   */
  const lifetime = async () => {
    const left = await waitFor(async () => (await stamps()).removed.length >= 1, { timeout: STUCK_MS, interval: 100, label: 'the note to go' }).catch(() => false);
    const s = await stamps();
    return left ? { ms: s.removed[0] - s.added[0], by: s.by[0] } : { ms: null, by: null };
  };
  const about = ({ ms, by }) => ms !== null && by === 'itself' && ms >= MIN_MS && ms <= MAX_MS;
  const say = ({ ms, by }) => (ms === null ? `it was still there ${STUCK_MS / 1000} s later` : `${Math.round(ms)} ms, ${by === 'itself' ? 'and it went by itself' : `and it left because ${by}`}`);

  // ---- 1. nothing else happens -----------------------------------------------------------------------------------
  await comeBackTo(episodes[0]);
  const text = await noteText().catch(() => null);
  check('the note says where the film was put back to, and offers to start over', /^Resumed at 0:0[5-9] Start over$/.test((text ?? '').replace(/\s+/g, ' ').trim()), JSON.stringify(text));
  await sleep(1200); // the window paints in software: a picture of the screen needs a moment after the page changed
  shot('shown');
  const calm = await lifetime();
  console.log(`[${label}] nothing else happening: the note stayed ${say(calm)}`);
  check(`nothing else happens: the note goes by itself, after about three seconds (${MIN_MS}-${MAX_MS} ms)`, about(calm), say(calm));
  if (calm.ms !== null) {
    await sleep(1200);
    shot('gone');
    check('and it does not come back', (await stamps()).added.length === 1 && (await noteText()) === null, JSON.stringify(await stamps()));
  }

  // ---- 2. the screen is drawn again and again -------------------------------------------------------------------------
  await comeBackTo(episodes[1]);
  let draws = 0;
  const until = Date.now() + STUCK_MS;
  while ((await stamps()).removed.length === 0 && Date.now() < until) {
    await engine('player_command', { command: { type: 'toggle' } }); // paused, played, paused ...: each is a new state of the screen
    draws += 1;
  }
  const busy = await lifetime();
  console.log(`[${label}] the screen drawn again ${draws} times: the note stayed ${say(busy)}`);
  check('the player is paused and played over and over meanwhile', draws >= 4, `${draws} changes`);
  check(`... and the note still goes on time (${MIN_MS}-${MAX_MS} ms)`, about(busy), say(busy));

  // ---- 3. Start over ---------------------------------------------------------------------------------------------
  await engine('player_stop').catch(() => {});
  await comeBackTo(episodes[2]);
  await settle('playing');
  const clicked = await ui(`(() => { const b = document.querySelector('.resume-chip button'); if (!b) return false; b.click(); return true; })()`);
  check('"Start over" was there to press', clicked === true);
  await waitFor(async () => (await snapshot()).position < 3, { label: 'start over to rewind', timeout: 10_000 }).then(
    () => check('"Start over" put the film back at the beginning', true),
    (e) => check('"Start over" put the film back at the beginning', false, e.message),
  );
  const startedOver = await waitFor(async () => (await stamps()).removed.length >= 1, { timeout: 4_000, interval: 50, label: 'the note to go' }).catch(() => false);
  check('and took the note away at once', startedOver === true, JSON.stringify(await stamps()));

  // ---- 4. no script errors ---------------------------------------------------------------------------------------
  const errors = await ui('window.__errors').catch((e) => [String(e)]);
  check('the page reported no script errors', JSON.stringify(errors) === '[]', JSON.stringify(errors));
} catch (e) {
  check('the check ran to the end', false, e && e.stack ? e.stack : String(e));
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
  console.log(`\n${results.length - failed.length}/${results.length} checks passed${failed.length ? `; failed: ${failed.map((f) => f.name).join(' | ')}` : ''}`);
  writeFileSync(path.join(outDir, `${label}.json`), JSON.stringify({ bin, results }, null, 2));
  exitCode = failed.length ? 1 : 0;
  removeQuietly(work);
}
process.exit(exitCode);
