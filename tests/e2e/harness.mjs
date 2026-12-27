// Shared pieces of the end-to-end tests.
//
// A test run starts the whole stack the way a person developing against a browser would
// (`scripts/dev-stack.mjs`): the mock TMDB / AniList server, a demo library of tiny real videos,
// the NOIR engine behind HTTP and the built interface. Everything lives in a temporary folder
// and nothing touches the real user folders. libmpv is real; the engine has no video window in
// this mode, so playback runs without a picture.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
export { sleep };

/** Polls `fn` until it returns something truthy; throws with `label` after `timeout` ms. */
export async function waitFor(fn, { timeout = 10_000, interval = 100, label = 'the condition' } = {}) {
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

/**
 * Starts the stack on the given ports and returns handles to talk to it and to stop it.
 * With `demo` (the folder of an earlier stack that was stopped with `keep`) it starts again on what
 * that one learned, the way closing and reopening the application would.
 */
export async function startStack({ port = 5190, mockPort = 4190, args = [], demo: reuse = null } = {}) {
  const demo = reuse ?? mkdtempSync(path.join(tmpdir(), 'noir-e2e-'));
  const child = spawn(
    process.execPath,
    [path.join(root, 'scripts', 'dev-stack.mjs'), ...(reuse ? [] : ['--fresh']), '--port', String(port), '--mock-port', String(mockPort), '--demo', demo, ...args],
    { cwd: root, detached: true, stdio: ['ignore', 'pipe', 'pipe'] },
  );
  let log = '';
  child.stdout.on('data', (d) => (log += d));
  child.stderr.on('data', (d) => (log += d));
  let exited = null;
  child.on('exit', (code) => (exited = code));

  const base = `http://127.0.0.1:${port}`;
  await waitFor(
    async () => {
      if (exited !== null) throw new Error(`the dev stack exited with ${exited}:\n${log}`);
      return (await fetch(`${base}/`).catch(() => null))?.ok;
    },
    { timeout: 180_000, interval: 250, label: 'the dev stack to start' },
  );

  /** Calls an engine command; resolves with its result, rejects with the engine's message. */
  const api = async (command, params = null) => {
    const response = await fetch(`${base}/api/${command}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(params),
    });
    const text = await response.text();
    const body = text ? JSON.parse(text) : null;
    if (!response.ok) {
      const error = new Error(body?.error?.message ?? `${command} answered ${response.status}`);
      error.code = body?.error?.code;
      throw error;
    }
    return body;
  };

  return {
    base,
    mock: `http://127.0.0.1:${mockPort}`,
    demo,
    library: path.join(demo, 'library'),
    api,
    log: () => log,
    /** Stops everything; the folder is removed unless `keep` says another stack will reuse it. */
    async stop({ keep = false } = {}) {
      for (const signal of ['SIGINT', 'SIGKILL']) {
        try {
          process.kill(-child.pid, signal);
        } catch {
          /* already gone */
        }
        await sleep(400);
      }
      if (!keep) rmSync(demo, { recursive: true, force: true });
    },
  };
}

/** Adds the demo library, waits for the scan and finishes onboarding, like a person would. */
export async function setUpLibrary(stack) {
  await stack.api('root_add', { path: stack.library, label: null });
  await waitFor(async () => !(await stack.api('scan_status')).some((s) => s.state === 'running'), {
    timeout: 120_000,
    interval: 300,
    label: 'the first scan',
  });
  await stack.api('onboarding_complete');
}

/** The episodes of a title, in watching order. */
export async function episodesOf(stack, search) {
  const page = await stack.api('library_list', { query: { search, limit: 5 } });
  const media = page.items.find((m) => m.title.toLowerCase().includes(search.toLowerCase()));
  if (!media) throw new Error(`"${search}" is not in the demo library`);
  const episodes = await stack.api('media_episodes', { id: media.id });
  return {
    media,
    episodes: episodes.filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number),
  };
}

export async function launchBrowser() {
  return chromium.launch();
}

/** A page that remembers what went wrong in it (script errors and console errors). */
export async function newPage(browser, { width = 1366, height = 860 } = {}) {
  const context = await browser.newContext({ viewport: { width, height } });
  const page = await context.newPage();
  const problems = [];
  page.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
  page.on('console', (m) => {
    if (m.type() !== 'error') return;
    const url = m.location()?.url;
    problems.push(`console.error: ${m.text()}${url ? ` (${url})` : ''}`);
  });
  page.problems = problems;
  return page;
}
