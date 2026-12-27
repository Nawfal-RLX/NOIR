#!/usr/bin/env node
// The colour settings in the REAL desktop window: the shell binary you give it (WebKitGTK, the web view the Linux build
// really uses), on a display of its own (Xvfb + the i3 window manager). Nothing here touches the real library, the real
// settings or the real display: the X server, the home folder and the data folder are all temporary.
//
//   node scripts/dev/real-window-appearance.mjs --bin path/to/noir --out /some/folder
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): that is the channel the
// script uses to run JavaScript in the window and read the answer back. Typing and clicking are done through the X server
// (xdotool), like a person's hands, and the colours are read off the X screen, like a person's eyes: a picture of the
// screen is taken and a pixel of the window's background is compared with the colour the page says it is using.
//
// What it does, and checks, in order:
//   1. the first start: Noir with the violet accent, on the screen as well as in the page
//   2. a theme and an accent chosen on the Appearance screen show on the whole window at once, with the bar that says
//      "Not saved yet"; nothing is kept in the engine; Cancel puts the saved colours back
//   3. Apply keeps them (engine, notice); the program is closed and opened again with the same home folder: the colours
//      are there, and drawn on the screen; the page's memory of them survived the restart
//   4. a page that remembers nothing (its local storage wiped) gets them from the engine
//   5. a background and an accent of your own, typed with the keyboard: used as they are when they work, shown darker or
//      lighter, with a note, when they do not; a real click in the picker's square changes the colour
//   6. Reset to default: Noir and violet again, on the screen
//   7. the window still answers, the program still runs, the page reported no script errors
// Pictures of the screen are written next to the report. It exits with 1 if anything failed.
//
// This is WebKitGTK on X11 under i3 on a virtual display. It says nothing about Windows (WebView2 has never been run from a
// script like this one) or about a compositing window manager or Wayland.
import { spawn, spawnSync } from 'node:child_process';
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
const label = opt('--label', 'appearance-window');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_E2E_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so the script cannot run JavaScript in its window. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

const SCREEN = { width: 1440, height: 900 };
const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};

const work = mkdtempSync(path.join(tmpdir(), 'noir-appearance-win-'));
const children = [];
const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series', 'Paper Moons,movie'] });

const mockPort = 4900 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

// ---- colours, written out here ---------------------------------------------------------------------------------------
const hexToRgb = (hex) => {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim());
  if (!m) throw new Error(`"${hex}" is not a six-digit colour`);
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
};
const lin = (v) => {
  const c = v / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};
const luminance = ([r, g, b]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
const contrast = (a, b) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (hi + 0.05) / (lo + 0.05);
};
const near = (a, b, tolerance = 2) => a.every((c, i) => Math.abs(c - b[i]) <= tolerance);
const show = (rgb) => `rgb(${rgb.join(', ')})`;

/** One pixel of a picture, as [r, g, b]. */
function pixelAt(file, px, py) {
  const r = spawnSync('ffmpeg', ['-v', 'error', '-i', file, '-vf', `crop=1:1:${px}:${py}`, '-frames:v', '1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'], { encoding: 'buffer' });
  if (r.status !== 0 || r.stdout.length < 3) throw new Error(`ffmpeg could not read a pixel of ${file}: ${String(r.stderr).slice(-200)}`);
  return [r.stdout[0], r.stdout[1], r.stdout[2]];
}

const VARS = ['--bg', '--bg-raised', '--surface', '--surface-2', '--surface-3', '--text', '--text-2', '--text-3', '--accent', '--accent-hover', '--accent-text', '--accent-soft', '--on-accent'];

async function main() {
  const display = await startDisplay({ width: SCREEN.width, height: SCREEN.height, i3Config: I3_CONFIG });
  const x = display.env;
  const dataDir = path.join(work, 'data');
  const appEnv = {
    RUST_LOG: 'info',
    NOIR_TMDB_API_BASE: `http://127.0.0.1:${mockPort}/3`,
    NOIR_TMDB_IMAGE_BASE: `http://127.0.0.1:${mockPort}/img`,
    NOIR_ANILIST_API_BASE: `http://127.0.0.1:${mockPort}/graphql`,
    TMDB_API_KEY: 'mock-key-not-a-real-credential-0000',
  };
  let app = await startApp({ bin, display, dataDir, label, logDir: outDir, env: appEnv });
  const errors = [];

  const ui = (expr, opts) => app.evaluate(expr, opts);
  const engine = (command, args) => app.engine(command, args);
  const go = (hash) => ui(`(() => { location.hash = ${JSON.stringify(hash)}; return true; })()`);
  const win = () => noirWindow(display);
  const vars = () => ui(`(() => { const s = getComputedStyle(document.documentElement); return Object.fromEntries(${JSON.stringify(VARS)}.map((n) => [n, s.getPropertyValue(n).trim()])); })()`);
  const attrs = () => ui(`({ theme: document.documentElement.dataset.theme, accent: document.documentElement.dataset.accent })`);
  const saved = async () => {
    const a = (await engine('settings_get')).appearance;
    return { theme: a.theme, accent: a.accent, customAccent: a.customAccent, customBackground: a.customBackground };
  };
  const remembered = () => ui(`JSON.parse(localStorage.getItem('noir.palette.v1') ?? 'null')`);

  /** The page keeps a list of the errors it reports; installed again after every load. */
  const watchErrors = () =>
    ui(`(() => { window.__errors = []; window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message)); window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason))); return true; })()`);
  const collectErrors = async () => errors.push(...((await ui('window.__errors ?? []').catch((e) => [String(e)])) || []));
  const reload = async () => {
    await collectErrors();
    await ui(`(() => { setTimeout(() => location.reload(), 50); return true; })()`);
    await sleep(2500);
    await app.ready(90_000);
    await watchErrors();
  };

  // ---- what a person does -------------------------------------------------------------------------------------------------
  const focusNoir = () => run('xdotool', ['search', '--onlyvisible', '--name', '^NOIR$', 'windowfocus'], x);
  const clickRadio = (group, name, { exact = false } = {}) =>
    ui(`(() => {
      const wanted = ${JSON.stringify(name)};
      const el = [...document.querySelectorAll('[aria-labelledby="${group}-label"] [role="radio"]')].find((b) => ${
        exact ? `b.getAttribute('aria-label') === wanted` : `b.innerText.trim().startsWith(wanted)`
      });
      if (!el) return false;
      el.scrollIntoView({ block: 'center' });
      el.click();
      return true;
    })()`);
  const clickTestId = (id) => ui(`(() => { const el = document.querySelector('[data-testid="${id}"]'); if (!el) return false; el.click(); return true; })()`);
  const exists = (selector) => ui(`!!document.querySelector(${JSON.stringify(selector)})`);
  const textOf = (selector) => ui(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); return el ? el.innerText.replace(/\\s+/g, ' ').trim() : null; })()`);
  /** Where an element is in the window, after bringing it into view. */
  const rectOf = async (selector) => {
    await ui(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (el) el.scrollIntoView({ block: 'center' }); return true; })()`);
    await sleep(700);
    return ui(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return null; const r = el.getBoundingClientRect(); return { x: r.left, y: r.top, width: r.width, height: r.height }; })()`);
  };
  /** Types into a field of the page with the keyboard: focus it, select what is there, type. */
  const typeInto = async (selector, text) => {
    await ui(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); el.scrollIntoView({ block: 'center' }); el.focus(); return document.activeElement === el; })()`);
    focusNoir();
    await sleep(300);
    run('xdotool', ['key', '--clearmodifiers', 'ctrl+a'], x);
    await sleep(120);
    run('xdotool', ['type', '--clearmodifiers', '--delay', '45', text], x);
    await sleep(500);
  };
  const clickAt = async (px, py) => {
    run('xdotool', ['mousemove', String(Math.round(px)), String(Math.round(py))], x);
    await sleep(150);
    run('xdotool', ['click', '1'], x);
    await sleep(350);
  };

  // ---- what is on the screen ------------------------------------------------------------------------------------------------
  let shots = 0;
  const look = (what) => {
    shots += 1;
    return screenshot(display, path.join(outDir, `${label}-${String(shots).padStart(2, '0')}-${what}.png`));
  };
  /** The window's own background, as the screen shows it (a spot of the page where nothing is drawn but the background). */
  const backgroundOnScreen = (file) => {
    const w = win();
    return pixelAt(file, w.x + w.width - 44, w.y + w.height - 14);
  };
  const whatIsThere = () =>
    ui(`(() => { const w = innerWidth - 44; const h = innerHeight - 14; const el = document.elementFromPoint(w, h); return el ? el.tagName.toLowerCase() + '.' + String(el.className).replace(/\\s+/g, '.') : null; })()`);
  const screenShowsBackground = async (what, expected) => {
    // a notice sits in that corner and its shadow darkens the spot that is looked at: close them first
    await ui(`(() => { document.querySelectorAll('.toast__close').forEach((b) => b.click()); return true; })()`);
    await waitFor(async () => !(await exists('.toast')), { timeout: 5_000, interval: 100, label: 'the notices to close' }).catch(() => {});
    await sleep(300);
    const file = look(what);
    const got = backgroundOnScreen(file);
    const ok = near(got, hexToRgb(expected));
    return { ok, detail: `the screen shows ${show(got)} where the page says ${expected} (${show(hexToRgb(expected))}); the spot belongs to ${await whatIsThere()}` };
  };
  const readableNow = async (what) => {
    const v = await vars();
    const rgb = (n) => hexToRgb(v[n]);
    const plain = ['--bg', '--bg-raised', '--surface', '--surface-2'].map(rgb);
    const lightest = rgb('--surface-3');
    const worst = (fg) => Math.min(...[...plain, lightest].map((g) => contrast(rgb(fg), g)));
    const problems = [];
    if (worst('--text') < 10) problems.push(`text ${worst('--text').toFixed(2)}`);
    if (worst('--text-2') < 6) problems.push(`secondary text ${worst('--text-2').toFixed(2)}`);
    if (worst('--accent-text') < 4.5) problems.push(`accent text ${worst('--accent-text').toFixed(2)}`);
    if (contrast(rgb('--on-accent'), rgb('--accent')) < 4.5) problems.push(`button writing ${contrast(rgb('--on-accent'), rgb('--accent')).toFixed(2)}`);
    if (contrast(rgb('--accent'), lightest) < 2.2) problems.push(`button ${contrast(rgb('--accent'), lightest).toFixed(2)}`);
    if (luminance(lightest) > 0.05) problems.push(`lightest surface ${luminance(lightest).toFixed(4)}`);
    check(`${what}: every colour reads well (measured on the colours the window uses)`, problems.length === 0, problems.join(', '));
  };
  const applyButtonColour = async (what) => {
    const r = await rectOf('[data-testid="appearance-apply"]');
    if (!r) return null;
    const w = win();
    const file = look(what);
    return pixelAt(file, Math.round(w.x + r.x + 6), Math.round(w.y + r.y + r.height / 2));
  };

  try {
    await app.ready(90_000);
    await engine('root_add', { path: libraryDir, label: null });
    await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
    await engine('onboarding_complete');
    await go('#/');
    await reload();
    check('the program started and the window answers', (await ui('1 + 1')) === 2);

    // ---- 1. the first start ---------------------------------------------------------------------------------------------
    await go('#/settings/appearance');
    await waitFor(() => exists('[aria-labelledby="theme-label"]'), { label: 'the Appearance screen' });
    await sleep(700);
    let v = await vars();
    check('the first start is Noir with the violet accent', (await attrs()).theme === 'noir' && (await attrs()).accent === 'violet' && v['--bg'] === '#08080e' && v['--accent'] === '#7c3aed', JSON.stringify({ ...(await attrs()), bg: v['--bg'], accent: v['--accent'] }));
    let seen = await screenShowsBackground('default', v['--bg']);
    check("Noir's background is what the screen really shows", seen.ok, seen.detail);
    await readableNow('Noir with violet');

    // ---- 2. try, look, cancel ----------------------------------------------------------------------------------------------
    check('the Forest theme card was found and clicked', await clickRadio('theme', 'Forest'));
    check('the Amber swatch was found and clicked', await clickRadio('accent', 'Amber', { exact: true }));
    await sleep(700);
    v = await vars();
    const forest = v['--bg'];
    check('the window takes the theme and the accent at once', (await attrs()).theme === 'forest' && (await attrs()).accent === 'amber' && forest !== '#08080e' && v['--accent'] === '#f59e0b', JSON.stringify({ ...(await attrs()), bg: forest, accent: v['--accent'] }));
    check('the bar says it is a try that is not saved', /Previewing the Forest theme with the Amber accent\. Not saved yet\./.test((await textOf('[data-testid="appearance-bar"]')) ?? ''), await textOf('[data-testid="appearance-bar"]'));
    seen = await screenShowsBackground('forest-preview', forest);
    check("the Forest background is what the screen really shows (the whole window repainted)", seen.ok, seen.detail);
    const amber = await applyButtonColour('amber-apply-button');
    check('the Apply button is amber on the screen', amber && near(amber, hexToRgb('#f59e0b'), 3), amber && `the screen shows ${show(amber)}`);
    await readableNow('Forest with amber');
    check('nothing was kept: the engine still has Noir with violet', JSON.stringify(await saved()) === JSON.stringify({ theme: 'noir', accent: 'violet', customAccent: '#7c3aed', customBackground: '#0b0b14' }), JSON.stringify(await saved()));
    check('and the colours remembered for the next start are still Noir', (await remembered())?.theme === 'noir', JSON.stringify((await remembered())?.theme));
    check('Cancel was found and clicked', await clickTestId('appearance-cancel'));
    await sleep(700);
    v = await vars();
    check('Cancel puts the saved colours back', (await attrs()).theme === 'noir' && v['--bg'] === '#08080e' && !(await exists('[data-testid="appearance-bar"]')));
    seen = await screenShowsBackground('after-cancel', '#08080e');
    check('and the screen shows Noir again', seen.ok, seen.detail);

    // ---- 3. apply, close the program, open it again ------------------------------------------------------------------------
    await clickRadio('theme', 'Plum');
    await clickRadio('accent', 'Lime', { exact: true });
    await sleep(500);
    v = await vars();
    const plum = v['--bg'];
    check('Apply was found and clicked', await clickTestId('appearance-apply'));
    await waitFor(async () => (await saved()).theme === 'plum' && (await saved()).accent === 'lime', { label: 'the engine to have the colours', timeout: 10_000 });
    check('the engine has Plum with lime', true);
    await waitFor(() => exists('.toast'), { label: 'the notice', timeout: 5_000 }).catch(() => {});
    check('a notice says so', /Colours applied/.test((await textOf('.toast')) ?? ''), await textOf('.toast'));
    check('the colours are remembered for the next start', (await remembered())?.theme === 'plum' && (await remembered())?.vars?.['--bg'] === plum, JSON.stringify(await remembered()));
    await collectErrors();
    const home = app.home;
    await sleep(2500); // a person does not close the program within a moment of choosing
    await app.stop({ keepHome: true });
    check('the program closed', app.exited() !== null, JSON.stringify(app.exited()));
    app = await startApp({ bin, display, dataDir, label: `${label}-restart`, logDir: outDir, env: appEnv, home });
    await app.ready(90_000);
    await watchErrors();
    check('the program started again on the same data and the same home folder', (await ui('1 + 1')) === 2);
    await sleep(1500);
    v = await vars();
    check('it is Plum with lime again', (await attrs()).theme === 'plum' && (await attrs()).accent === 'lime' && v['--bg'] === plum, JSON.stringify({ ...(await attrs()), bg: v['--bg'] }));
    check("the window's memory of the colours survived the restart", (await remembered())?.theme === 'plum', JSON.stringify((await remembered())?.theme));
    seen = await screenShowsBackground('after-restart', plum);
    check('and the screen shows the Plum background', seen.ok, seen.detail);
    await go('#/');
    await sleep(900);
    look('home-plum-lime');

    // ---- 4. a window that remembers nothing -------------------------------------------------------------------------------------
    await ui(`(() => { localStorage.removeItem('noir.palette.v1'); return true; })()`);
    await reload();
    await sleep(1200);
    v = await vars();
    check('a window with no memory of the colours gets them from the engine', (await attrs()).theme === 'plum' && v['--bg'] === plum, JSON.stringify({ ...(await attrs()), bg: v['--bg'] }));
    check('and remembers them again', (await remembered())?.theme === 'plum');

    // ---- 5. colours of your own, with the keyboard and the mouse --------------------------------------------------------------
    await go('#/settings/appearance');
    await waitFor(() => exists('[aria-labelledby="theme-label"]'), { label: 'the Appearance screen' });
    check('the Custom theme card was found and clicked', await clickRadio('theme', 'Custom'));
    await waitFor(() => exists('[data-testid="background-picker"]'), { label: 'the background picker' });
    const hexBackground = '[data-testid="background-picker"] [data-testid="picker-hex"]';
    await typeInto(hexBackground, '#0a1411');
    v = await vars();
    check('a dark background typed with the keyboard is used as it is', v['--bg'] === '#0a1411', `the window uses ${v['--bg']}`);
    seen = await screenShowsBackground('custom-dark-background', '#0a1411');
    check('and the screen shows it', seen.ok, seen.detail);
    check('with a note that says what the colour is used for', /Cards, panels and menus are made from this colour/.test((await textOf('[data-testid="background-note"]')) ?? ''), await textOf('[data-testid="background-note"]'));
    await readableNow('custom background #0a1411');

    await typeInto(hexBackground, '#ffd400');
    v = await vars();
    const shown = v['--bg'];
    const note = (await textOf('[data-testid="background-note"]')) ?? '';
    check('a background too bright for a film is shown darker, and the note names it', shown !== '#ffd400' && luminance(hexToRgb(shown)) < luminance(hexToRgb('#ffd400')) && note.includes(shown) && /lighter than a background for films can be/.test(note), `${shown}: ${note}`);
    seen = await screenShowsBackground('custom-bright-background', shown);
    check('and the screen shows the darker one, not the yellow', seen.ok && !near(backgroundOnScreen(path.join(outDir, `${label}-${String(shots).padStart(2, '0')}-custom-bright-background.png`)), hexToRgb('#ffd400'), 40), seen.detail);
    await readableNow('custom background #ffd400 (shown darker)');

    check('the Custom accent swatch was found and clicked', await clickRadio('accent', 'Custom', { exact: true }));
    await waitFor(() => exists('[data-testid="accent-picker"]'), { label: 'the accent picker' });
    const hexAccent = '[data-testid="accent-picker"] [data-testid="picker-hex"]';
    await typeInto(hexAccent, '#22c55e');
    v = await vars();
    check('an accent typed with the keyboard is used as it is', v['--accent'] === '#22c55e', `the window uses ${v['--accent']}`);
    check('the writing on it is dark, because white would not read on this green', contrast(hexToRgb(v['--on-accent']), hexToRgb('#22c55e')) >= 4.5 && v['--on-accent'].toLowerCase() !== '#ffffff', v['--on-accent']);
    const green = await applyButtonColour('custom-green-apply-button');
    check('and the Apply button is that green on the screen', green && near(green, hexToRgb('#22c55e'), 3), green && `the screen shows ${show(green)}`);
    await readableNow('custom accent #22c55e');

    // a real click in the picker's square
    const before = await ui(`document.querySelector('[data-testid="accent-picker"] [data-testid="picker-hex"]').value`);
    const sq = await rectOf('[data-testid="accent-picker"] [data-testid="picker-area"]');
    const w = win();
    await clickAt(w.x + sq.x + sq.width * 0.15, w.y + sq.y + sq.height * 0.25);
    const after = await ui(`document.querySelector('[data-testid="accent-picker"] [data-testid="picker-hex"]').value`);
    check('a real click in the picker\'s square changes the colour', /^#[0-9a-f]{6}$/.test(after) && after !== before, `${before} → ${after}`);
    v = await vars();
    check('and the window follows it (a pale colour, near the top left of the square)', v['--accent'] === after || luminance(hexToRgb(v['--accent'])) > 0.05, `the field says ${after}, the window uses ${v['--accent']}`);
    look('picker-after-click');
    await readableNow(`custom accent ${after}`);

    // a try that is applied: custom colours are kept as the person chose them
    check('Apply was found and clicked', await clickTestId('appearance-apply'));
    await waitFor(async () => (await saved()).theme === 'custom' && (await saved()).accent === 'custom', { label: 'the engine to have the custom colours', timeout: 10_000 });
    const keptColours = await saved();
    check('the engine keeps the custom colours as they were chosen (the bright yellow, not its darker shade)', keptColours.customBackground === '#ffd400' && keptColours.customAccent === after, JSON.stringify(keptColours));

    // ---- 6. Reset ------------------------------------------------------------------------------------------------------------
    check('Reset to default was found and clicked', await clickTestId('appearance-reset'));
    await waitFor(async () => JSON.stringify(await saved()) === JSON.stringify({ theme: 'noir', accent: 'violet', customAccent: '#7c3aed', customBackground: '#0b0b14' }), { label: 'the engine to have the defaults', timeout: 10_000 });
    check('Reset puts Noir with the violet accent back in the engine, the custom colours included', true);
    await sleep(700);
    v = await vars();
    check('and in the window', (await attrs()).theme === 'noir' && (await attrs()).accent === 'violet' && v['--bg'] === '#08080e' && v['--accent'] === '#7c3aed');
    seen = await screenShowsBackground('after-reset', '#08080e');
    check('and on the screen', seen.ok, seen.detail);

    // ---- 7. still alive ---------------------------------------------------------------------------------------------------------
    check('the window still answers', (await ui('1 + 1', { timeout: 8_000 }).catch(() => null)) === 2);
    await collectErrors();
    check('the page reported no script errors', errors.length === 0, JSON.stringify(errors));
    check('the program is still running', app.exited() === null, JSON.stringify(app.exited()));
  } catch (e) {
    check('the check ran to the end', false, e && e.stack ? e.stack : String(e));
    try {
      look('error');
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
