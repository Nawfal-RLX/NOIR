// Discord Rich Presence against the real engine and real libmpv, through the real Settings screen.
//
// A Discord of the test's own listens on `discord-ipc-0` in a temporary folder (the engine is told where
// with NOIR_DEV_DISCORD_DIR; it never looks anywhere else here, so a Discord on the machine running the
// tests is never touched). The fake greets and answers the way Discord's documented local protocol says
// and writes down every byte it is given. What this shows is how NOIR behaves towards that protocol. It does
// not show what the real Discord app does with it: that has never been run here.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { APPLICATION_ID, FakeDiscord } from './fake-discord.mjs';
import { episodesOf, launchBrowser, newPage, sleep, setUpLibrary, startStack, waitFor } from './harness.mjs';

const ipcDir = mkdtempSync(path.join(tmpdir(), 'noir-discord-'));
process.env.NOIR_DEV_DISCORD_DIR = ipcDir;

let stack;
let browser;
let fake;
let show;
let episodes;

const api = (command, params) => stack.api(command, params);
const discord = async () => (await api('settings_get')).discord;
const snapshot = () => api('player_snapshot');
const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 15_000 });
const nowSeconds = () => Math.floor(Date.now() / 1000);
const goto = (page, hash) => page.goto(`${stack.base}/#${hash}`);

const LOGO = 'noir_logo';
const TAGLINE = 'NOIR — Your personal cinematic library';

/**
 * What the profile's second line says, by the rules the card follows (written out here on purpose, so that
 * the test states the rule instead of asking the engine what it thinks): "S1 • E1 · Name" for an episode,
 * "Season 1 • Episode 1 · Name" where that still fits a line of 34 characters, "Paused · " in front when
 * paused (and the name left out if it no longer fits).
 */
function episodeLine(snap, { paused = false } = {}) {
  const [, season, number] = /^S(\d+)E(\d+)$/.exec(snap.episodeLabel) ?? [];
  assert.ok(season, `an episode label with numbers: ${snap.episodeLabel}`);
  const [s, n] = [Number(season), Number(number)];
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
function isLibraryCard(card) {
  return (
    card?.details === 'Exploring the NOIR universe' &&
    card.state === 'Discovering anime, movies & series' &&
    Number.isInteger(card.timestamps?.start) &&
    card.timestamps.end === undefined &&
    card.assets?.large_image === LOGO &&
    card.assets.large_text === TAGLINE &&
    card.assets.small_image === undefined
  );
}

before(async () => {
  fake = new FakeDiscord(ipcDir);
  await fake.start();
  stack = await startStack();
  await setUpLibrary(stack);
  browser = await launchBrowser();
  ({ media: show, episodes } = await episodesOf(stack, 'Quiet Company'));
  await api('settings_update', { patch: { player: { autoplayNext: false, resumePlayback: false } } });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  await fake?.quit();
  rmSync(ipcDir, { recursive: true, force: true });
});

/** The app as a person first has it: Discord off and not consented to, nothing playing, nothing seen. */
async function fresh() {
  await api('player_stop').catch(() => undefined);
  await api('settings_update', { patch: { discord: { enabled: false, consentGiven: false, showActivity: true } } });
  await waitFor(() => fake.connected === 0, { label: 'NOIR to let go of Discord' });
  fake.forget();
}

/** Runs a test in a fresh page and checks the page reported no errors. */
async function withPage(run) {
  const page = await newPage(browser);
  try {
    await fresh();
    await run(page);
    assert.deepEqual(page.problems, [], 'the page reported no script errors');
  } finally {
    await api('player_stop').catch(() => undefined);
    await page.context().close();
  }
}

const state = (page) => page.locator('[data-discord-state]');
const sentence = (page) => page.locator('[data-discord-sentence]');
const stateIs = (page, wanted) => waitFor(async () => (await state(page).getAttribute('data-discord-state')) === wanted, { label: `the Discord status to be ${wanted}`, timeout: 15_000 });
const lineIs = (predicate, label) => waitFor(() => predicate(fake.last), { label, timeout: 15_000 });
const mainSwitch = (page) => page.getByRole('switch', { name: 'Show NOIR on my Discord profile' });
const titleSwitch = (page) => page.getByRole('switch', { name: 'Show what I am watching' });
const consent = (page) => page.getByRole('dialog', { name: 'Show NOIR on your Discord profile?' });

/** Turns it on through the dialog, as a person would, and waits for the connection. */
async function allow(page) {
  await goto(page, '/settings/discord');
  await mainSwitch(page).click();
  await consent(page).getByRole('button', { name: 'Allow and turn on' }).click();
  await stateIs(page, 'connected');
}

async function play(episode) {
  await api('player_open', { episodeId: episode.id });
  await settle('playing');
}

describe('Discord Rich Presence', () => {
  it('is off, and silent, until the person turns it on', () =>
    withPage(async (page) => {
      assert.deepEqual(await discord(), { enabled: false, consentGiven: false, showActivity: true }, 'off, not consented to, naming the title once it is on');
      await goto(page, '/settings/discord');
      await page.getByRole('heading', { name: 'Discord Rich Presence' }).waitFor();
      assert.equal(await mainSwitch(page).isChecked(), false);
      assert.equal(await state(page).innerText(), 'Off');
      assert.match(await sentence(page).innerText(), /not looking for Discord and shares nothing/);
      // Discord is there, listening, and NOIR does not so much as knock
      await sleep(1500);
      assert.equal(fake.connections, 0, 'a default NOIR never touches Discord');
      // and watching something changes nothing
      await play(episodes[0]);
      await sleep(1000);
      assert.equal(fake.connections, 0);
      assert.equal(fake.raw, '');
    }));

  it('asks first, says what is and is not shared, and "Not now" connects nothing and agrees to nothing', () =>
    withPage(async (page) => {
      await goto(page, '/settings/discord');
      await mainSwitch(page).click();
      const dialog = consent(page);
      await dialog.waitFor();
      const text = await dialog.innerText();
      for (const phrase of [
        'What your profile shows',
        'The title and the episode you are watching',
        'What is never shared',
        'File names, folder names',
        'Your library, your watch history',
        'does not sign in to Discord',
        'sends nothing over the internet itself',
        'loads the artwork from its public address',
        'public web address',
        'Pictures from your own computer',
        'only after you agree',
        'removes NOIR from your profile',
      ]) {
        assert.ok(text.includes(phrase), `the dialog says "${phrase}"`);
      }
      // the safe button has the focus, so that Enter alone does not consent
      assert.equal(await page.evaluate(() => document.activeElement?.textContent), 'Not now');
      await dialog.getByRole('button', { name: 'Not now' }).click();
      await dialog.waitFor({ state: 'detached' });
      assert.equal(await mainSwitch(page).isChecked(), false, 'the switch is back off');
      // Escape is "not now" as well
      await mainSwitch(page).click();
      await dialog.waitFor();
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'detached' });
      assert.deepEqual(await discord(), { enabled: false, consentGiven: false, showActivity: true }, 'nothing was agreed to');
      await sleep(1200);
      assert.equal(fake.connections, 0, 'and nothing was connected to');
      assert.equal(await state(page).innerText(), 'Off');
    }));

  it('connects after "Allow and turn on", says hello as NOIR, and shows the library line and nothing more', () =>
    withPage(async (page) => {
      await allow(page);
      assert.deepEqual(await discord(), { enabled: true, consentGiven: true, showActivity: true }, 'saved');
      assert.equal(await state(page).innerText(), 'Connected');
      assert.match(await sentence(page).innerText(), /Connected to the Discord app on this computer as E2E User\./);
      assert.deepEqual(fake.handshakes, [{ v: 1, client_id: APPLICATION_ID }]);
      await lineIs(isLibraryCard, 'the library card');
      assert.deepEqual(Object.keys(fake.last).sort(), ['assets', 'details', 'state', 'timestamps'], 'two lines, a clock and the logo: no link, no button, nothing else');
      assert.ok(Math.abs(fake.last.timestamps.start - nowSeconds()) <= 10, 'the clock of the open library starts about now');
      const command = fake.commands.at(-1);
      assert.equal(command.cmd, 'SET_ACTIVITY');
      assert.ok(Number.isInteger(command.args.pid) && command.args.pid > 0, 'filed under NOIR’s process id, so Discord clears it when NOIR is gone');
      assert.equal(typeof command.nonce, 'string');
      await page.getByText('Your profile says you are exploring your NOIR library.').waitFor();
    }));

  it('shows the series, the episode, its picture and a time bar while playing, takes the bar away on pause, and goes back to the library when it stops', (t) =>
    withPage(async (page) => {
      await allow(page);
      await play(episodes[0]);
      await lineIs((l) => l?.details === show.title, 'the series');
      const snap = await snapshot();
      const card = fake.last;
      t.diagnostic(`the card: ${JSON.stringify(card)}`);
      assert.equal(card.type, 3, 'watching, not playing');
      assert.equal(card.state, episodeLine(snap), 'the second line is the season and episode, and the episode name');
      assert.match(card.state, /^(Season 1 • Episode 1|S1 • E1)/, card.state);
      const expectedStart = nowSeconds() - snap.position;
      assert.ok(Math.abs(card.timestamps.start - expectedStart) <= 6, `the bar started about ${expectedStart}, not ${card.timestamps.start}`);
      assert.ok(Math.abs(card.timestamps.end - card.timestamps.start - snap.duration) <= 1.5, 'the bar ends when the film does');
      assert.deepEqual(Object.keys(card).sort(), ['assets', 'details', 'state', 'timestamps', 'type'], 'no link, no button, nothing else');
      // the picture: the demo library's own artwork (served from this computer, so it may be named here), or
      // the logo when a title has none; the logo is in the corner of a picture and never beside itself
      const art = card.assets.large_image;
      if (art === LOGO) {
        assert.deepEqual(card.assets, { large_image: LOGO, large_text: TAGLINE });
      } else {
        assert.match(art, /^http:\/\/127\.0\.0\.1:\d+\/.*still.*\.(jpg|png|webp)$/, 'the episode’s own still, as the test library supplied it');
        assert.equal(card.assets.small_image, LOGO);
        assert.equal(card.assets.small_text, TAGLINE);
        assert.ok(card.assets.large_text.includes(show.title), 'the tooltip names the series');
        assert.ok(card.assets.large_text.includes('Season 1 • Episode 1'), 'and the season and episode in full');
        if (snap.episodeTitle && snap.episodeTitle !== snap.mediaTitle) assert.ok(card.assets.large_text.includes(snap.episodeTitle), 'and the episode name');
      }
      await page.getByText('Your profile shows what you are watching.').waitFor();
      assert.equal(await page.locator('[data-discord-state]').innerText(), 'Connected');

      await api('player_command', { command: { type: 'pause' } });
      await settle('paused');
      await lineIs((l) => l?.state?.startsWith('Paused · '), 'the paused line');
      assert.equal(fake.last.details, show.title);
      assert.equal(fake.last.state, episodeLine(snap, { paused: true }));
      assert.equal(fake.last.timestamps, undefined, 'a paused film counts nothing');
      assert.equal(fake.last.assets.large_image, art, 'the picture stays');

      await api('player_command', { command: { type: 'resume' } });
      await settle('playing');
      await lineIs((l) => l?.timestamps && l.state === episodeLine(snap), 'the bar again');

      const left = nowSeconds();
      await api('player_stop');
      await lineIs(isLibraryCard, 'the library card again');
      assert.ok(fake.last.timestamps.start >= left, 'the library clock starts when the film is left, not before');
    }));

  it('keeps the title to itself when "Show what I am watching" is off, in every byte that is sent after', () =>
    withPage(async (page) => {
      await allow(page);
      await play(episodes[1]);
      await lineIs((l) => l?.details === show.title, 'the title');
      const snap = await snapshot();
      assert.ok(snap.episodeTitle, 'the episode has a name to keep private');

      await titleSwitch(page).click();
      await waitFor(async () => (await discord()).showActivity === false, { label: 'the setting to be saved' });
      await lineIs((l) => l?.details === 'A private screening', 'the private card');
      const mark = fake.raw.length;
      assert.deepEqual(fake.last, { type: 3, details: 'A private screening', state: 'Details kept private', assets: { large_image: LOGO, large_text: TAGLINE } }, 'the whole card: no title, no picture of it, no times');
      await page.getByText('Your profile says you are at a private screening, without the title.').waitFor();

      // pausing, resuming, and another episode: none of it names anything
      await api('player_command', { command: { type: 'pause' } });
      await settle('paused');
      await sleep(900);
      await api('player_command', { command: { type: 'resume' } });
      await settle('playing');
      await sleep(900);
      await play(episodes[2]);
      await sleep(1200);
      const sent = fake.raw.slice(mark);
      for (const never of [show.title, snap.episodeTitle, snap.fileName, 'S01E', 'S1 •', 'Season', 'Paused', 'timestamps', 'http', '127.0.0.1']) {
        if (!never) continue;
        assert.ok(!sent.includes(never), `"${never}" was sent after the title was made private: ${sent}`);
      }
      // the other way: switched back on, it names the title again
      await titleSwitch(page).click();
      await lineIs((l) => l?.details === show.title, 'the title again');
    }));

  it('switching it off clears the profile and lets go; withdrawing the consent makes it ask again', (t) =>
    withPage(async (page) => {
      await allow(page);
      await play(episodes[0]);
      await lineIs((l) => l?.details === show.title, 'the title');

      await mainSwitch(page).click();
      await waitFor(async () => (await state(page).innerText()) === 'Off', { label: 'the status to say Off' });
      await waitFor(() => fake.last === null, { label: 'the profile to be cleared' });
      await waitFor(() => fake.connected === 0, { label: 'NOIR to let go of Discord' });
      const seen = fake.connections;
      await sleep(1500);
      assert.equal(fake.connections, seen, 'and it does not come back by itself');
      assert.deepEqual(await discord(), { enabled: false, consentGiven: true, showActivity: true }, 'the consent is kept: it is the switch that went off');

      // on again: no dialog, because the person already agreed, and the film is shown at once
      await mainSwitch(page).click();
      await stateIs(page, 'connected');
      await lineIs((l) => l?.details === show.title, 'the title again');
      assert.equal(await page.getByRole('dialog').count(), 0, 'no question the second time');

      // withdrawing the consent clears the profile and the next "on" asks again
      await page.getByRole('button', { name: 'Withdraw consent' }).click();
      await waitFor(() => fake.last === null, { label: 'the profile to be cleared' });
      await waitFor(() => fake.connected === 0, { label: 'NOIR to let go of Discord' });
      assert.deepEqual(await discord(), { enabled: false, consentGiven: false, showActivity: true });
      const started = Date.now();
      await waitFor(async () => (await page.getByRole('button', { name: 'Withdraw consent' }).count()) === 0, { label: 'nothing left to withdraw', timeout: 5000, interval: 20 });
      t.diagnostic(`the withdraw button was gone ${Date.now() - started} ms after the engine had cleared the profile`);
      await mainSwitch(page).click();
      await consent(page).waitFor();
      await consent(page).getByRole('button', { name: 'Not now' }).click();
    }));

  it('looks for Discord while it is not running, finds it when it starts, and again after it quits', () =>
    withPage(async (page) => {
      await fake.quit();
      try {
        await api('settings_update', { patch: { discord: { consentGiven: true, enabled: true } } });
        await goto(page, '/settings/discord');
        await stateIs(page, 'waiting');
        assert.equal(await state(page).innerText(), 'Waiting for Discord');
        assert.match(await sentence(page).innerText(), /not running/);
        assert.ok(!/os error|ENOENT/i.test(await sentence(page).innerText()), 'words, not an error code');

        await fake.start();
        await stateIs(page, 'connected');
        await lineIs(isLibraryCard, 'the library card');

        // Discord quits while NOIR is playing something
        await play(episodes[0]);
        await lineIs((l) => l?.details === show.title, 'the title');
        await fake.quit();
        await stateIs(page, 'waiting');
        fake.forget(); // while nothing listens, so that nothing of the new connection is lost
        await fake.start();
        await stateIs(page, 'connected');
        await lineIs((l) => l?.details === show.title, 'the film on the new connection');
        assert.equal(fake.handshakes.length, 1, 'one greeting on the new connection');
      } finally {
        if (!fake.server) await fake.start();
      }
    }));

  it('"Reset settings" withdraws the consent too, and the profile is cleared', () =>
    withPage(async (page) => {
      await allow(page);
      await lineIs(isLibraryCard, 'the library card');
      await api('settings_reset');
      await waitFor(() => fake.last === null, { label: 'the profile to be cleared' });
      await waitFor(() => fake.connected === 0, { label: 'NOIR to let go of Discord' });
      assert.deepEqual(await discord(), { enabled: false, consentGiven: false, showActivity: true });
      await waitFor(async () => (await state(page).innerText()) === 'Off', { label: 'the screen to say Off' });
      await api('settings_update', { patch: { player: { autoplayNext: false, resumePlayback: false } } });
    }));

  it('closing NOIR clears the profile, and what the person chose is still there when it opens again', async () => {
    const page = await newPage(browser);
    await fresh();
    await allow(page);
    await play(episodes[0]);
    await lineIs((l) => l?.details === show.title, 'the title');
    assert.deepEqual(page.problems, []);
    await page.context().close();

    const demo = stack.demo;
    await stack.stop({ keep: true });
    await waitFor(() => fake.last === null, { label: 'the profile to be cleared as NOIR closed', timeout: 10_000 });
    await waitFor(() => fake.connected === 0, { label: 'the connection to be closed', timeout: 10_000 });

    // opened again: it has been agreed to, so it connects by itself, and shows the library
    fake.forget();
    stack = await startStack({ demo });
    await waitFor(() => fake.connected === 1, { label: 'NOIR to find Discord again', timeout: 20_000 });
    await lineIs(isLibraryCard, 'the library card after the restart');
    assert.deepEqual(await discord(), { enabled: true, consentGiven: true, showActivity: true });
    assert.deepEqual(fake.handshakes, [{ v: 1, client_id: APPLICATION_ID }]);
  });
});
