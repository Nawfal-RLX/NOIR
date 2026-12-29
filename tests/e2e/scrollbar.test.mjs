// A scrollbar that takes room from the page must not make the poster grid shake.
//
// On Windows (WebView2) the page's scrollbar takes its width out of the page. The grid of posters sizes its cards
// from that width, and the height of the cards decides whether there is a scrollbar at all, so a page about as tall as
// the window used to flip between "scrollbar, narrower cards" and "no scrollbar, wider cards" on every frame (what
// shook the lists of a Windows laptop in full screen; see docs/WINDOWS.md). The page now reserves the scrollbar's room
// all the time on Windows, and only there.
//
// Chromium is the engine of WebView2. Its scrollbars take room only when `--hide-scrollbars` is left out, and the page
// decides it is on Windows from the browser's user agent, so a context that says it is WebView2 stands in for it.
// Linux (WebKitGTK, overlay scrollbars) is the control: the same sweep on its rules must still find the flip, which
// is what shows the sweep can see it at all.
import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { chromium } from 'playwright';
import { setUpLibrary, startStack } from './harness.mjs';
import { openRoute, unstableHeights, USER_AGENTS } from './scrollbarSweep.mjs';

let stack;
let browser;

before(async () => {
  stack = await startStack({ port: 5198, mockPort: 4198 });
  browser = await chromium.launch({ ignoreDefaultArgs: ['--hide-scrollbars'] });
  await setUpLibrary(stack);
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Opens `route` as `platform` at this size and sweeps the window heights around the page's own height. */
async function sweep(platform, { dpr, width, route, span }) {
  const context = await browser.newContext({
    viewport: { width, height: 900 },
    deviceScaleFactor: dpr,
    userAgent: USER_AGENTS[platform],
  });
  try {
    const page = await context.newPage();
    const info = await openRoute(page, stack.base, route, width);
    assert.ok(info.natural > 0, `${route} shows a grid of posters`);
    assert.ok(info.bar > 0, 'the scrollbar takes room in this browser (otherwise this test proves nothing)');
    const unstable = await unstableHeights(page, { width, natural: info.natural, span });
    return { info, unstable };
  } finally {
    await context.close();
  }
}

// the sizes of a 1920x1080 screen at 100 %, 125 % and 150 % scaling, and a laptop at 133 %
const SIZES = [
  { dpr: 1.25, width: 1536, route: '/series' },
  { dpr: 1.25, width: 1536, route: '/library' },
  { dpr: 1.3333, width: 1427, route: '/anime' },
  { dpr: 1.3333, width: 1427, route: '/library' },
];

describe('Windows: the poster grid does not flip the scrollbar', () => {
  for (const size of SIZES) {
    it(`${size.route} at ${size.dpr}x (${size.width} px wide)`, async () => {
      const { info, unstable } = await sweep('windows', { ...size, span: 8 });
      assert.equal(info.platform, 'windows', 'the page knows it is on Windows');
      assert.equal(info.gutter, 'stable', 'the scrollbar\'s room is reserved');
      assert.deepEqual(unstable, [], `the scrollbar flips by itself at window heights ${unstable.map((u) => u.height).join(', ')}`);
    });
  }
});

describe('Linux keeps what it had', () => {
  it('reserves nothing: its scrollbars are overlays that take no room', async () => {
    const { info } = await sweep('linux', { dpr: 1.25, width: 1536, route: '/series', span: 0 });
    assert.equal(info.platform, 'linux');
    assert.equal(info.gutter, 'auto');
  });

  it('the control: without the rule the same sweep finds the flip (so the sweep sees it)', async () => {
    const { unstable } = await sweep('linux', { dpr: 1.25, width: 1536, route: '/series', span: 8 });
    assert.ok(unstable.length > 0, 'a page without the rule flips the scrollbar at some height near its own');
  });
});
