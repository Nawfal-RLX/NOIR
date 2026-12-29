#!/usr/bin/env node
// Plays a film in the real window and measures how the picture gets to the screen: which route draws it, whether it
// is visible in a screenshot of the display, how many pictures reach the page, how long libmpv takes to draw one, and
// what the processes cost in CPU. Runs on a display of its own (Xvfb + i3), against the mock providers and a demo
// library; the data folder and the home folder are temporary.
//
//   node scripts/dev/play-probe.mjs --bin target/release/noir --label stream --clip clip1080.mp4
//
//   --bin PATH       the shell to run (built with `--features e2e`)
//   --label NAME     names the report (default: play)
//   --clip FILE      play this file instead of the tiny demo film (a 1080p clip shows what a real film costs)
//   --seconds N      how long the playback is measured (default 10)
//   --surface X      NOIR_VIDEO_SURFACE for the run (stream | native | gl | software | off); by default the shell chooses
//   --env K=V        one more environment variable for the shell; may be repeated
//   --out DIR        where the report and the screenshot go (default: the current directory)
//
// The display has no graphics card (Xvfb, llvmpipe), so the CPU figures are those of drawing everything in software:
// read them as an upper bound for the picture stream and not as a prediction for a computer with a graphics card.
import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startApp, startDisplay, waitFor, sleep, removeQuietly, screenshot } from './real-window.mjs';
import { createLibrary, ensureClips } from '../lib/demo-library.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const all = (name) => argv.flatMap((a, i) => (a === name ? [argv[i + 1]] : []));
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'play');
const surface = opt('--surface', null);
const clip = opt('--clip', null);
const seconds = Number(opt('--seconds', 10));
const outDir = path.resolve(opt('--out', process.cwd()));
const extraEnv = Object.fromEntries(all('--env').map((kv) => [kv.slice(0, kv.indexOf('=')), kv.slice(kv.indexOf('=') + 1)]));
mkdirSync(outDir, { recursive: true });

const work = mkdtempSync(path.join(tmpdir(), 'noir-play-'));
const children = [];
const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series'] });
if (clip) {
  // the first episode of the demo series becomes the heavy film (old enough that the scanner does not wait for it)
  const target = path.join(libraryDir, 'Quiet Company (2021),series', 'Quiet Company 1x01.mkv');
  copyFileSync(path.resolve(clip), target);
  const old = new Date(Date.now() - 30 * 60_000);
  utimesSync(target, old, old);
}
const mockPort = 4500 + Math.floor(Math.random() * 300);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });
const display = await startDisplay({ width: 1920, height: 1080 });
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
    ...extraEnv,
  },
});

// CPU time used by a process and everything below it, from /proc (clock ticks of a hundredth of a second)
const tree = (pid) => {
  const rows = new Map();
  for (const d of readdirSync('/proc').filter((n) => /^\d+$/.test(n))) {
    try {
      const stat = readFileSync(`/proc/${d}/stat`, 'utf8');
      const rest = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
      rows.set(Number(d), { ppid: Number(rest[1]), cpu: Number(rest[11]) + Number(rest[12]), comm: stat.slice(stat.indexOf('(') + 1, stat.lastIndexOf(')')) });
    } catch {
      /* gone */
    }
  }
  const out = [];
  const walk = (p) => {
    for (const [id, r] of rows) {
      if (r.ppid === p) {
        out.push([id, r]);
        walk(id);
      }
    }
  };
  if (rows.has(pid)) out.push([pid, rows.get(pid)]);
  walk(pid);
  return out;
};
const cpuNow = () => Object.fromEntries(tree(app.pid).map(([id, r]) => [`${r.comm}:${id}`, r.cpu]));
const hz = 100;

try {
  await app.ready(90_000);
  await app.engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await app.engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
  await app.engine('onboarding_complete');
  await waitFor(async () => (await app.engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  const find = async (search) => {
    const page = await app.engine('library_list', { query: { search, limit: 5 } });
    const media = page.items.find((m) => m.title.toLowerCase().includes(search.toLowerCase()));
    if (!media) return null;
    const eps = (await app.engine('media_episodes', { id: media.id })).filter((e) => e.available);
    return eps[0] ?? null;
  };
  const episode = await find('Quiet Company');
  if (!episode) {
    const page = await app.engine('library_list', { query: { limit: 50 } });
    throw new Error('no episode to play; library: ' + JSON.stringify(page.items.map((m) => m.title)));
  }
  await app.evaluate(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  await sleep(1500);
  await app.evaluate(`(() => { location.hash = '#/watch/${episode.id}'; return true; })()`);
  await waitFor(async () => (await app.engine('player_snapshot'))?.state === 'playing', { timeout: 30_000, label: 'the film to play' });
  const status = await app.engine('player_status');
  console.log(`[${label}] surface: ${status.surface}${status.surfaceNote ? ' - ' + status.surfaceNote : ''}`);
  await sleep(3000);
  await app.engine('player_diagnostics', { sample: true, reset: true });
  const before = cpuNow();
  const t0 = Date.now();
  await sleep(seconds * 1000);
  const after = cpuNow();
  const wall = (Date.now() - t0) / 1000;
  const diag = await app.engine('player_diagnostics', { sample: false, reset: false });
  const shot = path.join(outDir, `${label}.png`);
  screenshot(display, shot);
  const cpu = Object.entries(after)
    .map(([k, v]) => [k, ((v - (before[k] ?? 0)) / hz / wall) * 100])
    .filter(([, c]) => c > 0.5)
    .sort((a, b) => b[1] - a[1]);
  console.log(`[${label}] cpu over ${wall.toFixed(1)} s (percent of one core): ${cpu.map(([k, c]) => `${k}=${c.toFixed(0)}`).join('  ')}  total=${cpu.reduce((a, [, c]) => a + c, 0).toFixed(0)}`);
  console.log(`[${label}] stream: ${JSON.stringify(diag.stream ?? null)}`);
  console.log(`[${label}] video: ${JSON.stringify(diag.video ? { w: diag.video.width, h: diag.video.height, fps: diag.video.estimatedFps, hwdec: diag.video.hwdecCurrent } : null)}; render: ${JSON.stringify(diag.display?.render)}; paint: ${JSON.stringify(diag.display?.paint)}`);
  // is there a picture on the screen? (a screenshot of the display, middle part, counted in colours and brightness)
  const py = spawnSync(
    'python3',
    [
      '-I',
      '-c',
      `
import warnings; warnings.simplefilter('ignore')
from PIL import Image
im = Image.open(${JSON.stringify(shot)}).convert('RGB')
w, h = im.size
crop = im.crop((int(w*0.2), int(h*0.2), int(w*0.8), int(h*0.7))).resize((256, 128))
colors = crop.getcolors(maxcolors=1<<20)
px = list(crop.getdata())
bright = sum(1 for p in px if max(p) > 60) / len(px)
print(f'screen {w}x{h}; middle of the picture: {len(colors)} different colours, {bright*100:.0f}% of it is not dark')
`,
    ],
    { encoding: 'utf8' },
  );
  console.log(`[${label}] ${py.stdout.trim()} ${py.stderr.trim().slice(0, 200)}`);
  writeFileSync(path.join(outDir, `${label}.play.json`), JSON.stringify({ status, diag, cpu }, null, 2));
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
  await sleep(300);
  removeQuietly(work);
}
