// Shared pieces of the picture-pipeline tests (`tests/stream`).
//
// What is real here: libmpv (the Linux one, or Windows' `libmpv-2.dll` through Wine), NOIR's render
// thread and its loopback picture server (`crates/noir-core/examples/stream_probe.rs` runs them
// without the window), the player page's own fetch loop and painters (`src/pages/player/videoStream.ts`,
// bundled unchanged), and Chromium (the engine WebView2 is built on) painting a canvas from them.
// What is not: Windows' window system, WebView2 itself, a real graphics driver.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { chromium } from 'playwright';

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
export { sleep };

export const CLIPS = process.env.NOIR_TEST_CLIPS ?? '/tmp/noir-playback-test-clips-v1';

/** The Content-Security-Policy of the Windows build, read from its own configuration. */
export function windowsCsp() {
  const conf = JSON.parse(readFileSync(path.join(root, 'src-tauri', 'tauri.windows.conf.json'), 'utf8'));
  return conf.app.security.csp;
}
/** The one of the other builds (the Windows one adds the loopback to `connect-src`). */
export function baseCsp() {
  const conf = JSON.parse(readFileSync(path.join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  return conf.app.security.csp;
}

/** Bundles the player page's stream code, unchanged, for a browser. */
export async function bundle() {
  const dir = mkdtempSync(path.join(tmpdir(), 'noir-stream-bundle-'));
  const out = path.join(dir, 'noir-stream.js');
  await build({
    entryPoints: [path.join(root, 'src', 'pages', 'player', 'videoStream.ts')],
    outfile: out,
    bundle: true,
    format: 'iife',
    globalName: 'NoirStream',
    platform: 'browser',
    target: 'es2020',
    logLevel: 'silent',
  });
  return readFileSync(out, 'utf8');
}

/**
 * Serves the test page: at `/` under the policy `csp` (the Windows build's), at `/base` under `cspBase`
 * (what the other builds allow). The browser is told to map the host names it is given to this machine.
 */
export async function pageServer({ script, csp, cspBase }) {
  // the page's own script is a file too: the policy under test allows scripts from the page's origin only
  const helper = `window.begin = (address, options) => {
  const canvas = document.getElementById('c');
  const painter = NoirStream.createPainter(canvas, { prefer: options.prefer, keepDrawing: true });
  const states = [];
  const stream = new NoirStream.VideoStream({ address, painter, onState: (s) => { states.push(s); window.__last = s; } });
  stream.resize(options.width, options.height);
  window.__stream = stream; window.__painter = painter; window.__states = states;
  stream.start();
  return painter.kind;
};
window.sample = (points) => {
  const canvas = document.getElementById('c');
  const copy = document.createElement('canvas');
  copy.width = canvas.width; copy.height = canvas.height;
  const ctx = copy.getContext('2d', { willReadFrequently: true });
  ctx.drawImage(canvas, 0, 0);
  return { width: canvas.width, height: canvas.height, points: points.map(([fx, fy]) => {
    const x = Math.min(canvas.width - 1, Math.floor(canvas.width * fx));
    const y = Math.min(canvas.height - 1, Math.floor(canvas.height * fy));
    const d = ctx.getImageData(x, y, 1, 1).data;
    return [d[0], d[1], d[2], d[3]];
  }) };
};
window.colours = () => {
  const canvas = document.getElementById('c');
  const copy = document.createElement('canvas');
  copy.width = canvas.width; copy.height = canvas.height;
  const ctx = copy.getContext('2d', { willReadFrequently: true });
  ctx.drawImage(canvas, 0, 0);
  const d = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
  const seen = new Set();
  for (let i = 0; i < d.length; i += 4 * 7) seen.add((d[i] >> 3) << 10 | (d[i + 1] >> 3) << 5 | (d[i + 2] >> 3));
  return seen.size;
};
window.stop = () => window.__stream && window.__stream.stop();
`;
  const html = `<!doctype html><html><head><meta charset="utf-8"><title>stream test</title>
<style>html,body{margin:0;background:#000}canvas{display:block;width:640px;height:360px}</style></head>
<body><canvas id="c"></canvas><script src="/noir-stream.js"></script><script src="/page.js"></script></body></html>`;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://x');
    const policy = url.pathname === '/base' ? cspBase : csp;
    const headers = { 'cache-control': 'no-store', 'content-security-policy': policy };
    if (url.pathname === '/' || url.pathname === '/base') {
      res.writeHead(200, { ...headers, 'content-type': 'text/html; charset=utf-8' });
      res.end(html);
    } else if (url.pathname === '/noir-stream.js') {
      res.writeHead(200, { ...headers, 'content-type': 'text/javascript' });
      res.end(script);
    } else if (url.pathname === '/page.js') {
      res.writeHead(200, { ...headers, 'content-type': 'text/javascript' });
      res.end(helper);
    } else {
      res.writeHead(404, headers);
      res.end();
    }
  });
  const listen = (wanted) =>
    new Promise((resolve, reject) => {
      const failed = (e) => reject(e);
      server.once('error', failed);
      server.listen(wanted, '0.0.0.0', () => {
        server.off('error', failed);
        resolve(server.address().port);
      });
    });
  // the real application's page is at http://tauri.localhost (port 80): try that first
  let port;
  try {
    port = await listen(80);
  } catch {
    port = await listen(0);
  }
  return { port, close: () => new Promise((resolve) => server.close(resolve)) };
}

/** The command that runs the probe: `NOIR_STREAM_PROBE` (for Wine: a wrapper and the .exe), or the Linux build. */
export function probeCommand() {
  const given = process.env.NOIR_STREAM_PROBE?.trim();
  if (given) return given.split(/\s+/);
  const exe = path.join(root, 'target', 'debug', 'examples', 'stream_probe');
  if (!existsSync(exe)) {
    throw new Error(`${exe} is missing: cargo build -p noir-core --example stream_probe`);
  }
  return [exe];
}

/** Under Wine the probe is a Windows program: it is given paths the way Windows writes them (`Z:` is Linux's `/`). */
const asProgramPath = (p) => (process.env.NOIR_STREAM_WINE ? `Z:${p.replaceAll('/', '\\')}` : p);

/** Starts the probe serving `video`; resolves with the address and a way to stop it. */
export async function startProbe(video, { seconds = 90, library = process.env.NOIR_STREAM_LIBMPV ?? '-', env = {} } = {}) {
  const [cmd, ...pre] = probeCommand();
  const child = spawn(cmd, [...pre, library, asProgramPath(video), String(seconds), '--serve'], {
    cwd: root,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, ...env },
  });
  let log = '';
  let exited = null;
  child.on('exit', (code) => (exited = code));
  child.stderr.on('data', (d) => (log += d));
  const address = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`the probe did not print a stream address:\n${log}`)), 60_000);
    child.stdout.on('data', (d) => {
      log += d;
      const m = /PROBE stream (http:\/\/[^\s]+) ([0-9a-f]+)/.exec(log);
      if (m) {
        clearTimeout(timer);
        resolve({ url: m[1], token: m[2] });
      }
    });
    child.on('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`the probe exited with ${code} before it served:\n${log}`));
    });
  });
  return {
    address,
    log: () => log,
    stop: async () => {
      if (exited === null) {
        child.kill('SIGTERM');
        for (let i = 0; i < 50 && exited === null; i += 1) await sleep(100);
        if (exited === null) child.kill('SIGKILL');
      }
    },
  };
}

/** Chromium with its software GL allowed (a machine without a graphics driver still has WebGL there). */
export async function launchBrowser() {
  return chromium.launch({
    args: [
      '--host-resolver-rules=MAP tauri.localhost 127.0.0.1, MAP evil.test 127.0.0.1',
      '--enable-unsafe-swiftshader',
      '--ignore-gpu-blocklist',
      '--autoplay-policy=no-user-gesture-required',
    ],
  });
}

/** Makes a 1080p test clip (moving test pattern) when ffmpeg is there; otherwise null. */
export function hdClip(seconds = 12, size = '1920x1080', rate = 30) {
  mkdirSync(CLIPS, { recursive: true });
  const file = path.join(CLIPS, `hd-${size}-${rate}fps-${seconds}s.mp4`);
  if (existsSync(file)) return file;
  const r = spawnSync(
    'ffmpeg',
    [
      '-y', '-v', 'error',
      '-f', 'lavfi', '-i', `testsrc2=duration=${seconds}:size=${size}:rate=${rate}`,
      '-f', 'lavfi', '-i', `sine=frequency=440:duration=${seconds}:sample_rate=22050`,
      '-c:v', 'libx264', '-preset', 'ultrafast', '-crf', '20', '-pix_fmt', 'yuv420p',
      '-c:a', 'aac', '-shortest', '-movflags', '+faststart', file,
    ],
    { encoding: 'utf8' },
  );
  if (r.status !== 0) return null;
  return file;
}

/** The server's own counters (`GET /status`): what libmpv drew, what went to the page, what was replaced unseen. */
export async function serverStats(address) {
  const response = await fetch(`${address.url}/status?t=${address.token}`);
  if (!response.ok) throw new Error(`/status answered ${response.status}`);
  return response.json();
}

/** The difference between two readings of the server's counters, per second over `seconds`. */
export function perSecond(before, after, seconds) {
  const rate = (key) => ((Number(after[key]) - Number(before[key])) / seconds).toFixed(1);
  return `libmpv drew ${rate('rendered')}/s, the page got ${rate('served')}/s, ${rate('superseded')}/s were replaced before the page asked; mean draw ${after.renderMeanMs} ms, worst ${after.renderMaxMs} ms`;
}

export { writeFileSync };
