#!/usr/bin/env node
// Runs NOIR the way a browser (or the end-to-end tests) can reach it:
//
//   node scripts/dev-stack.mjs [--fresh] [--empty] [--no-key] [--no-mock] [--release]
//                              [--port 5174] [--mock-port 4010] [--demo .demo] [--dist dist]
//
//   * the mock TMDB / AniList server (fictional titles)            http://127.0.0.1:4010
//   * the demo library of tiny real videos                         .demo/library
//   * the NOIR engine behind HTTP (`noir-devserver`) + the built UI http://127.0.0.1:5174
//
// All data lives under .demo/ and nothing touches the real user folders.
// --fresh  forget everything NOIR learned (database, cache, settings)
// --empty  do not create the demo library (an empty media folder is made instead)
// --no-key start without a TMDB credential (to see the "needs a key" flows)
// --no-mock do not start the mock providers: the providers cannot be reached, so NOIR is offline
// --stream  the picture goes to the page as in the Windows application (libmpv draws in memory, the page
//           fetches it and paints a canvas) instead of playing without a picture
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createLibrary, ensureClips } from './lib/demo-library.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const args = new Set(process.argv.slice(2));
const opt = (name, fallback) => {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : fallback;
};
const demo = path.resolve(opt('--demo', path.join(root, '.demo')));
const library = path.join(demo, 'library');
const data = path.join(demo, 'data');
const mockPort = Number(opt('--mock-port', 4010));
const port = Number(opt('--port', 5174));
const profile = args.has('--release') ? 'release' : 'debug';
const bin = path.join(root, 'target', profile, 'noir-devserver');

if (!existsSync(bin)) {
  console.error(`missing ${bin}\nbuild it first:  cargo build -p noir-core --features devserver --bin noir-devserver${profile === 'release' ? ' --release' : ''}`);
  process.exit(1);
}
if (!existsSync(path.join(path.resolve(opt('--dist', path.join(root, 'dist'))), 'index.html'))) {
  console.error('the frontend is not built:  npm run build');
  process.exit(1);
}

if (args.has('--fresh')) rmSync(data, { recursive: true, force: true });
mkdirSync(data, { recursive: true });
mkdirSync(library, { recursive: true });
if (!args.has('--empty') && !existsSync(path.join(library, 'Night Ferry,series'))) {
  const clips = ensureClips(path.join(demo, 'clips'));
  console.log(`demo library: ${createLibrary(library, clips)} video files`);
}

const children = [];
const run = (name, cmd, argv, env) => {
  const child = spawn(cmd, argv, { cwd: root, env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
  const tag = (d) => String(d).split('\n').filter(Boolean).forEach((l) => console.log(`[${name}] ${l}`));
  child.stdout.on('data', tag);
  child.stderr.on('data', tag);
  child.on('exit', (code) => {
    console.log(`[${name}] exited (${code})`);
    shutdown(code ?? 0);
  });
  children.push(child);
  return child;
};

let closing = false;
function shutdown(code = 0) {
  if (closing) return;
  closing = true;
  for (const c of children) c.kill('SIGTERM');
  setTimeout(() => process.exit(code), 400);
}
process.on('SIGINT', () => shutdown(0));
process.on('SIGTERM', () => shutdown(0));

if (!args.has('--no-mock')) {
  run('mock', process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { MOCK_PORT: String(mockPort) });
}

const env = {
  NOIR_DEV_DATA: data,
  NOIR_DEV_PORT: String(port),
  NOIR_DEV_FAST: '1',
  NOIR_DEV_DIST: path.resolve(opt('--dist', path.join(root, 'dist'))),
  NOIR_TMDB_API_BASE: `http://127.0.0.1:${mockPort}/3`,
  NOIR_TMDB_IMAGE_BASE: `http://127.0.0.1:${mockPort}/img`,
  NOIR_ANILIST_API_BASE: `http://127.0.0.1:${mockPort}/graphql`,
  RUST_LOG: process.env.RUST_LOG ?? 'warn',
};
if (args.has('--stream')) env.NOIR_DEV_STREAM = '1';
if (!args.has('--no-key')) env.TMDB_API_KEY = 'mock-key-not-a-real-credential-0000';
else {
  delete process.env.TMDB_API_KEY;
  delete process.env.TMDB_ACCESS_TOKEN;
}
run('noir', bin, [], env);

const waitFor = async (url) => {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(url)).ok) return true;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  return false;
};
if (await waitFor(`http://127.0.0.1:${port}/health`)) {
  console.log(`\nNOIR is up:      http://127.0.0.1:${port}`);
  console.log(`media folder:    ${library}`);
  console.log(`mock providers:  http://127.0.0.1:${mockPort}   (stats: /__mock/stats)`);
  console.log('stop with Ctrl-C\n');
} else {
  console.error('NOIR did not come up');
  shutdown(1);
}
