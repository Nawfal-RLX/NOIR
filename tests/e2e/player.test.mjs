// The player screen against the real engine and real libmpv (without a video window: the picture
// itself is checked separately, in the desktop window). Everything the person can do has to reach
// the engine and come back as the engine's own state.
import assert from 'node:assert/strict';
import { rename } from 'node:fs/promises';
import { after, before, describe, it } from 'node:test';
import { episodesOf, launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

let stack;
let browser;
let show; // Quiet Company: six episodes of 20 seconds
let episodes;

const snapshot = () => stack.api('player_snapshot');
const settle = async (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 15_000 });
const near = (actual, expected, tolerance, what) => assert.ok(Math.abs(actual - expected) <= tolerance, `${what}: expected about ${expected}, got ${actual}`);

before(async () => {
  stack = await startStack();
  await setUpLibrary(stack);
  browser = await launchBrowser();
  ({ media: show, episodes } = await episodesOf(stack, 'Quiet Company'));
  assert.equal(episodes.length, 6, 'the demo library has six Quiet Company episodes');
  // 20-second clips: short steps, and a resume point that can happen at all
  await stack.api('settings_update', {
    patch: { player: { seekStepSeconds: 4, seekStepLongSeconds: 8, resumeMinSeconds: 3, autoplayNext: false, autoplayCountdownSeconds: 3 } },
  });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Opens the player screen on an episode and waits until the engine is playing it. */
async function watch(page, episode, { playing = true } = {}) {
  await stack.api('player_stop').catch(() => undefined);
  await page.goto(`${stack.base}/#/watch/${episode.id}`);
  await page.locator('.player').waitFor();
  if (playing) await settle('playing');
}

/**
 * Watches `episode` up to about `seconds` and leaves, then opens it again: the engine puts the film
 * back where it stopped, and the screen says so ("Resumed at ...") for a moment.
 */
async function comeBackTo(page, episode, seconds = 9) {
  // an earlier test may have played it to the end, and a film that was seen to the end starts over
  await stack.api('episode_watched', { id: episode.id, watched: false });
  await watch(page, episode);
  await stack.api('player_command', { command: { type: 'seekAbsolute', seconds } });
  await waitFor(async () => (await snapshot()).position >= seconds - 0.5, { label: `the seek to ${seconds} s` });
  await page.getByRole('button', { name: 'Back', exact: true }).click();
  await waitFor(async () => (await snapshot())?.state === 'idle', { label: 'playback to stop', timeout: 10_000 });
  await watch(page, episode);
}

/**
 * Runs a test in a fresh page and checks the page reported no errors. `failedRequests` allows the
 * browser's own console line for a request the engine answered with an error on purpose.
 */
async function withPage(run, { failedRequests = false } = {}) {
  const page = await newPage(browser);
  try {
    await run(page);
    const problems = page.problems.filter((p) => !(failedRequests && /Failed to load resource/.test(p)));
    assert.deepEqual(problems, [], 'the page reported no script errors');
  } finally {
    await stack.api('player_stop').catch(() => undefined);
    await page.context().close();
  }
}

describe('the player screen', () => {
  it('shows what is playing, and says plainly that this engine has no video window', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      assert.equal(await page.locator('h1').innerText(), show.title);
      assert.match(await page.locator('.meta-row').innerText(), /S01E01/);
      await page.getByText('runs without a video window').waitFor();
      const snap = await snapshot();
      assert.equal(snap.episodeId, episodes[0].id);
      assert.equal(snap.mediaTitle, show.title);
      assert.ok(snap.duration > 19 && snap.duration < 21, `duration ${snap.duration}`);
      // time really passes
      const before = snap.position;
      await waitFor(async () => (await snapshot()).position > before + 0.8, { label: 'the position to move' });
      await page.locator('.player__time').first().waitFor();
    }));

  it('pauses and plays with the space bar and with the button, and says so', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.keyboard.press('Space');
      await settle('paused');
      await page.locator('.osd', { hasText: 'Paused' }).waitFor();
      await page.getByRole('button', { name: 'Play', exact: true }).waitFor();
      await page.getByRole('button', { name: 'Play', exact: true }).click();
      await settle('playing');
      await page.getByRole('button', { name: 'Pause', exact: true }).click();
      await settle('paused');
      // the space bar must not also press the button that was just clicked
      await page.keyboard.press('Space');
      await settle('playing');
    }));

  it('clicking the picture pauses; double clicking leaves it alone to go full screen', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.mouse.click(600, 300);
      await settle('paused');
      await page.mouse.dblclick(600, 300);
      await sleep(500);
      assert.equal((await snapshot()).state, 'paused', 'a double click is not two clicks');
    }));

  it('jumps by the configured steps with the arrow keys, and further with Shift', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.keyboard.press('Space');
      await settle('paused');
      const start = (await snapshot()).position;
      await page.keyboard.press('ArrowRight');
      await waitFor(async () => (await snapshot()).position > start + 2, { label: 'the short jump' });
      near((await snapshot()).position, start + 4, 1.5, 'after one arrow');
      await page.locator('.osd', { hasText: '+4 s' }).waitFor();
      const mid = (await snapshot()).position;
      await page.keyboard.press('Shift+ArrowLeft');
      await waitFor(async () => (await snapshot()).position < mid - 3, { label: 'the long jump back' });
      near((await snapshot()).position, Math.max(0, mid - 8), 1.5, 'after Shift+Left');
    }));

  it('seeks where the bar is clicked, and to a tenth of the film with the number keys', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.keyboard.press('Space');
      await settle('paused');
      const box = await page.locator('.seek').boundingBox();
      assert.ok(box && box.width > 200, 'the seek bar has a width');
      await page.mouse.click(box.x + box.width * 0.75, box.y + box.height / 2);
      await waitFor(async () => Math.abs((await snapshot()).position - 15) < 1.5, { label: 'the click to seek to 75%' });
      await page.keyboard.press('2');
      await waitFor(async () => Math.abs((await snapshot()).position - 4) < 1.5, { label: 'key 2 to seek to 20%' });
      assert.equal(await page.locator('.seek').getAttribute('aria-valuemax'), String(Math.round((await snapshot()).duration)));
    }));

  it('changes the volume with the keys, the wheel and the slider, and mutes', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      const v0 = (await snapshot()).volume;
      await page.keyboard.press('ArrowDown');
      await waitFor(async () => (await snapshot()).volume < v0, { label: 'the volume to drop' });
      const v1 = (await snapshot()).volume;
      near(v1, v0 - 5, 0.6, 'one key press');
      await page.locator('.osd', { hasText: /Volume/ }).waitFor();
      await page.mouse.move(600, 300);
      await page.mouse.wheel(0, -100);
      await waitFor(async () => (await snapshot()).volume > v1, { label: 'the wheel to raise the volume' });
      await page.locator('.vol').hover();
      await page.locator('.vol__slider').fill('40');
      await waitFor(async () => Math.round((await snapshot()).volume) === 40, { label: 'the slider to set 40' });
      await page.keyboard.press('m');
      await waitFor(async () => (await snapshot()).muted, { label: 'the player to mute' });
      await page.getByRole('button', { name: 'Unmute' }).waitFor();
      await page.locator('.osd', { hasText: 'Muted' }).waitFor();
      await page.keyboard.press('m');
      await waitFor(async () => !(await snapshot()).muted, { label: 'the player to unmute' });
    }));

  it('changes the speed from the menu and with the bracket keys', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.getByRole('button', { name: /^Playback speed/ }).click();
      await page.getByRole('menuitemradio', { name: '1.5×' }).click();
      await waitFor(async () => (await snapshot()).speed === 1.5, { label: 'speed 1.5' });
      await page.getByRole('button', { name: 'Playback speed, 1.5×' }).waitFor();
      await page.keyboard.press(']');
      await waitFor(async () => (await snapshot()).speed === 2, { label: 'speed 2' });
      await page.keyboard.press('[');
      await page.keyboard.press('[');
      await waitFor(async () => (await snapshot()).speed === 1.25, { label: 'speed 1.25' });
    }));

  it('lists the real audio and subtitle tracks, switches them, and shifts the subtitles', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      const snap = await snapshot();
      assert.equal(snap.audioTracks.length, 2);
      await page.getByRole('button', { name: 'Audio track' }).click();
      const items = page.getByRole('menuitemradio');
      assert.deepEqual(await items.locator('.menu__label').allInnerTexts(), ['English', 'Japanese']);
      await page.getByRole('menuitemradio', { name: /Japanese/ }).click();
      await waitFor(async () => (await snapshot()).audioTracks.find((t) => t.lang === 'jpn')?.selected, { label: 'the Japanese track' });

      await page.getByRole('button', { name: 'Subtitles' }).click();
      assert.deepEqual(await page.getByRole('menuitemradio').locator('.menu__label').allInnerTexts().then((l) => l.slice(0, 2)), ['Off', 'English']);
      await page.getByRole('menuitemradio', { name: /English/ }).click();
      await waitFor(async () => (await snapshot()).subtitleTracks.some((t) => t.selected), { label: 'the subtitles to turn on' });

      await page.getByRole('button', { name: 'Subtitles' }).click();
      await page.getByRole('button', { name: 'Show subtitles 0.1 seconds later' }).click();
      await waitFor(async () => Math.abs((await snapshot()).subtitleDelay - 0.1) < 0.01, { label: 'the delay of 0.1 s' });
      await page.getByRole('button', { name: 'Reset' }).click();
      await waitFor(async () => Math.abs((await snapshot()).subtitleDelay) < 0.01, { label: 'the delay to reset' });
      await page.keyboard.press('Escape');

      // C goes through the tracks and back to off
      await page.keyboard.press('c');
      await waitFor(async () => !(await snapshot()).subtitleTracks.some((t) => t.selected), { label: 'C to turn them off' });
    }));

  it('changes the picture shape', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.getByRole('button', { name: 'Picture shape' }).click();
      await page.getByRole('menuitemradio', { name: '4:3' }).click();
      await waitFor(async () => (await snapshot()).videoAspect === '4:3', { label: 'the 4:3 shape' });
    }));

  it('goes to the next and the previous episode in library order', () =>
    withPage(async (page) => {
      await watch(page, episodes[1]);
      await page.keyboard.press('n');
      await waitFor(async () => (await snapshot()).episodeId === episodes[2].id, { label: 'the next episode', timeout: 15_000 });
      assert.equal(new URL(page.url()).hash, `#/watch/${episodes[2].id}`);
      await page.locator('.meta-row', { hasText: 'S01E03' }).waitFor();
      await page.getByRole('button', { name: /^Previous episode/ }).click();
      await waitFor(async () => (await snapshot()).episodeId === episodes[1].id, { label: 'the previous episode', timeout: 15_000 });
      assert.equal(new URL(page.url()).hash, `#/watch/${episodes[1].id}`);
    }));

  it('has no previous episode before the first, and no next after the last', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      assert.equal(await page.getByRole('button', { name: /^Previous episode/ }).isDisabled(), true);
      await page.keyboard.press('p');
      await sleep(400);
      assert.equal((await snapshot()).episodeId, episodes[0].id);
      await watch(page, episodes.at(-1));
      assert.equal(await page.getByRole('button', { name: /^Next episode/ }).isDisabled(), true);
    }));

  it('counts down to the next episode and plays it by itself', () =>
    withPage(async (page) => {
      await stack.api('settings_update', { patch: { player: { autoplayNext: true, autoplayCountdownSeconds: 3 } } });
      await watch(page, episodes[0]);
      await stack.api('player_command', { command: { type: 'seekAbsolute', seconds: 18.5 } });
      const card = page.locator('.upnext');
      await card.waitFor({ timeout: 15_000 });
      assert.match(await card.innerText(), /S01E02/);
      await card.getByText(/Starting in \d+ seconds?/).waitFor();
      await waitFor(async () => (await snapshot())?.episodeId === episodes[1].id && (await snapshot()).state === 'playing', {
        label: 'the next episode to start on its own',
        timeout: 15_000,
      });
      assert.equal(new URL(page.url()).hash, `#/watch/${episodes[1].id}`);
    }));

  it('lets the person cancel the countdown', () =>
    withPage(async (page) => {
      await stack.api('settings_update', { patch: { player: { autoplayNext: true, autoplayCountdownSeconds: 4 } } });
      await watch(page, episodes[2]);
      await stack.api('player_command', { command: { type: 'seekAbsolute', seconds: 18.5 } });
      const card = page.locator('.upnext');
      await card.waitFor({ timeout: 15_000 });
      await card.getByRole('button', { name: 'Cancel' }).click();
      await sleep(5000);
      assert.equal(new URL(page.url()).hash, `#/watch/${episodes[2].id}`, 'it stayed on this episode');
      await card.getByRole('button', { name: 'Play now' }).click();
      await waitFor(async () => (await snapshot()).episodeId === episodes[3].id, { label: 'Play now to go on', timeout: 15_000 });
    }));

  it('waits for the person when autoplay is off', () =>
    withPage(async (page) => {
      await stack.api('settings_update', { patch: { player: { autoplayNext: false } } });
      await watch(page, episodes[3]);
      await stack.api('player_command', { command: { type: 'seekAbsolute', seconds: 18.5 } });
      const card = page.locator('.upnext');
      await card.waitFor({ timeout: 15_000 });
      assert.equal(await card.getByText(/Starting in/).count(), 0, 'no countdown');
      await sleep(3500);
      assert.equal(new URL(page.url()).hash, `#/watch/${episodes[3].id}`);
    }));

  it('says it was the last one at the end of the last episode, and can start it again', () =>
    withPage(async (page) => {
      await watch(page, episodes.at(-1));
      await stack.api('player_command', { command: { type: 'seekAbsolute', seconds: 18.5 } });
      await page.getByText('That was the last one').waitFor({ timeout: 15_000 });
      await page.getByRole('button', { name: 'Watch again' }).click();
      await settle('playing');
      assert.ok((await snapshot()).position < 5, 'it started from the beginning');
    }));

  it('puts the person back where they stopped, and offers to start over', () =>
    withPage(async (page) => {
      await comeBackTo(page, episodes[4]);
      const chip = page.locator('.resume-chip');
      await chip.waitFor();
      assert.match(await chip.innerText(), /Resumed at 0:0[89]|Resumed at 0:1[0-1]/);
      near((await snapshot()).position, 9, 3, 'the resume position');
      await chip.getByRole('button', { name: 'Start over' }).click();
      await waitFor(async () => (await snapshot()).position < 3, { label: 'start over to rewind' });
      await chip.waitFor({ state: 'detached' });
    }));

  // "Resumed at 11:04 | Start over" is a note, not a state: it says its piece and goes, about three
  // seconds after it came. It once restarted its clock every time the screen was drawn again (a pause,
  // the controls coming and going, buffering), so it could stay for a minute or for good.
  const NOTE_MIN_MS = 2500;
  const NOTE_MAX_MS = 4200;

  it('lets the "Resumed at" note go by itself after about three seconds', () =>
    withPage(async (page) => {
      await comeBackTo(page, episodes[4]);
      const chip = page.locator('.resume-chip');
      await chip.waitFor();
      const shown = Date.now();
      await chip.waitFor({ state: 'detached', timeout: 12_000 });
      const lived = Date.now() - shown;
      assert.ok(lived >= NOTE_MIN_MS && lived <= NOTE_MAX_MS, `the note stayed ${lived} ms; it is meant to go after about 3000`);
      // and it stays gone
      await sleep(1500);
      assert.equal(await chip.count(), 0, 'the note did not come back');
    }));

  it('lets the "Resumed at" note go on time while the screen is drawn again and again', () =>
    withPage(async (page) => {
      await comeBackTo(page, episodes[4]);
      const chip = page.locator('.resume-chip');
      await chip.waitFor();
      const shown = Date.now();
      // Each pause and each play is a change of the player's state, which draws the screen again;
      // the pointer brings the controls back, which draws it again too.
      let draws = 0;
      while ((await chip.count()) > 0 && Date.now() - shown < 9000) {
        await page.keyboard.press('Space');
        await page.mouse.move(300 + (draws % 2) * 40, 300);
        draws += 1;
        await sleep(350);
      }
      const lived = Date.now() - shown;
      assert.ok(draws >= 4, `the screen was drawn again only ${draws} times meanwhile`);
      assert.ok(lived >= NOTE_MIN_MS && lived <= NOTE_MAX_MS, `the note stayed ${lived} ms while the screen kept changing; it is meant to go after about 3000`);
    }));

  it('stops playing when the person leaves the screen', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.getByRole('button', { name: 'Back', exact: true }).click();
      await waitFor(async () => (await snapshot())?.state === 'idle', { label: 'playback to stop', timeout: 10_000 });
    }));

  it('hides the controls and the cursor while a film plays, and brings them back on movement', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.mouse.move(500, 300);
      await page.locator('.player--bare').waitFor({ timeout: 8000 });
      await page.locator('.player--idle').waitFor();
      await page.mouse.move(520, 320);
      await page.locator('.player--bare').waitFor({ state: 'detached' });
      // paused: they stay
      await page.keyboard.press('Space');
      await settle('paused');
      await sleep(3500);
      assert.equal(await page.locator('.player--bare').count(), 0);
    }));

  it('keeps the keys for an open menu and does not seek behind it', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.keyboard.press('Space');
      await settle('paused');
      const at = (await snapshot()).position;
      await page.getByRole('button', { name: 'Audio track' }).click();
      await page.keyboard.press('ArrowRight');
      await sleep(400);
      near((await snapshot()).position, at, 0.2, 'position while a menu is open');
      await page.keyboard.press('Escape');
      await page.getByRole('menu').waitFor({ state: 'detached' });
      assert.match(new URL(page.url()).hash, /#\/watch\//, 'Escape closed the menu and did not leave the screen');
    }));

  it('opens the shortcut list with the question mark', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await page.keyboard.press('Shift+Slash');
      await page.getByRole('dialog').waitFor();
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached' });
    }));

  it('says that an episode that is not in the library is not available', () =>
    withPage(async (page) => {
      await page.goto(`${stack.base}/#/watch/987654`);
      await page.getByText('This episode is not available').waitFor();
      await page.getByRole('button', { name: 'Go back' }).waitFor();
      assert.equal((await snapshot()).state, 'idle');
    }, { failedRequests: true }));

  it('explains a file that is no longer where it was, and offers another try', () =>
    withPage(async (page) => {
      const gone = episodes[5];
      const file = gone.filePath;
      assert.ok(file, 'the episode knows its file');
      await rename(file, `${file}.hidden`);
      try {
        await watch(page, gone, { playing: false });
        await page.getByText('Playback could not start').waitFor();
        assert.match(await page.locator('.player__card').innerText(), /not at its saved location|no longer|missing/i);
      } finally {
        await rename(`${file}.hidden`, file);
      }
      await page.getByRole('button', { name: 'Try again' }).click();
      await settle('playing');
      await page.locator('.player__card').waitFor({ state: 'detached' });
    }, { failedRequests: true }));
});
