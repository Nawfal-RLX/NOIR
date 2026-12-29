// The player page with a picture, the way the Windows application shows one: the real interface, the real
// engine and libmpv, the loopback picture server, and a real browser engine painting the canvas.
// (`--stream` makes the development engine hand its pictures to the page like the application does;
// every other test of this folder plays without a picture.)
//
// The pixels are read from screenshots of the page, so what is checked is what a person would see:
// the canvas, composed with the controls over it. Chromium is the engine WebView2 is built on; the
// application's own window on Windows is the one thing this does not cover.
import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { chromium } from 'playwright';
import { episodesOf, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

let stack;
let browser;
let scratch; // a blank page that counts colours in screenshots
let episodes;

const snapshot = () => stack.api('player_snapshot');
const settle = async (state) => waitFor(async () => (await snapshot())?.state === state, { label: `the player to be ${state}`, timeout: 15_000 });

before(async () => {
  stack = await startStack({ port: 5192, mockPort: 4192, args: ['--stream'] });
  await setUpLibrary(stack);
  browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  scratch = await (await browser.newContext()).newPage();
  ({ episodes } = await episodesOf(stack, 'Quiet Company'));
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Opens the player on an episode and waits until the engine is playing it. */
async function watch(page, episode) {
  await stack.api('player_stop').catch(() => undefined);
  await page.goto(`${stack.base}/#/watch/${episode.id}`);
  await page.locator('.player').waitFor();
  await settle('playing');
}

/** What the middle of the player shows, from a screenshot: how many different colours, and how much of it is not dark. */
async function lookAtThePicture(page) {
  const box = await page.locator('.player__picture').boundingBox();
  assert.ok(box && box.width > 100 && box.height > 100, 'the picture area has a size');
  const clip = { x: box.x + box.width * 0.2, y: box.y + box.height * 0.2, width: box.width * 0.6, height: box.height * 0.5 };
  const png = await page.screenshot({ clip });
  return scratch.evaluate(async (b64) => {
    const img = new Image();
    img.src = `data:image/png;base64,${b64}`;
    await img.decode();
    const canvas = document.createElement('canvas');
    canvas.width = img.width;
    canvas.height = img.height;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    ctx.drawImage(img, 0, 0);
    const { data } = ctx.getImageData(0, 0, canvas.width, canvas.height);
    const seen = new Set();
    let bright = 0;
    let total = 0;
    for (let i = 0; i < data.length; i += 4 * 5) {
      seen.add(((data[i] >> 3) << 10) | ((data[i + 1] >> 3) << 5) | (data[i + 2] >> 3));
      if (Math.max(data[i], data[i + 1], data[i + 2]) > 40) bright += 1;
      total += 1;
    }
    return { colours: seen.size, bright: bright / total };
  }, png.toString('base64'));
}

async function showsAFilm(page, what) {
  const look = await waitFor(
    async () => {
      const l = await lookAtThePicture(page);
      return l.colours > 12 && l.bright > 0.15 ? l : null;
    },
    { timeout: 20_000, interval: 400, label: what },
  );
  return look;
}

async function canvasKind(page) {
  return page.evaluate(() => {
    const c = document.querySelector('canvas.player__canvas');
    if (!c) return 'none';
    // a canvas answers only for the kind of context it was first given
    return c.getContext('webgl') ? 'webgl' : c.getContext('2d') ? '2d' : 'unknown';
  });
}

describe('the player page with a picture', () => {
  it('shows the film on a canvas under the controls, in colour, and not as a black rectangle', async () => {
    const page = await newPage(browser);
    try {
      await watch(page, episodes[0]);
      const status = await stack.api('player_status');
      assert.equal(status.surface, 'stream', 'the engine reports that the page draws the picture');
      assert.match(status.stream.url, /^http:\/\/127\.0\.0\.1:\d+$/, 'the picture server is on the loopback address');
      assert.ok(status.stream.token.length >= 32, 'and is opened by a secret');
      await page.locator('canvas.player__canvas').waitFor();
      const look = await showsAFilm(page, 'a picture in colour');
      console.log(`  the player shows ${look.colours} colours, ${(look.bright * 100).toFixed(0)}% of it bright`);
      // no "no video window" note: there is a picture
      assert.equal(await page.getByText('runs without a video window').count(), 0);
      assert.equal(await page.getByText('The picture is not reaching').count(), 0);
      assert.deepEqual(page.problems, [], 'no script errors');
    } finally {
      await stack.api('player_stop').catch(() => undefined);
      await page.context().close();
    }
  });

  it('keeps the controls working over the picture: pause keeps the last picture, play moves it again', async () => {
    const page = await newPage(browser);
    try {
      await watch(page, episodes[0]);
      await showsAFilm(page, 'the first picture');
      await page.keyboard.press('Space');
      await settle('paused');
      const paused = await showsAFilm(page, 'the picture while paused');
      assert.ok(paused.colours > 12);
      const at = (await snapshot()).position;
      await sleep(900);
      assert.ok(Math.abs((await snapshot()).position - at) < 0.25, 'the film is paused');
      await page.keyboard.press('Space');
      await settle('playing');
      await showsAFilm(page, 'the picture after resuming');
      await waitFor(async () => (await snapshot()).position > at + 0.8, { label: 'time moving again', timeout: 8000 });
    } finally {
      await stack.api('player_stop').catch(() => undefined);
      await page.context().close();
    }
  });

  it('follows the size of the window', async () => {
    const page = await newPage(browser, { width: 1280, height: 720 });
    try {
      await watch(page, episodes[0]);
      await showsAFilm(page, 'the first picture');
      const size = () => page.evaluate(() => {
        const c = document.querySelector('canvas.player__canvas');
        return c ? [c.width, c.height] : [0, 0];
      });
      await waitFor(async () => (await size())[0] === 1280, { label: 'a picture as wide as the window', timeout: 10_000 });
      await page.setViewportSize({ width: 900, height: 600 });
      await waitFor(async () => (await size())[0] === 900 && (await size())[1] === 600, { label: 'a picture of the new window size', timeout: 10_000 });
      await showsAFilm(page, 'the picture at the new size');
    } finally {
      await stack.api('player_stop').catch(() => undefined);
      await page.context().close();
    }
  });

  it('paints with a plain canvas when WebGL takes the picture and shows nothing, and says so in the log', async () => {
    const page = await newPage(browser);
    // WebGL that accepts everything and draws nothing: what a faulty driver can do
    await page.addInitScript(() => {
      WebGLRenderingContext.prototype.drawArrays = function () {};
    });
    try {
      await watch(page, episodes[0]);
      await waitFor(async () => (await canvasKind(page)) === '2d', { label: 'the page to switch to a 2D canvas', timeout: 20_000 });
      await showsAFilm(page, 'the picture painted with the 2D canvas');
      await waitFor(
        async () => (await stack.api('logs_tail', { lines: 300 })).some((l) => /the player page's picture had a problem/.test(l) && /nothing of it came out/.test(l)),
        { label: 'the log to say why', timeout: 15_000 },
      );
      assert.equal(await page.getByText('The picture is not reaching').count(), 0, 'the picture is there, so no notice');
    } finally {
      await stack.api('player_stop').catch(() => undefined);
      await page.context().close();
    }
  });

  it('says so, on the screen and in the log, when the picture cannot reach the page (instead of a silent black screen)', async () => {
    const page = await newPage(browser);
    await page.route(/127\.0\.0\.1:\d+\/frame\?/, (route) => route.abort());
    try {
      await watch(page, episodes[0]);
      await page.getByText('The picture is not reaching the player window').waitFor({ timeout: 20_000 });
      assert.equal((await snapshot()).state, 'playing', 'the sound and the film go on');
      await page.keyboard.press('Space'); // the controls still work
      await settle('paused');
      await waitFor(
        async () => (await stack.api('logs_tail', { lines: 300 })).some((l) => /the player page cannot get the picture/.test(l)),
        { label: 'the log to say that the page cannot get the picture', timeout: 15_000 },
      );
    } finally {
      await stack.api('player_stop').catch(() => undefined);
      await page.context().close();
    }
  });
});
