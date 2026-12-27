// Measuring a page for a scrollbar that keeps appearing and disappearing by itself.
//
// Used by `scrollbar.test.mjs` (the regression test) and `scripts/dev/scrollbar-loop.mjs` (the same check as a
// command, over more window sizes). See the second for the story: on Windows (WebView2) a scrollbar takes room
// from the page, a page of posters sizes its cards from that room, and a page about as tall as the window then
// flips between "scrollbar, narrow cards" and "no scrollbar, wide cards" every frame.
//
// To see it in Chromium the scrollbars must take room, which headless Chromium hides by default: launch the
// browser with `chromium.launch({ ignoreDefaultArgs: ['--hide-scrollbars'] })`.

/** What WebView2 (Windows) and WebKitGTK (Linux) say about themselves; the engine is this machine's Chromium either way. */
export const USER_AGENTS = {
  windows: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0',
  linux: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
};

/** Frames watched at every window height. */
export const FRAMES = 20;

/**
 * Opens a page (a route such as `/series`) in a window tall enough that nothing scrolls and reports what it found:
 * `natural` is the window height at which the page's content just fits (0 when the page has no poster grid),
 * `bar` the width a scrollbar takes, `platform` what the page decided it is running on, `gutter` the page
 * scroller's computed `scrollbar-gutter`.
 */
export async function openRoute(page, base, route, width) {
  await page.setViewportSize({ width, height: 2400 });
  await page.goto(`${base}/#${route}`);
  await page.waitForSelector('.shell__content');
  await page.waitForSelector('.vgrid__row', { timeout: 15_000 }).catch(() => null);
  await page.waitForTimeout(600);
  return page.evaluate(() => {
    const sc = document.querySelector('.shell__content');
    const host = document.querySelector('.vgrid');
    const probe = document.createElement('div');
    probe.style.cssText = 'position:absolute;visibility:hidden;width:100px;height:100px;overflow-y:scroll';
    document.body.append(probe);
    const bar = probe.offsetWidth - probe.clientWidth;
    probe.remove();
    const top = sc.getBoundingClientRect().top;
    const pad = host ? parseFloat(getComputedStyle(host.parentElement).paddingBottom) : 0;
    const bottom = host ? host.getBoundingClientRect().bottom - top + sc.scrollTop + pad : 0;
    return {
      bar,
      natural: host ? Math.round(top + bottom) : 0,
      rows: document.querySelectorAll('.vgrid__row').length,
      platform: document.documentElement.dataset.platform,
      gutter: getComputedStyle(sc).scrollbarGutter,
    };
  });
}

/**
 * Sets the window to every height from `natural - span` to `natural + span`, watches the page's scroller for
 * `FRAMES` frames at each and returns the heights where the scrollbar toggled by itself.
 */
export async function unstableHeights(page, { width, natural, span }) {
  const unstable = [];
  for (let h = natural - span; h <= natural + span; h++) {
    await page.setViewportSize({ width, height: h });
    const seen = await page.evaluate(async (n) => {
      const sc = document.querySelector('.shell__content');
      const out = [];
      for (let i = 0; i < n; i++) {
        await new Promise((r) => requestAnimationFrame(r));
        out.push([sc.scrollHeight > sc.clientHeight ? 1 : 0, sc.clientWidth]);
      }
      return out;
    }, FRAMES);
    const tail = seen.slice(4); // the first frames after a resize may still be settling
    let toggles = 0;
    for (let i = 1; i < tail.length; i++) if (tail[i][0] !== tail[i - 1][0]) toggles++;
    if (toggles >= 2) unstable.push({ height: h, toggles, widths: [...new Set(tail.map((t) => t[1]))] });
  }
  return unstable;
}
