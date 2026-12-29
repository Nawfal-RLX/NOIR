#!/usr/bin/env node
// Opens the built NOIR guide in a real Chromium (as a file, the way a person opens it) and checks it.
//
//   node scripts/guide/check-guide.mjs [guide.html] [output-dir]
//
// What it checks, at a desktop size (1280 x 900) and a phone size (390 x 844):
//   * nothing is requested from outside the file (no http/https/ftp request of any kind), no console error,
//     no page error and no Content-Security-Policy violation
//   * every in-page link (#section) points at an element that exists; the contents list matches the sections
//   * every picture has loaded, and has alternative text; the five screenshots have real text
//   * the headings are in order (one h1, then h2, with h3 only under an h2)
//   * no horizontal scrolling at phone width
//   * text contrast: every piece of text meets WCAG AA (4.5:1, or 3:1 for large text) against what is behind it
//   * the page's one script works: the contents entry of the section on screen is marked
// It also saves pictures of the page (desktop and phone, whole page, and the top of each) into the output folder.
import { mkdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium } from 'playwright';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const guide = resolve(process.argv[2] ?? join(root, 'target-win', 'stage', 'guide', 'index.html'));
const out = resolve(process.argv[3] ?? join(root, 'target-win', 'guide-check'));
mkdirSync(out, { recursive: true });

let passed = 0;
let failed = 0;
const ok = (what) => (passed++, console.log(`  ok    ${what}`));
const bad = (what, why) => (failed++, console.log(`  FAIL  ${what}${why ? ` — ${why}` : ''}`));
const check = (cond, what, why) => (cond ? ok(what) : bad(what, why));

const size = statSync(guide).size;
console.log(`guide: ${guide} (${(size / 1024).toFixed(0)} KiB)`);
check(size < 1024 * 1024, 'the file is under 1 MiB', `${size} bytes`);

const browser = await chromium.launch();
try {
  for (const view of [
    { name: 'desktop', width: 1280, height: 900 },
    { name: 'phone', width: 390, height: 844 },
  ]) {
    console.log(`\n== ${view.name} (${view.width} x ${view.height})`);
    const context = await browser.newContext({ viewport: { width: view.width, height: view.height }, deviceScaleFactor: 1 });
    const page = await context.newPage();
    const requests = [];
    const problems = [];
    page.on('request', (r) => requests.push(r.url()));
    page.on('console', (m) => {
      if (m.type() === 'error' || m.type() === 'warning') problems.push(`console ${m.type()}: ${m.text()}`);
    });
    page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
    await page.addInitScript(() => {
      document.addEventListener('securitypolicyviolation', (e) => console.error(`CSP violation: ${e.violatedDirective} ${e.blockedURI}`));
    });
    await page.goto(pathToFileURL(guide).href, { waitUntil: 'load' });
    await page.waitForTimeout(400);

    const outside = requests.filter((u) => /^(https?|ftp|wss?):/i.test(u));
    check(outside.length === 0, 'nothing is requested from the network', outside.join(', '));
    check(problems.length === 0, 'no console error, page error or policy violation', problems.join(' | '));

    const facts = await page.evaluate(() => {
      const ids = new Set(Array.from(document.querySelectorAll('[id]')).map((e) => e.id));
      const links = Array.from(document.querySelectorAll('a[href^="#"]')).map((a) => a.getAttribute('href').slice(1));
      const broken = links.filter((id) => id && !ids.has(id));
      const tocIds = Array.from(document.querySelectorAll('.toc a')).map((a) => a.getAttribute('href').slice(1));
      const sectionIds = Array.from(document.querySelectorAll('main > section[id]')).map((s) => s.id);
      const imgs = Array.from(document.querySelectorAll('img')).map((i) => ({
        loaded: i.complete && i.naturalWidth > 0,
        alt: i.getAttribute('alt'),
        w: i.naturalWidth,
        h: i.naturalHeight,
      }));
      const heads = Array.from(document.querySelectorAll('h1,h2,h3,h4')).map((h) => Number(h.tagName[1]));
      let headingOrderOk = heads[0] === 1 && heads.filter((n) => n === 1).length === 1;
      for (let i = 1; i < heads.length; i++) if (heads[i] > heads[i - 1] + 1) headingOrderOk = false;
      const overflowX = document.documentElement.scrollWidth - window.innerWidth;
      const wide = Array.from(document.querySelectorAll('body *'))
        .filter((e) => {
          const r = e.getBoundingClientRect();
          if (r.width === 0 || r.right <= window.innerWidth + 1) return false;
          // a box that scrolls inside itself is allowed to be wider than the page
          for (let p = e.parentElement; p; p = p.parentElement) {
            const o = getComputedStyle(p).overflowX;
            if (o === 'auto' || o === 'scroll' || o === 'hidden') return false;
          }
          return true;
        })
        .map((e) => `${e.tagName.toLowerCase()}.${e.className}`)
        .slice(0, 5);
      const details = document.querySelectorAll('details').length;
      return { broken, tocIds, sectionIds, imgs, headingOrderOk, overflowX, wide, details, links: links.length };
    });

    check(facts.broken.length === 0, `all ${facts.links} in-page links point at an element`, facts.broken.join(', '));
    check(
      JSON.stringify(facts.tocIds) === JSON.stringify(facts.sectionIds),
      `the contents list matches the ${facts.sectionIds.length} sections, in order`,
      `${facts.tocIds} vs ${facts.sectionIds}`,
    );
    check(facts.imgs.length === 6 && facts.imgs.every((i) => i.loaded), `all ${facts.imgs.length} pictures loaded`);
    check(
      facts.imgs.slice(1).every((i) => (i.alt ?? '').length > 20 && i.w === 1200 && i.h === 750),
      'the five screenshots have alternative text and are 1200 x 750',
    );
    check(facts.imgs[0].alt === '', 'the logo is decorative (empty alt)');
    check(facts.headingOrderOk, 'headings are in order: one h1, no skipped level');
    check(facts.overflowX <= 0, 'no horizontal scrolling', `${facts.overflowX}px wider than the window; ${facts.wide.join(', ')}`);

    // text contrast, measured on what the browser actually computed
    const contrast = await page.evaluate(() => {
      const parse = (c) => {
        const m = c.match(/rgba?\(([^)]+)\)/);
        if (!m) return null;
        const [r, g, b, a = 1] = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
        return { r, g, b, a };
      };
      const over = (top, under) => ({
        r: top.r * top.a + under.r * (1 - top.a),
        g: top.g * top.a + under.g * (1 - top.a),
        b: top.b * top.a + under.b * (1 - top.a),
        a: 1,
      });
      const lum = ({ r, g, b }) => {
        const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
        return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
      };
      const ratio = (a, b) => {
        const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
        return (x + 0.05) / (y + 0.05);
      };
      const pageBg = parse(getComputedStyle(document.body).backgroundColor);
      const backdrop = (el) => {
        const layers = [];
        for (let e = el; e; e = e.parentElement) {
          const c = parse(getComputedStyle(e).backgroundColor);
          if (c && c.a > 0) {
            layers.push(c);
            if (c.a >= 1) break;
          }
        }
        let base = pageBg;
        for (const c of layers.reverse()) base = over(c, base);
        return base;
      };
      const worst = [];
      const seen = new Set();
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      let n;
      let count = 0;
      while ((n = walker.nextNode())) {
        if (!n.nodeValue.trim()) continue;
        const el = n.parentElement;
        if (!el || el.closest('script,style,.visually-hidden')) continue;
        const cs = getComputedStyle(el);
        if (cs.visibility === 'hidden' || cs.display === 'none') continue;
        const fg = parse(cs.color);
        if (!fg) continue;
        const bg = backdrop(el);
        const r = ratio(over(fg, bg), bg);
        const px = parseFloat(cs.fontSize);
        const bold = parseInt(cs.fontWeight, 10) >= 700;
        const need = px >= 24 || (px >= 18.66 && bold) ? 3 : 4.5;
        count++;
        const key = `${cs.color}|${bg.r | 0},${bg.g | 0},${bg.b | 0}|${px}`;
        if (r < need && !seen.has(key)) {
          seen.add(key);
          worst.push(`${el.tagName.toLowerCase()}.${el.className} "${n.nodeValue.trim().slice(0, 30)}" ${r.toFixed(2)}:1 (needs ${need})`);
        }
      }
      return { count, worst };
    });
    check(contrast.worst.length === 0, `text contrast meets WCAG AA (${contrast.count} pieces of text)`, contrast.worst.join('; '));

    if (view.name === 'desktop') {
      // the script: scroll to a section and see that its entry in the contents list is marked
      await page.evaluate(() => document.getElementById('folders').scrollIntoView({ behavior: 'instant' }));
      await page.waitForTimeout(500);
      const current = await page.evaluate(() => {
        const a = document.querySelector('.toc a[aria-current]');
        return a ? a.getAttribute('href') : null;
      });
      check(current === '#folders', 'the contents list marks the section on screen', `marked: ${current}`);
      await page.evaluate(() => window.scrollTo(0, 0));
    }

    await page.screenshot({ path: join(out, `${view.name}-top.png`) });
    await page.screenshot({ path: join(out, `${view.name}-full.png`), fullPage: true });
    await context.close();
  }
} finally {
  await browser.close();
}

console.log(`\nguide: ${passed} checks passed, ${failed} failed; pictures are in ${out}`);
process.exit(failed === 0 ? 0 : 1);
