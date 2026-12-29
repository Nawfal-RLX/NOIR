// The picture of the Windows player, end to end, in a real browser engine.
//
//   libmpv (real) -> NOIR's render thread -> the loopback picture server (real) -> fetch in Chromium
//   -> the page's painter (WebGL or a 2D canvas) -> the canvas -> its pixels, read back here.
//
// Run with `npm run test:stream`. With `NOIR_STREAM_PROBE` (a wrapper and a Windows `stream_probe.exe`)
// and `NOIR_STREAM_LIBMPV` (the Windows `libmpv-2.dll`) the same tests run against the Windows build
// of the engine under Wine: see `scripts/windows/stream-test.sh`.
import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import path from 'node:path';
import {
  baseCsp,
  bundle,
  CLIPS,
  hdClip,
  launchBrowser,
  pageServer,
  perSecond,
  serverStats,
  sleep,
  startProbe,
  windowsCsp,
} from './harness.mjs';

const BARS = path.join(CLIPS, 'bars.mp4');

// seven bars of the SMPTE test card, left to right: which of (red, green, blue) are strong
const BAR_COLOURS = [
  [true, true, true], // grey
  [true, true, false], // yellow
  [false, true, true], // cyan
  [false, true, false], // green
  [true, false, true], // magenta
  [true, false, false], // red
  [false, false, true], // blue
];
const barPoints = BAR_COLOURS.map((_, i) => [(i + 0.5) / 7, 0.3]);
const looksLike = (rgb, strong) => rgb.slice(0, 3).every((v, i) => (strong[i] ? v > 110 : v < 70));

let browser;
let server;

before(async () => {
  const script = await bundle();
  browser = await launchBrowser();
  server = await pageServer({ script, csp: windowsCsp(), cspBase: baseCsp() });
});

after(async () => {
  await browser?.close();
  await server?.close();
});

/** Opens the test page as `host`, under the Windows build's policy (`windows`) or the other builds' (`base`). */
async function open(policy, host = 'tauri.localhost') {
  const page = await browser.newPage();
  const port = server.port;
  await page.goto(`http://${host}${port === 80 ? '' : `:${port}`}${policy === 'base' ? '/base' : '/'}`);
  await page.waitForFunction(() => typeof window.begin === 'function');
  return page;
}

const lastState = (page) => page.evaluate(() => (window.__stream ? window.__stream.state : null));
async function until(page, predicate, { timeout = 20_000, label }) {
  const end = Date.now() + timeout;
  let state = null;
  while (Date.now() < end) {
    state = await lastState(page);
    if (state && predicate(state)) return state;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}; last state: ${JSON.stringify(state)}`);
}

describe('the film reaches the canvas', () => {
  for (const prefer of ['webgl', '2d']) {
    it(`paints the real picture in the right colours and orientation (${prefer})`, async () => {
      const probe = await startProbe(BARS);
      const page = await open('windows');
      try {
        const kind = await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer, width: 640, height: 360 }]);
        if (prefer === 'webgl' && kind !== 'webgl') {
          console.log('  (note: this Chromium gave no WebGL; the 2D painter was used)');
        }
        const state = await until(page, (s) => s.phase === 'live' && s.pictures >= 12, { label: 'a live picture' });
        assert.equal(state.error, null);
        assert.deepEqual([state.width, state.height], [640, 360]);
        const { width, height, points } = await page.evaluate((pts) => window.sample(pts), barPoints);
        assert.deepEqual([width, height], [640, 360]);
        points.forEach((rgb, i) => {
          assert.ok(looksLike(rgb, BAR_COLOURS[i]), `bar ${i} is rgb(${rgb.slice(0, 3)}), expected strong ${BAR_COLOURS[i]}: wrong colours or orientation`);
          assert.equal(rgb[3], 255, 'the canvas is opaque (the unused fourth byte must not show)');
        });
        // the top of the picture is the test card, the bottom is the black/blue strip: not upside down
        const top = (await page.evaluate(() => window.sample([[0.5, 0.05]]))).points[0];
        const bottom = (await page.evaluate(() => window.sample([[0.05, 0.95]]))).points[0];
        assert.ok(top[0] > 110 || top[1] > 110, 'the top of the picture is a bright bar');
        assert.ok(bottom[0] < 70 && bottom[1] < 70, 'the bottom left of the card is dark');
        assert.ok((await page.evaluate(() => window.colours())) > 8, 'many colours: not a black rectangle');
      } finally {
        await page.evaluate(() => window.stop()).catch(() => undefined);
        await page.close();
        await probe.stop();
      }
    });
  }

  it('keeps delivering pictures while the film plays', async () => {
    const probe = await startProbe(BARS);
    const page = await open('windows');
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer: 'webgl', width: 640, height: 360 }]);
      const first = await until(page, (s) => s.phase === 'live' && s.pictures >= 3, { label: 'the first pictures' });
      const before = await serverStats(probe.address);
      const t0 = Date.now();
      await sleep(4000);
      const later = await lastState(page);
      const seconds = (Date.now() - t0) / 1000;
      const after = await serverStats(probe.address);
      const rate = (later.pictures - first.pictures) / seconds;
      console.log(`  640x360 into the canvas: ${rate.toFixed(1)} pictures/s (the clip is 24 fps)`);
      console.log(`    ${perSecond(before, after, seconds)}`);
      assert.ok(rate > 12, `only ${rate.toFixed(1)} pictures a second reached the canvas`);
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });

  it('draws a different size when the page asks for one, and the colours stay right', async () => {
    const probe = await startProbe(BARS);
    const page = await open('windows');
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer: 'webgl', width: 640, height: 360 }]);
      await until(page, (s) => s.phase === 'live' && s.pictures >= 3, { label: 'the first pictures' });
      await page.evaluate(() => window.__stream.resize(960, 540));
      await until(page, (s) => s.width === 960 && s.height === 540, { label: 'a 960x540 picture' });
      const big = await page.evaluate((pts) => window.sample(pts), barPoints);
      assert.deepEqual([big.width, big.height], [960, 540]);
      big.points.forEach((rgb, i) => assert.ok(looksLike(rgb, BAR_COLOURS[i]), `bar ${i} after resize: rgb(${rgb.slice(0, 3)})`));
      await page.evaluate(() => window.__stream.resize(400, 225));
      await until(page, (s) => s.width === 400 && s.height === 225, { label: 'a 400x225 picture' });
      const small = await page.evaluate((pts) => window.sample(pts), barPoints);
      small.points.forEach((rgb, i) => assert.ok(looksLike(rgb, BAR_COLOURS[i]), `bar ${i} at 400x225: rgb(${rgb.slice(0, 3)})`));
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });
});

describe('the rules the page is held to', () => {
  it("the Windows build's policy lets the page reach the picture server", async () => {
    assert.match(windowsCsp(), /connect-src [^;]*http:\/\/127\.0\.0\.1:\*/);
    assert.doesNotMatch(baseCsp(), /127\.0\.0\.1/, 'the loopback is allowed only where the picture is drawn by the page');
  });

  it("without that allowance the browser blocks the request, and the page says the server cannot be reached", async () => {
    const probe = await startProbe(BARS, { seconds: 30 });
    const page = await open('base');
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer: '2d', width: 640, height: 360 }]);
      const state = await until(page, (s) => s.phase === 'failed', { label: 'a failure', timeout: 15_000 });
      assert.match(state.error, /could not be reached|blocked/);
      assert.equal(state.pictures, 0);
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });

  it('refuses a page from another origin: it never gets a picture', async () => {
    const probe = await startProbe(BARS, { seconds: 30 });
    const page = await open('windows', 'evil.test');
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer: '2d', width: 640, height: 360 }]);
      const state = await until(page, (s) => s.phase === 'failed', { label: 'a refusal', timeout: 15_000 });
      assert.equal(state.pictures, 0);
      assert.match(state.error, /could not be reached|blocked|403/);
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });

  it('refuses a request that does not carry the secret', async () => {
    const probe = await startProbe(BARS, { seconds: 30 });
    const page = await open('windows');
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [{ ...probe.address, token: 'f'.repeat(probe.address.token.length) }, { prefer: '2d', width: 640, height: 360 }]);
      const state = await until(page, (s) => s.phase === 'failed', { label: 'a refusal', timeout: 15_000 });
      assert.match(state.error, /answered 403|answered 401/);
      assert.equal(state.pictures, 0);
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });
});

describe('what it costs at 1080p', () => {
  it('moves full-size pictures from libmpv to the canvas, and asks for smaller ones when the page cannot keep up (a measurement of this machine, not of a PC)', async (t) => {
    const clip = hdClip(25);
    if (!clip) return t.skip('ffmpeg is not available to make a 1080p clip');
    const probe = await startProbe(clip, { env: { NOIR_STREAM_MAX_PIXELS: String(1920 * 1080) } });
    const page = await open('windows');
    const windows = [];
    try {
      await page.evaluate(([a, o]) => window.begin(a, o), [probe.address, { prefer: 'webgl', width: 1920, height: 1080 }]);
      const first = await until(page, (s) => s.phase === 'live' && s.pictures >= 3, { label: 'the first 1080p pictures' });
      assert.deepEqual([first.width, first.height], [1920, 1080]);
      // three stretches of 6 seconds: what the page took, at what size
      for (let i = 0; i < 3; i += 1) {
        const before = await lastState(page);
        const statsBefore = await serverStats(probe.address);
        const t0 = Date.now();
        await sleep(6000);
        const after = await lastState(page);
        const seconds = (Date.now() - t0) / 1000;
        const statsAfter = await serverStats(probe.address);
        const rate = (after.pictures - before.pictures) / seconds;
        windows.push({ rate, scale: after.scale, size: `${after.width}x${after.height}` });
        console.log(`  stretch ${i + 1}: ${rate.toFixed(1)} pictures/s at ${after.width}x${after.height} (scale ${after.scale}, renderer ${after.renderer}; the clip is 30 fps)`);
        console.log(`    ${perSecond(statsBefore, statsAfter, seconds)}`);
      }
      assert.ok(windows.at(-1).rate > 4, `only ${windows.at(-1).rate.toFixed(1)} pictures a second at the end`);
      assert.ok((await page.evaluate(() => window.colours())) > 8, 'the picture is not a black rectangle at any size');
      const last = await lastState(page);
      // either the page kept up at full size, or it asked for smaller pictures and so took more of them
      if (windows[0].scale === 1 && last.scale < 1) {
        assert.ok(windows.at(-1).rate >= windows[0].rate, 'smaller pictures should not be slower than full-size ones');
      }
    } finally {
      await page.evaluate(() => window.stop()).catch(() => undefined);
      await page.close();
      await probe.stop();
    }
  });
});
