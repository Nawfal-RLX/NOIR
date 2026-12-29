#!/usr/bin/env node
// Discord Rich Presence in the REAL desktop window: the shell binary you give it, on a display of its own
// (Xvfb + i3), with a Discord of its own to talk to. Nothing here touches the real library, the real settings,
// the real display or a real Discord: the X server, the home folder, the data folder and the folder the
// stand-in Discord listens in are all temporary.
//
//   node scripts/dev/discord-window.mjs --bin path/to/noir --out /some/folder
//
// The binary must be built with the `e2e` feature (`npx tauri build --no-bundle --features e2e`): only that build can
// be told where to look for Discord (NOIR_DISCORD_IPC_DIR). A plain release build would look in the places a real
// Discord uses, so this script refuses it before it starts anything.
//
// What it does, and checks, in the order a person would meet it:
//   1. a fresh NOIR: off, not agreed to, and it has not so much as knocked on Discord
//   2. Settings -> Discord: the question comes first, with what is and is not shared; "Not now" changes nothing
//   3. "Allow and turn on": it connects, greets as the NOIR application, and the profile is the library card
//      ("Exploring the NOIR universe", the tagline, the logo, a clock that starts now)
//   4. an episode in the window: the card is "Watching": the series, "S1 • E1 · Name", the episode's own picture
//      with the logo in its corner, a time bar; pause says "Paused" and takes the bar away; resume brings it back
//   5. "Show what I am watching" off: "A private screening", the logo, and not one byte sent afterwards names
//      anything (no title, no file, no picture address)
//   6. the episode stops: back to the library card
//   7. the switch off: the profile is cleared and the connection is let go
//   8. on again (no second question), then the window is CLOSED the way i3's kill does it: the profile is cleared
//      and the program ends
// Pictures of the screen are written next to the report. It exits with 1 if anything failed.
//
// What this is: NOIR's behaviour towards Discord's documented local protocol, in the window a person uses. What it
// is not: the real Discord app, which has never been run here.
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureClips, createLibrary } from '../lib/demo-library.mjs';
import { APPLICATION_ID, FakeDiscord } from '../../tests/e2e/fake-discord.mjs';
import { startApp, startDisplay, waitFor, sleep, screenshot, removeQuietly, run } from './real-window.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : fallback;
};
const bin = path.resolve(opt('--bin', path.join(root, 'target', 'release', 'noir')));
const label = opt('--label', 'discord-window');
const outDir = path.resolve(opt('--out', process.cwd()));
mkdirSync(outDir, { recursive: true });

if (!readFileSync(bin).includes('NOIR_DISCORD_IPC_DIR')) {
  console.error(`${bin} was not built with the e2e feature, so it cannot be pointed away from a real Discord. Build one with:\n  npx tauri build --no-bundle --features e2e`);
  process.exit(2);
}

const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok, detail: ok ? '' : String(detail) });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok || !detail ? '' : `\n        ${String(detail).split('\n').join('\n        ')}`}`);
};
// equal in every value, whatever order the keys come in
const canon = (v) => JSON.stringify(v, (_, x) => (x && typeof x === 'object' && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) : x));
const same = (a, b) => canon(a) === canon(b);

const work = mkdtempSync(path.join(tmpdir(), 'noir-discord-win-'));
const ipcDir = path.join(work, 'ipc');
mkdirSync(ipcDir);
const children = [];

const clips = ensureClips(path.join(work, 'clips'));
const libraryDir = path.join(work, 'library');
createLibrary(libraryDir, clips, { only: ['Quiet Company (2021),series'] });

const mockPort = 4900 + Math.floor(Math.random() * 90);
children.push(spawn(process.execPath, [path.join(root, 'scripts', 'mock-providers.mjs')], { env: { ...process.env, MOCK_PORT: String(mockPort) }, stdio: 'ignore' }));
await waitFor(async () => (await fetch(`http://127.0.0.1:${mockPort}/__mock/stats`).catch(() => null))?.ok, { label: 'the mock providers' });

const fake = new FakeDiscord(ipcDir);
await fake.start();

const display = await startDisplay({ width: 1440, height: 900 });
const app = await startApp({
  bin,
  display,
  dataDir: path.join(work, 'data'),
  label,
  logDir: outDir,
  env: {
    RUST_LOG: 'info',
    NOIR_DISCORD_IPC_DIR: ipcDir,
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
const discordSettings = async () => (await engine('settings_get')).discord;
const snapshot = () => engine('player_snapshot');
const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 30_000 });
const lineIs = (predicate, what) => waitFor(() => predicate(fake.last), { label: what, timeout: 20_000 });
const statusWord = () => ui(`document.querySelector('[data-discord-state]')?.getAttribute('data-discord-state') ?? null`);
const stateIs = (wanted) => waitFor(async () => (await statusWord().catch(() => null)) === wanted, { label: `the Discord status to be ${wanted}`, timeout: 20_000 });
const sentence = () => ui(`document.querySelector('[data-discord-sentence]')?.textContent.trim() ?? null`);
const clickSwitch = (name) =>
  ui(`(() => {
    const s = document.querySelector('input[role="switch"][aria-label=${JSON.stringify(name)}]');
    if (!s) return false;
    s.click();
    return true;
  })()`);
const dialogText = () => ui(`document.querySelector('[role="dialog"]')?.innerText ?? null`);
const dialogGone = () => waitFor(async () => (await dialogText()) === null, { label: 'the dialog to close', timeout: 8_000 });
const clickInDialog = (name) =>
  ui(`(() => {
    const b = [...document.querySelectorAll('[role="dialog"] button')].find((x) => x.textContent.trim() === ${JSON.stringify(name)});
    if (!b) return false;
    b.click();
    return true;
  })()`);
const MAIN = 'Show NOIR on my Discord profile';
const LOGO = 'noir_logo';
const TAGLINE = 'NOIR — Your personal cinematic library';
/**
 * What the second line says, by the rule the card follows (written out here so that this script states the
 * rule instead of asking the program what it thinks): "S1 • E1 · Name", "Season 1 • Episode 1 · Name" where that
 * fits a line of 34 characters, "Paused · " in front when paused (the name left out if it no longer fits).
 */
function episodeLine(snap, paused = false) {
  const m = /^S(\d+)E(\d+)$/.exec(snap.episodeLabel ?? '');
  if (!m) return null;
  const [s, n] = [Number(m[1]), Number(m[2])];
  const [long, short] = s === 0 ? [`Specials • Episode ${n}`, `Specials • E${n}`] : [`Season ${s} • Episode ${n}`, `S${s} • E${n}`];
  const name = snap.episodeTitle && snap.episodeTitle.toLowerCase() !== snap.mediaTitle.toLowerCase() ? snap.episodeTitle : null;
  const prefix = paused ? 'Paused · ' : '';
  const fits = (t) => [...t].length <= 34;
  if (!name) return `${prefix}${long}`;
  if (fits(`${prefix}${long} · ${name}`)) return `${prefix}${long} · ${name}`;
  if (!paused || fits(`${prefix}${short} · ${name}`)) return `${prefix}${short} · ${name}`;
  return `${prefix}${short}`;
}
/** The library card: two lines, a clock that starts about now, the logo and its tagline. */
const isLibraryCard = (c) =>
  c?.details === 'Exploring the NOIR universe' &&
  c.state === 'Discovering anime, movies & series' &&
  Number.isInteger(c.timestamps?.start) &&
  c.timestamps.end === undefined &&
  c.assets?.large_image === LOGO &&
  c.assets.large_text === TAGLINE &&
  c.assets.small_image === undefined;

let exitCode = 0;
try {
  await app.ready(90_000);
  await ui(`(() => {
    window.__errors = [];
    window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message));
    window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason)));
    return true;
  })()`);
  await engine('root_add', { path: libraryDir, label: null });
  await waitFor(async () => !(await engine('scan_status')).some((s) => s.state === 'running'), { timeout: 180_000, interval: 500, label: 'the first scan' });
  await engine('onboarding_complete');
  await waitFor(async () => (await engine('metadata_status')).pending === 0, { timeout: 120_000, interval: 500, label: 'the metadata queue to empty' }).catch(() => {});
  const page = await engine('library_list', { query: { limit: 50 } });
  const show = page.items.find((m) => m.title.toLowerCase().includes('quiet company'));
  const episodes = show ? (await engine('media_episodes', { id: show.id })).filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number) : [];
  check('the demo library has a series with films to watch', show && episodes.length >= 2, JSON.stringify(page.items.map((m) => m.title)));
  await ui(`(() => { window.__errors = []; location.hash = '#/'; setTimeout(() => location.reload(), 50); return true; })()`);
  await sleep(2500);
  await app.ready(90_000);
  await ui(`(() => {
    window.__errors = [];
    window.addEventListener('error', (e) => window.__errors.push('error: ' + e.message));
    window.addEventListener('unhandledrejection', (e) => window.__errors.push('rejection: ' + (e.reason && e.reason.message ? e.reason.message : e.reason)));
    return true;
  })()`);

  // ---- 1. a fresh NOIR ---------------------------------------------------------------------------------
  check('a fresh NOIR: Discord off, not agreed to, naming the title once it is on', same(await discordSettings(), { enabled: false, consentGiven: false, showActivity: true }), JSON.stringify(await discordSettings()));
  await go('#/settings/discord');
  await waitFor(async () => (await statusWord().catch(() => null)) !== null, { label: 'the Discord settings to show', timeout: 15_000 });
  check('the status says Off and that nothing is looked for', (await statusWord()) === 'disabled' && /not looking for Discord and shares nothing/.test(await sentence()), `${await statusWord()} / ${await sentence()}`);
  await sleep(1800);
  check('NOIR has not so much as knocked on the Discord that is listening', fake.connections === 0, `${fake.connections} connections`);

  // ---- 2. the question first -----------------------------------------------------------------------------
  check('the main switch is there and off', (await clickSwitch(MAIN)) === true);
  await waitFor(async () => (await dialogText()) !== null, { label: 'the question', timeout: 8_000 });
  const asked = await dialogText();
  const phrases = ['Show NOIR on your Discord profile?', 'What your profile shows', 'The title and the episode you are watching', 'What is never shared', 'File names, folder names', 'does not sign in to Discord', 'sends nothing over the internet itself', 'loads the artwork from its public address', 'public web address', 'Pictures from your own computer', 'only after you agree', 'removes NOIR from your profile'];
  const missing = phrases.filter((p) => !asked.includes(p));
  check('the question says what is shared, what never is, and how to stop', missing.length === 0, `missing: ${missing.join(' | ')}`);
  check('the safe button, "Not now", has the focus (Enter alone does not consent)', (await ui(`document.activeElement?.textContent ?? null`)) === 'Not now');
  // The question is on the page as soon as the check above sees it, but a picture of the screen needs a moment longer:
  // the box fades in, and this window paints in software on a display with no graphics card.
  const painted = await ui(`(() => {
    const scrim = document.querySelector('.dialog-scrim');
    const box = document.querySelector('[role="dialog"]');
    if (!scrim || !box) return null;
    const r = box.getBoundingClientRect();
    return { scrimOpacity: getComputedStyle(scrim).opacity, boxOpacity: getComputedStyle(box).opacity, inView: r.width > 300 && r.height > 200 && r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight };
  })()`);
  await sleep(1200);
  shot('question');
  console.log(`[${label}] the question box: ${JSON.stringify(painted)}`);
  check('the question box is inside the window, full size', painted?.inView === true, JSON.stringify(painted));
  await clickInDialog('Not now');
  await dialogGone();
  await sleep(1500);
  check('"Not now": nothing was agreed to and nothing was connected to', same(await discordSettings(), { enabled: false, consentGiven: false, showActivity: true }) && fake.connections === 0, `${JSON.stringify(await discordSettings())} / ${fake.connections}`);

  // ---- 3. allowed -----------------------------------------------------------------------------------------
  await clickSwitch(MAIN);
  await waitFor(async () => (await dialogText()) !== null, { label: 'the question again', timeout: 8_000 });
  await clickInDialog('Allow and turn on');
  await stateIs('connected');
  check('allowed: saved as enabled and agreed to', same(await discordSettings(), { enabled: true, consentGiven: true, showActivity: true }), JSON.stringify(await discordSettings()));
  check('the screen says who it is connected as', /Connected to the Discord app on this computer as E2E User\./.test(await sentence()), await sentence());
  check('it greeted as the NOIR application and no other', same(fake.handshakes, [{ v: 1, client_id: APPLICATION_ID }]), JSON.stringify(fake.handshakes));
  await lineIs(isLibraryCard, 'the library card');
  check('the whole profile is the library card: two lines, a clock from now, the logo and its tagline; no link, no button', same(Object.keys(fake.last).sort(), ['assets', 'details', 'state', 'timestamps']) && Math.abs(fake.last.timestamps.start - Math.floor(Date.now() / 1000)) <= 10, JSON.stringify(fake.last));
  const first = fake.commands.at(-1);
  check('it is filed under NOIR’s own process id', Number.isInteger(first.args.pid) && first.args.pid > 0 && first.args.pid !== process.pid, JSON.stringify(first.args.pid));
  shot('connected');
  // the sketches of the card sit further down the page: bring them into view for a second picture
  const sketched = await ui(`(() => {
    const cards = document.querySelector('.dcards');
    if (!cards) return null;
    cards.scrollIntoView({ block: 'center' });
    const r = cards.getBoundingClientRect();
    return { count: cards.children.length, text: cards.innerText.replace(/\\s+/g, ' ').trim(), inView: r.top >= 0 && r.bottom <= innerHeight + 1 };
  })()`);
  await sleep(1200);
  shot('sketches');
  console.log(`[${label}] the sketches: ${JSON.stringify(sketched)}`);
  check(
    'the page sketches the two cards (watching, browsing) with the words the engine really uses, in view',
    sketched?.count === 2 && sketched.inView && /Watching NOIR/.test(sketched.text) && /Exploring the NOIR universe/.test(sketched.text) && /Discovering anime, movies & series/.test(sketched.text),
    JSON.stringify(sketched),
  );

  // ---- 4. a film ------------------------------------------------------------------------------------------
  await go(`#/watch/${episodes[0].id}`);
  await settle('playing');
  const status = await engine('player_status');
  console.log(`[${label}] picture route in this window: ${status.surface}${status.surfaceNote ? ' - ' + status.surfaceNote : ''}`);
  await lineIs((l) => l?.details === show.title, 'the series');
  const snap = await snapshot();
  const card = fake.last;
  console.log(`[${label}] the card while playing: ${JSON.stringify(card)}`);
  check('the card is "Watching" (type 3), the series on the first line', card.type === 3 && card.details === show.title, JSON.stringify(card));
  check('the second line is the season and episode, and the episode name', card.state === episodeLine(snap) && /^(Season 1 • Episode 1|S1 • E1)/.test(card.state), `${card.state} / ${episodeLine(snap)}`);
  const expectedStart = Math.floor(Date.now() / 1000) - snap.position;
  check('the time bar starts about where the episode is and ends where it ends', Math.abs(card.timestamps.start - expectedStart) <= 6 && Math.abs(card.timestamps.end - card.timestamps.start - snap.duration) <= 1.5, JSON.stringify(card.timestamps));
  const art = card.assets.large_image;
  check('the big picture is the episode’s own still, the logo sits in its corner, and the tooltips say who and what', new RegExp(`^http://127\\.0\\.0\\.1:${mockPort}/img/.*still.*\\.(png|jpg|webp)$`).test(art) && card.assets.small_image === LOGO && card.assets.small_text === TAGLINE && card.assets.large_text.startsWith(`${show.title} — Season 1 • Episode 1`), JSON.stringify(card.assets));
  check('nothing else rides along: no link, no button', same(Object.keys(card).sort(), ['assets', 'details', 'state', 'timestamps', 'type']), Object.keys(card).join(','));
  await sleep(1200);
  shot('watching');
  await engine('player_command', { command: { type: 'pause' } });
  await settle('paused');
  await lineIs((l) => l?.state?.startsWith('Paused · '), 'the paused line');
  check('paused: the series stays, the second line says "Paused", the picture stays and the bar is taken away', fake.last.details === show.title && fake.last.state === episodeLine(snap, true) && fake.last.timestamps === undefined && fake.last.assets.large_image === art, JSON.stringify(fake.last));
  await engine('player_command', { command: { type: 'resume' } });
  await settle('playing');
  await lineIs((l) => l?.timestamps && l.state === episodeLine(snap), 'the bar again');
  check('resumed: the bar is back', true);

  // ---- 5. the title kept private ----------------------------------------------------------------------------
  const mark = fake.raw.length;
  await engine('settings_update', { patch: { discord: { showActivity: false } } });
  await lineIs((l) => l?.details === 'A private screening', 'the private card');
  check('"Show what I am watching" off: the card is "A private screening" with the logo, and nothing of what is on', same(fake.last, { type: 3, details: 'A private screening', state: 'Details kept private', assets: { large_image: LOGO, large_text: TAGLINE } }), JSON.stringify(fake.last));
  await engine('player_command', { command: { type: 'pause' } });
  await settle('paused');
  await sleep(900);
  await engine('player_command', { command: { type: 'resume' } });
  await settle('playing');
  await sleep(900);
  const sent = fake.raw.slice(mark);
  const leaked = [show.title, snap.episodeTitle, snap.fileName, 'S01E', 'S1 •', 'Season', 'Paused', 'timestamps', 'http', '127.0.0.1', art].filter((w) => w && sent.includes(w));
  check('not one byte sent afterwards names the title, the episode, the file, a picture or a clock', leaked.length === 0, `leaked: ${leaked.join(', ')}`);
  await engine('settings_update', { patch: { discord: { showActivity: true } } });
  await lineIs((l) => l?.details === show.title, 'the title again');

  // ---- 6. the film stops --------------------------------------------------------------------------------------
  await go('#/');
  const left = Math.floor(Date.now() / 1000);
  await engine('player_stop');
  await lineIs(isLibraryCard, 'the library card again');
  check('the episode stopped: back to the library card, whose clock starts when the episode was left', fake.last.timestamps.start >= left, JSON.stringify(fake.last.timestamps));

  // ---- 7. switched off ----------------------------------------------------------------------------------------
  await go('#/settings/discord');
  await waitFor(async () => (await statusWord().catch(() => null)) === 'connected', { label: 'the screen to show the connection', timeout: 15_000 });
  await clickSwitch(MAIN);
  await stateIs('disabled');
  await waitFor(() => fake.last === null, { label: 'the profile to be cleared', timeout: 15_000 });
  await waitFor(() => fake.connected === 0, { label: 'NOIR to let go of Discord', timeout: 15_000 });
  const seen = fake.connections;
  await sleep(1500);
  check('switched off: the profile is cleared, the connection is let go, and it does not come back by itself', fake.last === null && fake.connected === 0 && fake.connections === seen, `${JSON.stringify(fake.last)} / ${fake.connected} / ${fake.connections} vs ${seen}`);
  check('the agreement is kept: it was only the switch that went off', same(await discordSettings(), { enabled: false, consentGiven: true, showActivity: true }), JSON.stringify(await discordSettings()));

  // ---- 8. on again, then the window is closed ------------------------------------------------------------------
  await clickSwitch(MAIN);
  await stateIs('connected');
  await lineIs(isLibraryCard, 'the library card');
  check('on again: no second question', (await dialogText()) === null);
  fake.forget();
  const closing = run('i3-msg', ['kill'], display.env);
  check('the window manager was asked to close the window (i3 kill)', closing.ok, closing.err || closing.out);
  const ended = await waitFor(() => app.exited(), { timeout: 20_000, interval: 200, label: 'NOIR to end' }).catch(() => null);
  check('NOIR ended when its window was closed', !!ended, 'it was still running 20 s later');
  check('closing cleared the profile and let go of Discord', fake.last === null && fake.connected === 0, `${JSON.stringify(fake.last)} / ${fake.connected}`);
  const errors = ended ? [] : await ui('window.__errors').catch(() => []);
  check('the page reported no script errors', same(errors, []), JSON.stringify(errors));
} catch (e) {
  check('the check ran to the end', false, e && e.stack ? e.stack : String(e));
} finally {
  await app.stop().catch(() => {});
  await display.stop().catch(() => {});
  await fake.quit().catch(() => {});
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
