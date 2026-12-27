#!/usr/bin/env node
// Looks for a layout that never settles because the scrollbar keeps appearing and disappearing.
//
//   node scripts/dev/scrollbar-loop.mjs [--dpr 1,1.25,1.5] [--width 1536] [--span 40]
//                                       [--pages /series,/anime,/movies,/library] [--platform windows|linux] [--json out.json]
//
// The bug this was written for: on Windows (WebView2) a scrollbar takes room from the page. A page whose content is
// about as tall as the window, and whose height depends on its width (a grid of posters), then flips between "too
// tall, so there is a scrollbar, so the cards are narrower" and "short enough, so no scrollbar, so the cards are wider",
// frame after frame. Everything in the list seems to shake. Linux (WebKitGTK) draws overlay scrollbars that take no
// room, so it never shows there.
//
// To see it in Chromium the scrollbars must take room, which headless Chromium hides by default, so this script
// starts the browser without `--hide-scrollbars`. For every page, device pixel ratio and window height around the
// height of the content, it watches the page scroller for 20 frames and counts how often the scrollbar toggles.
// A page that has settled toggles never (or once, right after the window changed size).
//
// `--platform windows` makes the browser say it is WebView2 on Windows (a Windows user agent), so the page picks its
// own platform the way it does in the real application, and the rules written for Windows apply. Without it the
// browser is what it is here, Chromium on Linux, and those rules stay off: that run is the control.
//
// Exit code 0: no height shows a loop. Exit code 1: at least one does (the heights are listed).
import { writeFileSync } from 'node:fs';
import { parseArgs } from 'node:util';
import { chromium } from 'playwright';
import { setUpLibrary, startStack } from '../../tests/e2e/harness.mjs';
import { openRoute, unstableHeights, USER_AGENTS } from '../../tests/e2e/scrollbarSweep.mjs';

const { values: opt } = parseArgs({
  options: {
    dpr: { type: 'string', default: '1,1.25,1.5' },
    width: { type: 'string', default: '1536' },
    span: { type: 'string', default: '40' },
    pages: { type: 'string', default: '/series,/anime,/movies,/library' },
    platform: { type: 'string', default: '' },
    json: { type: 'string', default: '' },
    port: { type: 'string', default: '5197' },
  },
});

if (opt.platform && !USER_AGENTS[opt.platform]) throw new Error(`--platform is one of: ${Object.keys(USER_AGENTS).join(', ')}`);

const dprs = opt.dpr.split(',').map(Number);
const width = Number(opt.width);
const span = Number(opt.span);
const pages = opt.pages.split(',');

const stack = await startStack({ port: Number(opt.port), mockPort: Number(opt.port) - 1000 });
const browser = await chromium.launch({ ignoreDefaultArgs: ['--hide-scrollbars'] });
const report = [];
let loops = 0;

try {
  await setUpLibrary(stack);
  for (const dpr of dprs) {
    const context = await browser.newContext({
      viewport: { width, height: 900 },
      deviceScaleFactor: dpr,
      ...(opt.platform ? { userAgent: USER_AGENTS[opt.platform] } : {}),
    });
    const page = await context.newPage();
    for (const route of pages) {
      const info = await openRoute(page, stack.base, route, width);
      if (!info.natural) {
        console.log(`dpr ${dpr} ${route}: no grid on this page, skipped`);
        continue;
      }
      const unstable = await unstableHeights(page, { width, natural: info.natural, span });
      loops += unstable.length;
      report.push({
        dpr,
        route,
        platform: info.platform,
        gutter: info.gutter,
        scrollbar: info.bar,
        naturalHeight: info.natural,
        rows: info.rows,
        unstableHeights: unstable,
      });
      const list = unstable.length ? unstable.map((u) => `${u.height}(${u.toggles}x)`).join(' ') : 'none';
      console.log(
        `dpr ${dpr} ${route.padEnd(9)} [${info.platform}, gutter ${info.gutter}] scrollbar ${info.bar}px  content ~${info.natural}px  heights ${info.natural - span}..${info.natural + span}: unstable ${list}`,
      );
    }
    await context.close();
  }
} finally {
  await browser.close();
  await stack.stop();
}

if (opt.json) writeFileSync(opt.json, JSON.stringify({ platform: opt.platform || null, width, report }, null, 2));
console.log(loops ? `\nLOOP: the scrollbar flips by itself at ${loops} window heights` : '\nOK: no window height keeps flipping the scrollbar');
process.exit(loops ? 1 : 0);
