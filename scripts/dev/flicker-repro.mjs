#!/usr/bin/env node
// Re-creates, as far as a computer without a graphics card allows, the screen recording of a user who reported that
// the release window "flickers heavily" on CachyOS with i3 and no compositor: a 1920x1080 display, i3 with a
// configuration like theirs, NOIR in one tile with another window beside it, filmed with the same `ffmpeg -f x11grab`
// command they used. NOIR is then made full screen (i3's `fullscreen`), the mouse wheel is turned over the page in
// bursts while the pointer stays where it is, and the window sits idle. The recording is read back frame by frame and
// every pure-black frame is listed: a frame in which the window showed nothing at all.
//
//   node scripts/dev/flicker-repro.mjs --bin target/release/noir --label release
//
//   --bin PATH       the shell to run (built with `--features e2e`: the page is driven through the e2e hook)
//   --label NAME     names the report (default: repro)
//   --surface X      NOIR_VIDEO_SURFACE for the run (stream | native | gl | software | off); by default the shell chooses
//   --env K=V        one more environment variable for the shell; may be repeated
//   --i3 FILE        the i3 configuration to run under (default: scripts/dev/fixtures/i3-like-user.conf)
//   --seconds N      length of the recording (default 14)
//   --out DIR        where the report goes (default: the current directory)
//   --keep           keep the recording (an .mp4) next to the report
//
// What it can and cannot say: it counts black frames on an X server drawn in software. It cannot show what a real
// graphics driver does with the window, so "0 black frames" here is not a promise about another computer. The other
// numbers it prints (how long the part of the window that appears when NOIR grows stays unpainted) can be compared
// between two builds on the same display.
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startApp, startDisplay, waitFor, sleep, removeQuietly, run } from './real-window.mjs';
import { createLibrary, ensureClips } from '../lib/demo-library.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const all = (name) => argv.flatMap((a, i) => (a === name ? [argv[i + 1]] : []));
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'repro');
const surface = opt('--surface', null);
const outDir = path.resolve(opt('--out', process.cwd()));
const keep = argv.includes('--keep');
const seconds = Number(opt('--seconds', 14));
const extraEnv = Object.fromEntries(all('--env').map((kv) => [kv.slice(0, kv.indexOf('=')), kv.slice(kv.indexOf('=') + 1)]));
const configFile = path.resolve(opt('--i3', path.join(here, 'fixtures', 'i3-like-user.conf')));
mkdirSync(outDir, { recursive: true });

// the configuration minus what only makes sense on somebody else's computer (their monitor, keyboard layouts,
// launchers, font): the test display has none of those
const i3Config =
  readFileSync(configFile, 'utf8')
    .split('\n')
    .filter((l) => !/^\s*(exec|exec_always)\b/.test(l) && !/bindsym .* exec /.test(l) && !/^\s*font /.test(l))
    .join('\n') + '\nfont pango:monospace 8\n';

const work = mkdtempSync(path.join(tmpdir(), 'noir-repro-'));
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

const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips);
const mockPort = 4500 + Math.floor(Math.random() * 300);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

const display = await startDisplay({ width: 1920, height: 1080, i3Config });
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

const result = { label, bin, surface: surface ?? 'default', env: extraEnv, i3: path.relative(root, configFile) };
const env = display.env;
const xdo = (...args) => run('xdotool', args, env);
const i3 = (...args) => run('i3-msg', args, env);

try {
  await app.ready(90_000);
  await app.engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await app.engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
  await app.engine('onboarding_complete');
  await app.evaluate(`(() => { location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  await waitFor(async () => (await app.engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  await sleep(4000);

  // the other tile: a window that stays as it is (ImageMagick's viewer), started after NOIR so that it lands beside it
  const shot = path.join(work, 'other.png');
  spawnSync('convert', ['-size', '960x1060', 'xc:#101010', '-fill', '#cccccc', '-pointsize', '18', '-annotate', '+12+30', 'the other tile', shot]);
  const other = spawn('display', ['-geometry', '+0+0', shot], { env: { ...process.env, DISPLAY: display.display }, stdio: 'ignore' });
  children.push(other);
  await sleep(1500);
  const noirId = run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$'], env).out.split('\n').filter(Boolean).pop();
  result.noirId = noirId;
  const geometry = () => run('xwininfo', ['-id', noirId], env).out.match(/Width: (\d+)|Height: (\d+)/g)?.join(' ');
  result.tiled = geometry();

  const scroller = `(() => { const el = [...document.querySelectorAll('*')].filter((e) => e.scrollHeight > e.clientHeight + 40 && ['auto', 'scroll'].includes(getComputedStyle(e).overflowY)).sort((a, b) => b.scrollHeight - a.scrollHeight)[0]; return el ? { tag: el.className || el.tagName, top: Math.round(el.scrollTop), range: el.scrollHeight - el.clientHeight } : null; })()`;

  // the recording: the same command the user ran
  const mp4 = path.join(outDir, `${label}.mp4`);
  const rec = spawn('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'x11grab', '-framerate', '30', '-video_size', '1920x1080', '-i', display.display, '-t', String(seconds), '-c:v', 'libx264', '-preset', 'ultrafast', '-crf', '23', mp4], { stdio: ['ignore', 'ignore', 'pipe'] });
  let ferr = '';
  rec.stderr.on('data', (d) => (ferr += d));
  const done = new Promise((resolve) => rec.on('exit', resolve));
  const t0 = Date.now();
  const at = async (s) => {
    const wait = t0 + s * 1000 - Date.now();
    if (wait > 0) await sleep(wait);
  };
  const log = [];
  const note = (what) => log.push({ t: Math.round((Date.now() - t0) / 100) / 10, what });

  await at(1.0);
  // the pointer goes onto the page (focus follows the mouse in i3) and stays there
  xdo('mousemove', '844', '391');
  note('pointer onto the page');
  await at(2.0);
  i3(`[id=${noirId}] fullscreen enable`);
  note('fullscreen on');
  await at(5.5);
  result.scrollBefore = await app.evaluate(scroller).catch(() => null);
  for (const [t, button, n] of [[5.5, 4, 3], [6.3, 5, 4], [7.1, 4, 2], [7.7, 5, 5], [8.6, 4, 3], [9.2, 5, 6]]) {
    await at(t);
    xdo('click', '--repeat', String(n), '--delay', '70', String(button));
    note(`wheel ${button === 5 ? 'down' : 'up'} x${n}`);
  }
  await at(10.5);
  result.scrollAfter = await app.evaluate(scroller).catch(() => null);
  note('idle');
  await done;
  if (ferr.trim()) result.ffmpegErrors = ferr.trim().slice(0, 300);
  result.log = log;

  // read the recording back: mean brightness of every frame
  const probe = spawnSync('ffprobe', ['-v', 'error', '-select_streams', 'v:0', '-count_frames', '-show_entries', 'stream=nb_read_frames,r_frame_rate', '-of', 'json', mp4], { encoding: 'utf8' });
  const info = JSON.parse(probe.stdout || '{}').streams?.[0] ?? {};
  const W = 480;
  const H = 270;
  const raw = spawnSync('ffmpeg', ['-v', 'error', '-i', mp4, '-vf', `scale=${W}:${H},format=gray`, '-f', 'rawvideo', '-'], { maxBuffer: 1 << 29 });
  const buf = raw.stdout;
  const frames = Math.floor(buf.length / (W * H));
  const mean = [];
  for (let f = 0; f < frames; f++) {
    let sum = 0;
    const off = f * W * H;
    for (let i = 0; i < W * H; i += 7) sum += buf[off + i];
    mean.push(sum / Math.ceil((W * H) / 7));
  }
  result.frames = frames;
  result.encoder = info;
  // a pure black frame: nothing at all on the screen (the other tile, the page and the border are all lighter than that)
  const black = [];
  mean.forEach((m, i) => m < 0.6 && black.push(i + 1));
  const runs = [];
  for (const n of black) {
    const last = runs[runs.length - 1];
    if (last && n === last.start + last.length) last.length++;
    else runs.push({ start: n, length: 1 });
  }
  result.blackFrames = black.length;
  result.blackRuns = runs.map((r) => `${r.start}${r.length > 1 ? `+${r.length}` : ''}`).join(' ');
  result.longestBlack = Math.max(0, ...runs.map((r) => r.length));
  result.means = mean.map((m) => Math.round(m * 10) / 10);
  console.log(`[${label}] frames ${frames}, pure-black frames ${black.length}, runs: ${result.blackRuns || 'none'}`);
  console.log(`[${label}] tiled ${result.tiled}; scroll before/after: ${JSON.stringify(result.scrollBefore)} -> ${JSON.stringify(result.scrollAfter)}`);
  console.log(`[${label}] ${log.map((l) => `${l.t}s ${l.what}`).join('; ')}`);
  writeFileSync(path.join(outDir, `${label}.repro.json`), JSON.stringify(result, null, 2));
  if (!keep) removeQuietly(mp4);
} finally {
  await app.stop().catch(() => {});
  await display.stop().catch(() => {});
  await stopAll();
  removeQuietly(work);
}
