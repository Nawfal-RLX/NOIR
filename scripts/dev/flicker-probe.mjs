#!/usr/bin/env node
// How steady is the real desktop window? Starts the real shell on a display of its own (Xvfb + i3), points it at
// the mock providers and a demo library, then films the screen while the window sits idle and while somebody
// uses it, and counts what changes from one frame to the next. Nothing here touches the real library, the real
// settings or the real display: the X server, the home folder and the data folder are all temporary.
//
//   node scripts/dev/flicker-probe.mjs --bin target/release/noir --label release
//   node scripts/dev/flicker-probe.mjs --bin target/debug/noir --label dev --vite      # what `tauri dev` runs
//
//   --bin PATH     the shell to run (built with the `e2e` feature, which is inert unless NOIR_E2E_DIR is set)
//   --label NAME   names the report
//   --vite         also run the Vite dev server on :5173 (a debug build without `custom-protocol` loads it)
//   --seconds N    how long each idle phase is filmed (default 8)
//   --surface X    NOIR_VIDEO_SURFACE (stream | native | gl | software); by default the shell uses the picture stream
//   --out DIR      where the report goes (default: the current directory)
//
// What it reports for every phase, from the frames alone:
//   changed     frames that differ from the one before, out of all frames
//   big         frames in which more than 2 % of the picture changed at once (a repaint of the page)
//   flashes     frames whose brightness jumps and comes back within two frames (what a flicker looks like)
// and from inside the page: how many engine calls it made, how many times the document changed and how many
// pictures it loaded, per second. A page that is at rest does none of these things.
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { startApp, startDisplay, waitFor, sleep, removeQuietly } from './real-window.mjs';
import { createLibrary, ensureClips } from '../lib/demo-library.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const flag = (name) => argv.includes(name);

const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'run');
const seconds = Number(opt('--seconds', 8));
const useVite = flag('--vite');
const surface = opt('--surface', null);
const outDir = path.resolve(opt('--out', process.cwd()));
const FPS = 20;
const WIDTH = 1440;
const HEIGHT = 900;
mkdirSync(outDir, { recursive: true });

const work = mkdtempSync(path.join(tmpdir(), 'noir-flicker-'));
const children = [];
const stopAll = async () => {
  for (const c of children) {
    try {
      c.kill('SIGTERM');
    } catch {
      /* gone */
    }
  }
  await sleep(300);
};

// ---- the world the window lives in ----------------------------------------------------------------------
const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
console.log(`[${label}] demo library: ${createLibrary(libraryDir, clips)} video files`);

const mockPort = 4500 + Math.floor(Math.random() * 300);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

if (useVite) {
  const vite = spawn(path.join(root, 'node_modules', '.bin', 'vite'), ['--port', '5173', '--strictPort'], { cwd: root, stdio: 'ignore' });
  children.push(vite);
  await waitFor(async () => (await fetch('http://localhost:5173/').catch(() => null))?.ok, { timeout: 30_000, label: 'the Vite dev server' });
}

const display = await startDisplay({ width: WIDTH, height: HEIGHT });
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
    ...(surface ? { NOIR_VIDEO_SURFACE: surface } : {}),
  },
});

const report = { label, bin, vite: useVite, surface: surface ?? 'auto', seconds, fps: FPS, phases: [] };

try {
  await app.ready(90_000);
  await app.engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await app.engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
  await app.engine('onboarding_complete');
  // the page still believes it is the first run: start it over, as a person closing and opening NOIR would
  await app.evaluate(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  // let the metadata and the pictures arrive first: the probe is about a window at rest, not about a first run
  await waitFor(async () => (await app.engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  await sleep(4000);

  // counters inside the page. Tauri defines `__TAURI_INTERNALS__.invoke` as a read-only property, so the calls are
  // counted where they leave the page: the `fetch` to the `ipc://` address every command goes through.
  await app.evaluate(`(() => {
    if (window.__probe) return true;
    const p = (window.__probe = { invokes: {}, mutations: 0, imgLoad: 0, imgError: 0, splash: 0, railGone: 0, cards: 0, heroCuts: 0 });
    // what the document itself shows of a flash, whatever the graphics driver does: a full-window loading screen put
    // up, the navigation rail taken away, a placeholder card put up for a picture, the home picture cut away
    const countIn = (n, sel) => (n.nodeType === 1 ? (n.matches(sel) ? 1 : 0) + n.querySelectorAll(sel).length : 0);
    const count = (key) => { p.invokes[key] = (p.invokes[key] || 0) + 1; };
    const realFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      try {
        const url = typeof input === 'string' ? input : input && input.url ? input.url : String(input);
        if (url.startsWith('ipc://') || url.includes('ipc.localhost')) {
          let name = url.split('/').pop();
          const body = init && init.body;
          if (name === 'noir_engine' && typeof body === 'string') {
            try { name = 'engine:' + JSON.parse(body).command; } catch { /* count it as it is */ }
          } else if (name === 'noir_engine' && body && body.byteLength) {
            try { name = 'engine:' + JSON.parse(new TextDecoder().decode(body)).command; } catch { /* as it is */ }
          }
          count(name);
        }
      } catch { /* counting must never break a call */ }
      return realFetch(input, init);
    };
    new MutationObserver((l) => {
      p.mutations += l.length;
      for (const r of l) {
        r.addedNodes.forEach((n) => { p.splash += countIn(n, '.splash'); p.cards += countIn(n, '.art__card'); });
        r.removedNodes.forEach((n) => { p.railGone += countIn(n, '.rail'); p.heroCuts += countIn(n, '.hero__art'); });
      }
    }).observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
    document.addEventListener('load', (e) => { if (e.target && e.target.tagName === 'IMG') p.imgLoad++; }, true);
    document.addEventListener('error', (e) => { if (e.target && e.target.tagName === 'IMG') p.imgError++; }, true);
    return true;
  })()`);
  const resetProbe = () => app.evaluate('(() => { const p = window.__probe; p.invokes = {}; p.mutations = 0; p.imgLoad = 0; p.imgError = 0; p.splash = 0; p.railGone = 0; p.cards = 0; p.heroCuts = 0; return true; })()');
  const readProbe = () => app.evaluate('({ ...window.__probe })');

  const go = (href) =>
    app.evaluate(`(() => {
      const a = [...document.querySelectorAll('a')].find((x) => x.getAttribute('href') === '#' + ${JSON.stringify(href)});
      if (!a) throw new Error('no link to ' + ${JSON.stringify(href)} + ' on ' + location.hash);
      a.click();
      return location.hash;
    })()`);
  const where = () => app.evaluate('location.hash');

  // a series that has several seasons, if the demo library has one
  const page = await app.engine('library_list', { query: { limit: 60 } });
  let series = null;
  for (const m of page.items) {
    if (m.category !== 'series' && m.category !== 'anime') continue;
    const d = await app.engine('media_details', { id: m.id });
    if (!series || d.seasons.length > series.seasons) series = { id: m.id, title: m.title, seasons: d.seasons.length };
    if (d.seasons.length > 1) break;
  }
  report.series = series;

  const film = (name, seconds, act) =>
    (async () => {
      const raw = path.join(work, `${name}.raw`);
      await resetProbe();
      const rec = spawn('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'x11grab', '-draw_mouse', '0', '-framerate', String(FPS), '-video_size', `${WIDTH}x${HEIGHT}`, '-i', `${display.display}.0`, '-t', String(seconds), '-vf', 'scale=720:450,format=gray', '-f', 'rawvideo', raw], { stdio: ['ignore', 'ignore', 'pipe'] });
      let ferr = '';
      rec.stderr.on('data', (d) => (ferr += d));
      const done = new Promise((resolve) => rec.on('exit', resolve));
      await sleep(600); // ffmpeg needs a moment to start grabbing
      if (act) await act();
      await done;
      if (ferr.trim()) console.log(`[${label}] ffmpeg: ${ferr.trim().slice(0, 300)}`);
      const probe = await readProbe();
      const r = spawnSync('python3', ['-I', path.join(root, 'scripts', 'dev', 'frame-stats.py'), raw, '720', '450', String(FPS)], { encoding: 'utf8' });
      removeQuietly(raw);
      if (r.status !== 0) throw new Error(`frame-stats failed: ${r.stderr}`);
      const frames = JSON.parse(r.stdout);
      const secs = frames.frames / FPS;
      const phase = {
        phase: name,
        at: await where(),
        ...frames,
        page: {
          engineCallsPerSecond: round(Object.values(probe.invokes).reduce((a, b) => a + b, 0) / secs),
          documentChangesPerSecond: round(probe.mutations / secs),
          picturesLoadedPerSecond: round(probe.imgLoad / secs),
          picturesFailed: probe.imgError,
          loadingScreensShown: probe.splash,
          railRemoved: probe.railGone,
          placeholderCardsShown: probe.cards,
          homePictureCuts: probe.heroCuts,
          calls: probe.invokes,
        },
      };
      report.phases.push(phase);
      console.log(
        `[${label}] ${name.padEnd(18)} frames ${String(frames.frames).padStart(3)}  changed ${String(frames.changed).padStart(3)}  big ${String(frames.big).padStart(3)}  flashes ${String(frames.flashes).padStart(3)}  dip ${String(frames.maxDip).padStart(5)}  | document: ${probe.splash} loading screens, ${probe.railGone} rail removals, ${probe.cards} placeholders, ${probe.heroCuts} home cuts | page: ${phase.page.engineCallsPerSecond} calls/s, ${phase.page.documentChangesPerSecond} changes/s, ${phase.page.picturesLoadedPerSecond} pictures/s`,
      );
    })();
  const round = (n) => Math.round(n * 100) / 100;

  // ---- what a person does ----------------------------------------------------------------------------
  await go('/').catch(() => {});
  await sleep(1500);
  await film('idle-home', seconds);
  // the featured title changes every nine seconds: filmed long enough for two changes
  report.heroDots = await app.evaluate("document.querySelectorAll('.hero__dot').length");
  await film('home-rotation', 21);

  await go('/library');
  await sleep(1500);
  await film('idle-library', seconds);

  if (series) {
    await app.evaluate(`(() => { location.hash = '#/media/${series.id}'; return location.hash; })()`);
    await sleep(2000);
    await film('idle-details', seconds);
  }

  // a burst of engine events: what a fast engine publishes while it works through a big library (a release build
  // does in seconds what a debug build spreads over minutes). Every toggled favourite is announced as a library
  // change, so this is twenty-five announcements a second for four seconds, sent from inside the page, with the
  // library open (where every list is live) and then with a title open.
  const ids = page.items.map((m) => m.id);
  report.titles = ids.length;
  const burst = (count, gap) =>
    app.evaluate(`(async () => {
      const ids = ${JSON.stringify(ids)};
      for (let i = 0; i < ${count}; i++) {
        await window.__TAURI_INTERNALS__.invoke('noir_engine', { command: 'media_favorite', args: { id: ids[i % ids.length], favorite: i % 2 === 0 } });
        await new Promise((r) => setTimeout(r, ${gap}));
      }
      return true;
    })()`);
  await go('/library').catch(() => {});
  await sleep(1500);
  await film('storm-library', 9, () => burst(100, 40));
  if (series) {
    await app.evaluate(`(() => { location.hash = '#/media/${series.id}'; return location.hash; })()`);
    await sleep(2000);
    await film('storm-details', 9, () => burst(100, 40));
  }

  // the screens whose code is fetched when they are first opened (settings, discoveries, a title) and back again
  await film('lazy-screens', 12, async () => {
    for (const hash of ['#/settings', '#/discoveries', series ? `#/media/${series.id}` : '#/library', '#/library', '#/']) {
      await app.evaluate(`(() => { location.hash = ${JSON.stringify(hash)}; return true; })()`);
      await sleep(1700);
    }
  });

  // moving about: home, library, a title, its seasons, back
  await film('navigating', Math.max(seconds + 4, 12), async () => {
    await go('/').catch(() => {});
    await sleep(1200);
    await go('/library');
    await sleep(1200);
    if (series) {
      await app.evaluate(`(() => { location.hash = '#/media/${series.id}'; return true; })()`);
      await sleep(1500);
      for (const n of series.seasons > 1 ? [1, 2, 1, 2] : []) {
        await app.evaluate(`(() => { location.replace('#/media/${series.id}?season=${n}'); return true; })()`);
        await sleep(900);
      }
      await app.evaluate(`(() => { location.replace('#/media/${series.id}'); return true; })()`);
      await sleep(900);
    }
    await go('/library');
    await sleep(1000);
  });

  report.problems = (app.output().match(/WARN|ERROR|panic/g) ?? []).length;
  writeFileSync(path.join(outDir, `${label}.flicker.json`), JSON.stringify(report, null, 2));
  console.log(`[${label}] report: ${path.join(outDir, `${label}.flicker.json`)}`);
} finally {
  await app.stop().catch(() => {});
  await display.stop().catch(() => {});
  await stopAll();
  removeQuietly(work);
}
