// Drives the real desktop window: an X server of its own (Xvfb), a real window manager (i3), the
// real NOIR binary, real libmpv. Nothing here touches the user's session, locale settings or files:
// the X server, the home folder and the data folder are all temporary.
//
//   const display = await startDisplay();                       // Xvfb + i3
//   const app = await startApp({ bin, display, dataDir, env }); // the shell, with the e2e hook
//   await app.engine('player_status');                          // an engine command, run inside the window
//   await screenshot(display, 'shot.png');
//
// The binary must be built with the `e2e` feature (see src-tauri/src/e2e.rs): that is the channel
// the script uses to run JavaScript in the window and read the answer back.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export { sleep };

export const I3_CONFIG = `# i3 config file (v4)
font pango:monospace 8
default_border none
default_floating_border none
hide_edge_borders both
focus_follows_mouse no
`;

/** Polls `fn` until it returns something truthy; throws with `label` after `timeout` ms. */
export async function waitFor(fn, { timeout = 15_000, interval = 100, label = 'the condition' } = {}) {
  const until = Date.now() + timeout;
  let last;
  for (;;) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    if (Date.now() > until) {
      throw new Error(`timed out after ${timeout} ms waiting for ${label}${last instanceof Error ? `: ${last.message}` : ''}`);
    }
    await sleep(interval);
  }
}

/** Removes a temporary folder; a helper process may still be writing into it, so it tries a few times and never throws. */
export function removeQuietly(dir) {
  try {
    rmSync(dir, { recursive: true, force: true, maxRetries: 8, retryDelay: 250 });
  } catch {
    /* left for the system's temp cleaning */
  }
}

/** Runs a short command and returns its trimmed output (empty when it fails). */
export function run(cmd, args, env = {}) {
  const r = spawnSync(cmd, args, { encoding: 'utf8', env: { ...process.env, ...env } });
  return { ok: r.status === 0, out: (r.stdout ?? '').trim(), err: (r.stderr ?? '').trim() };
}

/** An X server and a window manager of their own. `stop()` ends both. */
export async function startDisplay({ width = 1920, height = 1080, wm = true, i3Config = I3_CONFIG } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), 'noir-x-'));
  const xvfb = spawn('Xvfb', ['-displayfd', '3', '-screen', '0', `${width}x${height}x24`, '-nolisten', 'tcp'], {
    stdio: ['ignore', 'ignore', 'pipe', 'pipe'],
  });
  let number = '';
  xvfb.stdio[3].on('data', (d) => (number += d));
  let xerr = '';
  xvfb.stderr.on('data', (d) => (xerr += d));
  await waitFor(() => /\n$/.test(number), { timeout: 10_000, label: `Xvfb to start ${xerr}` });
  const display = `:${number.trim()}`;
  const env = { DISPLAY: display };

  let i3;
  if (wm) {
    const cfg = path.join(dir, 'i3.config');
    writeFileSync(cfg, i3Config);
    i3 = spawn('i3', ['-c', cfg], { env: { ...process.env, DISPLAY: display, HOME: dir }, stdio: 'ignore' });
    await waitFor(() => run('xprop', ['-root', '_NET_SUPPORTING_WM_CHECK'], env).out.includes('window id'), {
      timeout: 15_000,
      label: 'the window manager',
    });
  }
  return {
    display,
    width,
    height,
    env,
    async stop() {
      for (const p of [i3, xvfb]) {
        try {
          p?.kill('SIGTERM');
        } catch {
          /* already gone */
        }
      }
      await sleep(300);
      removeQuietly(dir);
    },
  };
}

/** The window manager's view of the NOIR window (`undefined` while there is none). */
export function noirWindow(display) {
  const id = run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$'], display.env).out.split('\n').filter(Boolean).pop();
  if (!id) return undefined;
  const info = run('xwininfo', ['-id', id], display.env).out;
  const num = (label) => Number((info.match(new RegExp(`${label}:\\s+(-?\\d+)`)) ?? [])[1]);
  const state = run('xprop', ['-id', id, '_NET_WM_STATE'], display.env).out;
  return { id, width: num('Width'), height: num('Height'), x: num('Absolute upper-left X'), y: num('Absolute upper-left Y'), fullscreen: state.includes('_NET_WM_STATE_FULLSCREEN') };
}

export function screenshot(display, file) {
  const r = run('import', ['-window', 'root', '-silent', `PNG24:${file}`], display.env);
  if (!r.ok) throw new Error(`screenshot failed: ${r.err}`);
  return file;
}

/**
 * Starts the desktop shell on `display`. `env` is *all* of the environment the program sees besides
 * the display, a temporary home and its data folder: nothing of this process's own environment is
 * handed on, so a locale setting is only ever the one the caller chose.
 */
export async function startApp({ bin, display, dataDir, env = {}, label = 'noir', logDir = tmpdir(), home: sharedHome = null }) {
  // a home folder of an earlier run (kept with `stop({ keepHome: true })`) is what a person's own is: the window's memory (what the page
  // keeps in its local storage) is still there when the program is opened again
  const home = sharedHome ?? mkdtempSync(path.join(tmpdir(), 'noir-home-'));
  const e2e = mkdtempSync(path.join(tmpdir(), 'noir-e2e-'));
  const child = spawn(bin, [], {
    env: {
      PATH: process.env.PATH,
      HOME: home,
      XDG_RUNTIME_DIR: home,
      DISPLAY: display.display,
      NOIR_DATA_DIR: dataDir,
      NOIR_E2E_DIR: e2e,
      ...env,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  child.stdout.on('data', (d) => (output += d));
  child.stderr.on('data', (d) => (output += d));
  let exit = null;
  child.on('exit', (code, signal) => (exit = { code, signal }));

  let counter = 0;
  const out = path.join(e2e, 'out.log');
  /** Runs a JavaScript expression in the window; resolves with its value (JSON), rejects with its error. */
  const evaluate = async (expression, { timeout = 20_000 } = {}) => {
    const id = ++counter;
    const code = `(async () => { const tell = (s) => window.__TAURI_INTERNALS__.invoke('e2e_log', { message: '${id} ' + s });
      try { const v = await (async () => (${expression}))(); await tell('ok ' + JSON.stringify(v === undefined ? null : v)); }
      catch (e) { await tell('err ' + String((e && (e.message ?? JSON.stringify(e))) || e)); } })();`;
    const tmp = path.join(e2e, `cmd.${id}.tmp`);
    writeFileSync(tmp, code);
    renameSync(tmp, path.join(e2e, 'cmd.js')); // the watcher reads and removes the file: it must appear whole
    const line = await waitFor(
      () => {
        if (exit) throw new Error(`the app exited (${JSON.stringify(exit)})`);
        if (!existsSync(out)) return null;
        return readFileSync(out, 'utf8').split('\n').find((l) => l.startsWith(`${id} `));
      },
      { timeout, label: `the window to answer "${expression.slice(0, 60)}"` },
    );
    const [, kind, ...rest] = line.split(' ');
    const text = rest.join(' ');
    if (kind === 'err') throw new Error(text);
    return JSON.parse(text);
  };
  const engine = (command, args = null) =>
    evaluate(`window.__TAURI_INTERNALS__.invoke('noir_engine', { command: ${JSON.stringify(command)}, args: ${JSON.stringify(args)} })`);

  const app = {
    label,
    pid: child.pid,
    home,
    dataDir,
    evaluate,
    engine,
    output: () => output,
    exited: () => exit,
    /** Waits until the page can be scripted. */
    async ready(timeout = 60_000) {
      await waitFor(async () => (await evaluate('document.readyState === "complete" && !!window.__TAURI_INTERNALS__', { timeout: 5_000 }).catch(() => false)) === true, {
        timeout,
        interval: 400,
        label: 'the page to load',
      });
    },
    async stop({ keepHome = false } = {}) {
      if (!exit) {
        child.kill('SIGTERM');
        await waitFor(() => exit, { timeout: 8_000, label: 'the app to exit' }).catch(() => child.kill('SIGKILL'));
      }
      mkdirSync(logDir, { recursive: true });
      writeFileSync(path.join(logDir, `${label}.output.txt`), output);
      removeQuietly(e2e);
      if (!keepHome) removeQuietly(home);
    },
  };
  return app;
}
