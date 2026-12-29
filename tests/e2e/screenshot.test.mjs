// The screenshot of the film, from the key press to the saved picture, against the real engine and
// real libmpv, with the page in a real (headless) Chromium.
//
// The operating system's Save dialog cannot be driven from a browser, so the page asks a stand-in
// (`window.__NOIR_SAVE_DIALOG__`, the same call the desktop build makes to the native dialog). The
// stand-in writes down what the page looked like the moment it was asked, and stays open until the
// test answers it, the way a dialog stays open until a person does.
//
// What is checked here is the whole path: the key, the page hiding everything, the engine pausing on a
// frame and writing it, the answer from the dialog, the file at the place chosen, the film going on.
// The native Save dialog itself, and the picture in a real desktop window, are checked elsewhere
// (scripts/dev/real-window-*.mjs) or are not checked at all (the Windows one); see docs/TESTING.md.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { episodesOf, launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

const CHORD = 'Control+Shift+S';
/** Everything the interface may put over the film. Hidden at once while a picture is being taken. */
const OVERLAYS = '.player__top,.player__bottom,.player__scrim,.osd-live,.player__busy,.resume-chip,.upnext,.player__panel,.toasts,.menu';
const FPS = 24; // the demo clips

let stack;
let browser;
let show;
let episodes;
let out; // where the pictures go; made by this test, removed by this test
let work; // frames taken out of the clip for comparison

const snapshot = () => stack.api('player_snapshot');
const settle = (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 15_000 });
const settings = () => stack.api('settings_get');
const pictures = () => readdirSync(out).filter((f) => !f.startsWith('.'));

before(async () => {
  out = mkdtempSync(path.join(tmpdir(), 'noir-shots-'));
  work = mkdtempSync(path.join(tmpdir(), 'noir-shots-work-'));
  stack = await startStack({ port: 5210, mockPort: 4210 });
  await setUpLibrary(stack);
  browser = await launchBrowser();
  ({ media: show, episodes } = await episodesOf(stack, 'Quiet Company'));
  assert.ok(episodes.length >= 2, 'the demo library has Quiet Company episodes');
  assert.ok(episodes[0].filePath && existsSync(episodes[0].filePath), 'the engine says where the file is');
  await stack.api('settings_update', { patch: { player: { autoplayNext: false, resumeMinSeconds: 3 } } });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  rmSync(out, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
});

// ---------------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------------

/** Opens the player screen on an episode, from the start, and waits until the engine is playing it. */
async function watch(page, episode, { playing = true } = {}) {
  await stack.api('player_stop').catch(() => undefined);
  await stack.api('episode_watched', { id: episode.id, watched: false });
  await page.goto(`${stack.base}/#/watch/${episode.id}`);
  await page.locator('.player').waitFor();
  if (playing) await settle('playing');
}

/** Runs a test in a fresh page and checks the page reported no errors of its own. */
async function withPage(run, { failedRequests = false } = {}) {
  const page = await newPage(browser);
  try {
    await run(page);
    const problems = page.problems.filter((p) => !(failedRequests && /Failed to load resource/.test(p)));
    assert.deepEqual(problems, [], 'the page reported no script errors');
  } finally {
    await stack.api('player_stop').catch(() => undefined);
    await stack.api('settings_update', { patch: { screenshot: { shortcut: 'Ctrl+Shift+S', format: 'png' } } }).catch(() => undefined);
    await page.context().close();
  }
}

/**
 * Puts a stand-in where the operating system's Save dialog would be. Every call is recorded together with what the
 * page looked like when it was made, and stays open until `answer` closes it. `behaviour` can also make it fail.
 */
async function standInDialog(page, behaviour = 'wait') {
  await page.evaluate(
    ([overlays, how]) => {
      window.__dialogs = [];
      window.__NOIR_SAVE_DIALOG__ = (options) => {
        const root = document.documentElement;
        const record = {
          options,
          capturing: root.classList.contains('is-capturing'),
          // every overlay that is still on show (a hidden one is `visibility: hidden`)
          shown: [...document.querySelectorAll(overlays)].filter((el) => getComputedStyle(el).visibility !== 'hidden').map((el) => el.className),
          cursor: getComputedStyle(document.querySelector('.player')).cursor,
          fullscreen: Boolean(document.fullscreenElement),
        };
        window.__dialogs.push(record);
        if (how === 'throw') return Promise.reject(new Error('This stand-in dialog cannot open.'));
        return new Promise((resolve) => {
          record.resolve = resolve;
        });
      };
    },
    [OVERLAYS, behaviour],
  );
}

const dialogs = (page) => page.evaluate(() => (window.__dialogs ?? []).map(({ resolve, ...rest }) => rest));
const answer = (page, value) => page.evaluate((v) => window.__dialogs.at(-1).resolve(v), value);
const capturingNow = (page) => page.evaluate(() => document.documentElement.classList.contains('is-capturing'));
const opened = async (page, count = 1) => {
  await waitFor(async () => (await dialogs(page)).length >= count, { label: `the Save dialog to open (${count})`, timeout: 15_000 });
  return (await dialogs(page))[count - 1];
};

/** Makes the controls show, the way a person moving the mouse does. */
async function showControls(page) {
  await page.mouse.move(500, 380);
  await page.mouse.move(540, 400);
  await waitFor(async () => (await page.locator('.player__bottom').evaluate((el) => getComputedStyle(el).visibility)) === 'visible', { label: 'the controls to show' });
}

const controlsState = (page) =>
  page.evaluate(() => {
    const bar = document.querySelector('.player__bottom');
    const s = bar ? getComputedStyle(bar) : null;
    return { visibility: s?.visibility, opacity: s ? Number(s.opacity) : null };
  });

// ---- looking at pictures, with ffmpeg ------------------------------------------------------------

function pngSize(file) {
  const b = readFileSync(file);
  assert.deepEqual([...b.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], `${file} is a PNG`);
  return { width: b.readUInt32BE(16), height: b.readUInt32BE(20) };
}

function isJpeg(file) {
  const b = readFileSync(file);
  return b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff && b.at(-2) === 0xff && b.at(-1) === 0xd9;
}

/**
 * PSNR (dB) between two pictures of the same size; `Infinity` when they are identical. `through` is an ffmpeg filter
 * applied to both first: `format=gray` compares brightness only, a small `scale` compares colours coarsely.
 */
function psnr(a, b, through = null) {
  const graph = through ? `[0:v]${through}[a];[1:v]${through}[b];[a][b]psnr` : 'psnr';
  const r = spawnSync('ffmpeg', ['-hide_banner', '-i', a, '-i', b, '-lavfi', graph, '-f', 'null', '-'], { encoding: 'utf8' });
  const m = /average:(inf|[\d.]+)/.exec(r.stderr);
  if (!m) throw new Error(`ffmpeg could not compare ${a} with ${b}: ${r.stderr.slice(-300)}`);
  return m[1] === 'inf' ? Infinity : Number(m[1]);
}

/**
 * Why brightness and a coarse look, and not every pixel in colour: libmpv and ffmpeg both turn the film's 4:2:0 video into
 * RGB, but they smooth the colour differently, and the demo clips (a synthetic test card, with one-pixel colour edges) show
 * every bit of that difference at the edges. Brightness is not affected, and neither are the colours of areas.
 */
const BRIGHTNESS = 'format=gray';
const COLOURS = 'scale=40:23:flags=area';

/** Lowest and highest brightness in a picture of the page: equal when nothing is drawn on it. */
function brightness(file) {
  const r = spawnSync('ffmpeg', ['-v', 'error', '-i', file, '-vf', 'signalstats,metadata=print:file=-', '-f', 'null', '-'], { encoding: 'utf8' });
  const get = (key) => Number(new RegExp(`lavfi\\.signalstats\\.${key}=([\\d.]+)`).exec(r.stdout)?.[1]);
  return { min: get('YMIN'), max: get('YMAX') };
}

/**
 * Which frame of the clip a saved picture is: decodes the clip's frames around `position` and compares them all.
 * Returns the best match, the runner-up, how a frame a second later compares, and how the colours of the best compare.
 */
function whichFrame(clip, picture, position, label) {
  const first = Math.max(0, Math.round(position * FPS) - 4);
  const dir = path.join(work, label);
  mkdirSync(dir, { recursive: true });
  // half a frame early, so rounding can never skip the first frame wanted
  const decode = (from, count) =>
    spawnSync('ffmpeg', ['-v', 'error', '-y', '-ss', String((from - 0.5) / FPS), '-i', clip, '-frames:v', String(count), '-fps_mode', 'passthrough', path.join(dir, `${from}-%02d.png`)], { encoding: 'utf8' });
  const r = decode(first, 9);
  assert.equal(r.status, 0, r.stderr);
  const frameFile = (from, i) => path.join(dir, `${from}-0${i}.png`);
  const scores = [];
  for (let i = 1; i <= 9; i++) scores.push({ frame: first + i - 1, brightness: psnr(picture, frameFile(first, i), BRIGHTNESS) });
  scores.sort((a, b) => b.brightness - a.brightness);
  const [best, runnerUp] = scores;
  const later = Math.round(position * FPS) + FPS;
  const r2 = decode(later, 1);
  assert.equal(r2.status, 0, r2.stderr);
  const bestFile = frameFile(first, best.frame - first + 1);
  return {
    best,
    runnerUp,
    bestTime: best.frame / FPS,
    aSecondLater: psnr(picture, frameFile(later, 1), BRIGHTNESS),
    colours: psnr(picture, bestFile, COLOURS),
  };
}

/** What the match says, for the log and for a failure message. */
const describeMatch = (m, position) =>
  `frame ${m.best.frame} of the clip (${m.bestTime.toFixed(3)} s), the film stopped at ${position.toFixed(3)} s: brightness ${m.best.brightness.toFixed(1)} dB ` +
  `(next best frame ${m.runnerUp.brightness.toFixed(1)} dB, a second later ${m.aSecondLater.toFixed(1)} dB), colours ${m.colours.toFixed(1)} dB`;

/**
 * The picture is the frame libmpv had on show. In this mode (no video window) the engine's clock reads the frame that was
 * shown, and libmpv's own "current frame" can already be the next one; a window shows them as one. So: the frame at the
 * reported time or the one after it, never anything further off.
 */
function assertIsTheFrame(m, position, what) {
  const offset = (m.bestTime - position) * FPS; // in frames
  assert.ok(offset > -0.6 && offset < 1.6, `${what}: not the frame the film stopped on (${describeMatch(m, position)})`);
  assert.ok(m.best.brightness >= 38, `${what}: not that frame of the clip (${describeMatch(m, position)})`);
  assert.ok(m.best.brightness > m.runnerUp.brightness + 8, `${what}: not clearly one frame (${describeMatch(m, position)})`);
  assert.ok(m.colours >= 30, `${what}: the colours are not the film's (${describeMatch(m, position)})`);
}

// ---------------------------------------------------------------------------------------------------
// the tests
// ---------------------------------------------------------------------------------------------------

describe('the screenshot of the film', () => {
  it('hides the controls, pauses on that frame, saves exactly that picture where it was chosen, and plays on', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 2.2, { label: 'the film to get going' });
      await showControls(page);
      assert.deepEqual(await controlsState(page), { visibility: 'visible', opacity: 1 }, 'the controls are showing before the key');

      await page.keyboard.press(CHORD);
      const dialog = await opened(page);

      // the page: nothing but the film
      assert.equal(dialog.capturing, true);
      assert.deepEqual(dialog.shown, [], 'no overlay of the interface is showing while the Save dialog is open');
      assert.equal(dialog.cursor, 'none', 'the pointer is out of the way');
      assert.equal(await page.locator('.toast').count(), 0, 'no notification is lying over the picture');
      // what the dialog was asked to offer
      assert.equal(dialog.options.title, 'Save Screenshot');
      assert.equal(dialog.options.format, 'png');
      assert.equal(dialog.options.directory, '', 'no folder remembered yet');
      assert.match(dialog.options.fileName, /^Quiet Company - S01E01 - \d\d-\d\d-\d\d\.png$/);

      // the film: stopped on one frame, and staying there while the dialog is open
      const frozen = await snapshot();
      assert.equal(frozen.state, 'paused');
      await sleep(900);
      assert.equal((await snapshot()).position, frozen.position, 'the film does not move while the dialog is open');

      // the keyboard is nobody's while a picture is being taken (Space would start the film again)
      await page.keyboard.press('Space');
      await page.keyboard.press('ArrowRight');
      await page.keyboard.press('m');
      await sleep(400);
      const still = await snapshot();
      assert.equal(still.state, 'paused');
      assert.equal(still.position, frozen.position);
      assert.equal(still.muted, frozen.muted);

      // the page itself, as a person would see it over the frame: one flat colour, nothing drawn on it
      const flat = path.join(work, 'page-while-capturing.png');
      await page.screenshot({ path: flat });
      const range = brightness(flat);
      assert.ok(range.max - range.min <= 2, `the page is flat while a picture is being taken (brightness ${range.min}..${range.max})`);

      // choose a place: the picture is saved there, the film goes on, the interface comes back
      const file = path.join(out, 'chosen-by-the-person.png');
      await answer(page, file);
      await settle('playing');
      await waitFor(() => existsSync(file), { label: 'the picture to be saved' });
      await page.locator('.toast', { hasText: 'Screenshot saved' }).waitFor();
      assert.equal(await capturingNow(page), false, 'the interface is back');
      await showControls(page);
      assert.equal((await controlsState(page)).visibility, 'visible');
      const moved = await waitFor(async () => (await snapshot()).position > frozen.position + 0.5 && (await snapshot()), { label: 'the film to go on from where it stopped' });
      assert.ok(moved.position < frozen.position + 4, `it went on from the frame (${frozen.position} → ${moved.position}), not from somewhere else`);

      // the file: the film's own picture at the film's own size, and not a pixel of the interface
      assert.deepEqual(pngSize(file), { width: 320, height: 180 });
      assert.ok(statSync(file).size > 3000, 'a real picture');
      const match = whichFrame(episodes[0].filePath, file, frozen.position, 'first');
      console.log(`      ${describeMatch(match, frozen.position)}`);
      assertIsTheFrame(match, frozen.position, 'the saved picture');

      // the engine kept the folder, and left nothing of its own behind
      assert.equal((await settings()).screenshot.lastDirectory, out);
      assert.deepEqual(pictures(), ['chosen-by-the-person.png']);
      const captures = path.join(stack.demo, 'data', 'cache', 'captures');
      await waitFor(() => !existsSync(captures) || readdirSync(captures).length === 0, { label: 'the temporary frame to be gone' });

      // the note about the first picture goes first, or it would be mistaken for one about the second
      await page.getByRole('button', { name: 'Dismiss notification' }).click();
      await waitFor(async () => (await page.locator('.toast').count()) === 0, { label: 'the first note to go' });

      // the next time the dialog opens where the last picture went; cancelling it keeps nothing and plays on
      await page.keyboard.press(CHORD);
      const second = await opened(page, 2);
      assert.equal(second.options.directory, out, 'the dialog opens in the folder used last');
      assert.match(second.options.fileName, /^Quiet Company - S01E01 - \d\d-\d\d-\d\d\.png$/);
      assert.equal((await snapshot()).state, 'paused');
      await answer(page, null);
      await settle('playing');
      await waitFor(async () => !(await capturingNow(page)), { label: 'the interface to come back after cancelling' });
      await sleep(500);
      assert.deepEqual(pictures(), ['chosen-by-the-person.png'], 'cancelling saved nothing');
      assert.equal(await page.locator('.toast', { hasText: 'Screenshot saved' }).count(), 0, 'and said nothing was saved');
      assert.equal(await page.locator('.toast--error').count(), 0, 'cancelling is not an error');
      await waitFor(() => !existsSync(captures) || readdirSync(captures).length === 0, { label: 'the cancelled frame to be gone' });
    }));

  it('hides the controls in the same breath as the key press, before the engine is asked, and works with the Arabic layout too', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
      await showControls(page);
      // the key as an Arabic keyboard makes it: same key on the board (KeyS), the letter س, the same Ctrl+Shift
      const instantly = await page.evaluate((overlays) => {
        const e = new KeyboardEvent('keydown', { code: 'KeyS', key: 'س', ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true });
        window.dispatchEvent(e);
        // still inside the key press's own task: nothing has been awaited, no request has been answered
        return {
          prevented: e.defaultPrevented,
          capturing: document.documentElement.classList.contains('is-capturing'),
          shown: [...document.querySelectorAll(overlays)].filter((el) => getComputedStyle(el).visibility !== 'hidden').map((el) => el.className),
          bottom: getComputedStyle(document.querySelector('.player__bottom')).visibility,
          top: getComputedStyle(document.querySelector('.player__top')).visibility,
        };
      }, OVERLAYS);
      assert.equal(instantly.prevented, true);
      assert.equal(instantly.capturing, true);
      assert.deepEqual(instantly.shown, [], 'every overlay is already hidden when the key press returns');
      assert.equal(instantly.bottom, 'hidden');
      assert.equal(instantly.top, 'hidden');
      // and the same key did take the picture
      const dialog = await opened(page);
      assert.equal((await snapshot()).state, 'paused');
      await answer(page, path.join(out, 'arabic-layout.png'));
      await settle('playing');
      await waitFor(() => existsSync(path.join(out, 'arabic-layout.png')), { label: 'the picture to be saved' });
      assert.equal(dialog.shown.length, 0);
    }));

  it('leaves a film that was paused paused, and saves the frame it was paused on', () =>
    withPage(async (page) => {
      await watch(page, episodes[1] ?? episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 3, { label: 'the film to get going' });
      await page.keyboard.press('Space');
      await settle('paused');
      const paused = await snapshot();
      await page.keyboard.press(CHORD);
      const dialog = await opened(page);
      assert.equal(dialog.capturing, true);
      assert.deepEqual(dialog.shown, []);
      assert.equal((await snapshot()).position, paused.position, 'the same frame');
      const file = path.join(out, 'was-paused.png');
      await answer(page, file);
      await waitFor(() => existsSync(file), { label: 'the picture to be saved' });
      await waitFor(async () => !(await capturingNow(page)), { label: 'the interface to come back' });
      await sleep(900);
      const after = await snapshot();
      assert.equal(after.state, 'paused', 'a film that was paused is not started by a screenshot');
      assert.equal(after.position, paused.position);
      // its controls are back (a paused film keeps them)
      assert.equal((await controlsState(page)).visibility, 'visible');
      const match = whichFrame((episodes[1] ?? episodes[0]).filePath, file, paused.position, 'paused');
      console.log(`      ${describeMatch(match, paused.position)}`);
      assertIsTheFrame(match, paused.position, 'the picture of the paused film');
    }));

  it('says what went wrong when the picture cannot be saved there, and the film plays on anyway', () =>
    withPage(
      async (page) => {
        await watch(page, episodes[0]);
        await standInDialog(page);
        await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
        const before = pictures();
        await page.keyboard.press(CHORD);
        await opened(page);
        await answer(page, path.join(out, 'no-such-folder', 'x.png'));
        await settle('playing');
        const note = page.locator('.toast--error', { hasText: 'could not be saved' });
        await note.waitFor();
        assert.match(await note.innerText(), /folder .* does not exist/i);
        assert.equal(await capturingNow(page), false);
        assert.deepEqual(pictures(), before, 'nothing was written');
        assert.equal(existsSync(path.join(out, 'no-such-folder')), false, 'and no folder was made behind the person\'s back');
      },
      { failedRequests: true },
    ));

  it('plays on, and says so, when the Save dialog itself cannot open', () =>
    withPage(
      async (page) => {
        await watch(page, episodes[0]);
        await standInDialog(page, 'throw');
        await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
        await page.keyboard.press(CHORD);
        await opened(page);
        await settle('playing');
        await page.locator('.toast--error', { hasText: 'Save dialog could not open' }).waitFor();
        assert.equal(await capturingNow(page), false);
        const captures = path.join(stack.demo, 'data', 'cache', 'captures');
        await waitFor(() => !existsSync(captures) || readdirSync(captures).length === 0, { label: 'the unused frame to be thrown away' });
      },
      { failedRequests: true },
    ));

  it('takes a JPEG when that is chosen in Settings, and never saves one under a PNG name', () =>
    withPage(async (page) => {
      await page.goto(`${stack.base}/#/settings/playback`);
      await page.getByRole('heading', { name: 'Screenshots' }).waitFor();
      await page.getByLabel('Picture format').selectOption('jpg');
      await waitFor(async () => (await settings()).screenshot.format === 'jpg', { label: 'the choice to reach the engine' });

      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
      await page.keyboard.press(CHORD);
      const dialog = await opened(page);
      assert.equal(dialog.options.format, 'jpg');
      assert.match(dialog.options.fileName, /\.jpg$/);
      // the dialog lets a person type any name: a JPEG is still saved as one
      await answer(page, path.join(out, 'typed-as-png.png'));
      await settle('playing');
      await waitFor(() => existsSync(path.join(out, 'typed-as-png.png.jpg')), { label: 'the picture to be saved under a JPEG name' });
      assert.equal(existsSync(path.join(out, 'typed-as-png.png')), false);
      assert.ok(isJpeg(path.join(out, 'typed-as-png.png.jpg')), 'and it is a JPEG');
    }));

  it('works the same in full screen, and leaves the window in full screen', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
      await page.keyboard.press('f');
      await waitFor(() => page.evaluate(() => Boolean(document.fullscreenElement)), { label: 'full screen' });
      await showControls(page);
      await page.keyboard.press(CHORD);
      const dialog = await opened(page);
      assert.equal(dialog.fullscreen, true);
      assert.equal(dialog.capturing, true);
      assert.deepEqual(dialog.shown, []);
      assert.equal((await snapshot()).state, 'paused');
      const file = path.join(out, 'fullscreen.png');
      await answer(page, file);
      await settle('playing');
      await waitFor(() => existsSync(file), { label: 'the picture to be saved' });
      assert.deepEqual(pngSize(file), { width: 320, height: 180 }, 'the film\'s own size, not the size of the screen');
      assert.equal(await page.evaluate(() => Boolean(document.fullscreenElement)), true, 'still full screen');
      assert.equal(await capturingNow(page), false);
      await page.keyboard.press('f');
      await waitFor(() => page.evaluate(() => !document.fullscreenElement), { label: 'windowed again' });
    }));

  it('is left alone by the player\'s own keys, and leaves the player\'s keys alone', () =>
    withPage(async (page) => {
      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 1, { label: 'the film to get going' });
      // none of these may take a picture: the bare keys of the player, the letter itself, and the same
      // chord with the wrong modifiers (the browser and the window use those)
      for (const key of ['s', 'Shift+S', 'm', 'c', '[', ']', 'Space', 'Space', 'Control+S', 'Alt+S', 'Control+Alt+S', 'Alt+Shift+S', 'Shift+F']) {
        await page.keyboard.press(key);
        await sleep(60);
      }
      await sleep(500);
      assert.deepEqual(await dialogs(page), [], 'no picture was asked for');
      assert.equal(await capturingNow(page), false);
      // and the chord changed nothing else about the film
      await page.keyboard.press('m'); // undo the mute above
      await page.keyboard.press('[');
      await page.keyboard.press(']');
      const before = await snapshot();
      // the notes of the keys pressed above ("Muted", "Speed 1.25×") have to fade before one the chord might raise can be told apart
      await waitFor(async () => (await page.locator('.osd').count()) === 0, { timeout: 8000, label: 'the notes of the keys pressed so far to fade' });
      await page.keyboard.press(CHORD);
      const dialog = await opened(page);
      assert.equal(dialog.capturing, true);
      const during = await snapshot();
      assert.equal(during.muted, before.muted, 'not muted by it');
      assert.equal(during.speed, before.speed, 'not sped up by it');
      assert.equal(during.volume, before.volume, 'not turned up by it');
      assert.deepEqual(during.subtitleTracks, before.subtitleTracks, 'subtitles unchanged by it');
      await sleep(300);
      assert.equal(await page.locator('.osd').count(), 0, 'and no note of the player\'s own came up');
      await answer(page, null);
      await settle('playing');
    }));

  it('does nothing on any other screen, nor when nothing is playing', () =>
    withPage(async (page) => {
      await page.goto(`${stack.base}/#/`);
      await page.locator('main, #root').first().waitFor();
      await standInDialog(page).catch(() => undefined); // the player's markup is absent: the stand-in only records
      await page.evaluate(() => {
        window.__dialogs = [];
        window.__NOIR_SAVE_DIALOG__ = (options) => {
          window.__dialogs.push({ options });
          return Promise.resolve(null);
        };
      });
      await page.keyboard.press(CHORD);
      await sleep(700);
      assert.deepEqual(await page.evaluate(() => window.__dialogs), []);
      assert.equal(await capturingNow(page), false);
      assert.equal((await snapshot()).state, 'idle');
    }));
});

describe('the shortcut in Settings', () => {
  const open = async (page) => {
    await page.goto(`${stack.base}/#/settings/playback`);
    await page.getByRole('heading', { name: 'Screenshots' }).waitFor();
  };
  const current = (page) => page.getByTestId('shortcut-current').locator('kbd').allInnerTexts();
  const note = (page) => page.getByTestId('shortcut-note').innerText();

  it('shows the shortcut in use, and Reset only when it is not the default', () =>
    withPage(async (page) => {
      await open(page);
      assert.deepEqual(await current(page), ['Ctrl', 'Shift', 'S']);
      assert.equal(await page.getByTestId('shortcut-reset').count(), 0, 'nothing to reset');
      await page.getByRole('heading', { name: 'Screenshots' }).scrollIntoViewIfNeeded();
      await page.screenshot({ path: path.join(process.env.SHOT_DIR ?? work, 'settings-screenshots.png') });
      // listening
      await page.getByTestId('shortcut-change').click();
      await page.screenshot({ path: path.join(process.env.SHOT_DIR ?? work, 'settings-screenshots-listening.png') });
      await page.keyboard.press('Escape');
    }));

  it('tells at once why a combination cannot be used, and keeps listening', () =>
    withPage(async (page) => {
      await open(page);
      await page.getByTestId('shortcut-change').click();
      assert.match(await note(page), /Press Ctrl or Alt together with a key/);
      await page.keyboard.press('KeyK'.replace('Key', '')); // a bare letter
      assert.match(await note(page), /Hold Ctrl or Alt as well/);
      await page.keyboard.press('Control+W');
      assert.match(await note(page), /already uses that combination/);
      await page.keyboard.press('Control+C');
      assert.match(await note(page), /already uses that combination/);
      await page.keyboard.press('Meta+K');
      assert.match(await note(page), /Windows key cannot be used/);
      await page.keyboard.press('Shift+K');
      assert.match(await note(page), /Hold Ctrl or Alt as well/);
      // none of that was kept
      assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Shift+S');
      assert.equal(await page.getByTestId('shortcut-change').getAttribute('data-listening'), 'true', 'still listening');
      // Escape stops listening and keeps what there was
      await page.keyboard.press('Escape');
      await page.getByTestId('shortcut-current').waitFor();
      assert.deepEqual(await current(page), ['Ctrl', 'Shift', 'S']);
      assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Shift+S');
      // and the page did not hear the keys meant for the recorder (Ctrl+W would close the window, Escape leaves Settings)
      assert.match(page.url(), /#\/settings\/playback/);
    }));

  it('takes the first combination that can be used, and the player obeys it from then on (and not the old one)', () =>
    withPage(async (page) => {
      await open(page);
      await page.getByTestId('shortcut-change').click();
      await page.keyboard.down('Control');
      await page.keyboard.down('Alt');
      assert.match(await page.getByTestId('shortcut-change').innerText(), /Ctrl \+ Alt \+ …/, 'it shows what is held so far');
      await page.keyboard.press('KeyK');
      await page.keyboard.up('Alt');
      await page.keyboard.up('Control');
      await waitFor(async () => (await settings()).screenshot.shortcut === 'Ctrl+Alt+K', { label: 'the new shortcut to reach the engine' });
      assert.deepEqual(await current(page), ['Ctrl', 'Alt', 'K']);
      assert.match(await note(page), /Saved: Ctrl \+ Alt \+ K/);
      assert.equal(await page.getByTestId('shortcut-reset').count(), 1, 'Reset is offered now');

      await watch(page, episodes[0]);
      await standInDialog(page);
      await waitFor(async () => (await snapshot()).position > 1.5, { label: 'the film to get going' });
      await page.keyboard.press(CHORD);
      await sleep(900);
      assert.deepEqual(await dialogs(page), [], 'the old shortcut does nothing now');
      assert.equal((await snapshot()).state, 'playing');
      // the list of shortcuts says what it is now
      await page.keyboard.press('?');
      const row = page.getByRole('dialog').locator('li, tr, .shortcut-row, div', { hasText: 'Take a screenshot of the film' }).last();
      await row.waitFor();
      assert.match(await row.innerText(), /Ctrl\s*Alt\s*K/i);
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached' });

      await page.keyboard.press('Control+Alt+K');
      await opened(page);
      assert.equal((await snapshot()).state, 'paused');
      await answer(page, null);
      await settle('playing');
    }));

  it('puts the default back with Reset', () =>
    withPage(async (page) => {
      await stack.api('settings_update', { patch: { screenshot: { shortcut: 'Alt+F9' } } });
      await open(page);
      assert.deepEqual(await current(page), ['Alt', 'F9']);
      await page.getByTestId('shortcut-reset').click();
      await waitFor(async () => (await settings()).screenshot.shortcut === 'Ctrl+Shift+S', { label: 'the default to come back' });
      assert.deepEqual(await current(page), ['Ctrl', 'Shift', 'S']);
      assert.equal(await page.getByTestId('shortcut-reset').count(), 0);
    }));

  it('the engine never keeps a shortcut it cannot honour, whatever the page sends: it goes back to the default', async () => {
    for (const bad of ['S', 'Shift+S', 'Ctrl+W', 'Meta+S', 'Ctrl+', '', 'Ctrl+Shift+Shift+S', 'Ctrl+Nonsense', 'Alt+F4', 'Ctrl+Alt+Delete']) {
      await stack.api('settings_update', { patch: { screenshot: { shortcut: 'Ctrl+Alt+K' } } });
      assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Alt+K');
      await stack.api('settings_update', { patch: { screenshot: { shortcut: bad } } });
      assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Shift+S', `"${bad}" is not kept`);
    }
    // the same one spelled loosely is kept, in the one spelling
    await stack.api('settings_update', { patch: { screenshot: { shortcut: ' shift + control + k ' } } });
    assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Shift+K');
    await stack.api('settings_update', { patch: { screenshot: { shortcut: 'Ctrl+Shift+S' } } });
    assert.equal((await settings()).screenshot.shortcut, 'Ctrl+Shift+S');
  });
});
