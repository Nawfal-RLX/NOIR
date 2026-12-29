// Settings → Appearance (the themes, the accent colours, the colour picker, Apply / Cancel / Reset) against the
// real engine and the real interface. One stack serves the whole file; every test starts from colours it sets
// itself, so the order does not matter, except that the last-but-one test closes the application and opens it
// again.
//
// What must hold, and what this file looks at:
//   * trying a theme or an accent shows it on the whole application at once, says so, and keeps nothing: not in the
//     engine, not in the colours remembered for the next start; Cancel, leaving the screen and reloading all put the
//     saved colours back;
//   * Apply keeps them: in the engine (so they survive closing the application, which is run for real here), and as
//     the colours the next start paints before the engine has even answered;
//   * Reset to default puts Noir and the violet accent back, together with the custom colours and whatever was
//     being tried;
//   * a custom background and a custom accent are used as they are when they work, and otherwise shown as the
//     nearest colour that does (darker, lighter), saying so; a colour typed wrongly is never used; the picker works
//     with the pointer and the keyboard;
//   * every colour the screen offers reads well. Measured here again, from the colours the page really uses, with
//     the formula written out in this file and not borrowed from the application;
//   * the parts of the application (side bar, buttons, switches, progress bars, chips, links, focus ring, notices,
//     dialogs, the player's progress bar and its on-screen messages) really draw themselves with the chosen colours.
//
// Everything lives in a temporary folder; nothing touches the real user folders. Set SHOT_DIR to keep pictures.
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { episodesOf, launchBrowser, newPage, root, setUpLibrary, startStack, waitFor } from './harness.mjs';

const PORTS = { port: 5230, mockPort: 4230 };
const SHOTS = process.env.SHOT_DIR || '';
const FIXTURE = JSON.parse(readFileSync(path.join(root, 'tests', 'fixtures', 'appearance.json'), 'utf8'));
const DEFAULTS = FIXTURE.defaults;
const THEME_LABEL = { noir: 'Noir', midnight: 'Midnight', amoled: 'Black', graphite: 'Graphite', ember: 'Ember', forest: 'Forest', ocean: 'Ocean', plum: 'Plum', wine: 'Wine', custom: 'Custom' };
const ACCENT_LABEL = (name) => name[0].toUpperCase() + name.slice(1);

let stack;
let browser;

before(async () => {
  stack = await startStack(PORTS);
  browser = await launchBrowser();
  await setUpLibrary(stack);
  await stack.api('settings_update', { patch: { notifications: { enabled: true, durationMs: 4000 } } });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Artwork the engine has not fetched yet answers 404; the page asks again later. That is not an error. */
const EXPECTED = [/Failed to load resource.*\/art\//s];

/** A fresh page (and so a fresh memory of the colours); the test body runs, then the page must have reported no script errors. */
async function withPage(run, { size } = {}) {
  const page = await newPage(browser, size);
  try {
    await run(page);
    const problems = page.problems.filter((p) => !EXPECTED.some((re) => re.test(p)));
    assert.deepEqual(problems, [], 'the page reported no script errors');
  } finally {
    await page.context().close();
  }
}

const goto = (page, hash) => page.goto(`${stack.base}/#${hash}`);
async function openAppearance(page) {
  await goto(page, '/settings/appearance');
  await page.getByRole('heading', { name: 'Colours' }).waitFor();
}

/** What the engine has saved, as the four colour settings. */
async function savedColours() {
  const a = (await stack.api('settings_get')).appearance;
  return { theme: a.theme, accent: a.accent, customAccent: a.customAccent, customBackground: a.customBackground };
}
/** Saves colours in the engine directly (the screen is not what is under test when a test only needs a starting point). */
const setColours = (patch = {}) => stack.api('settings_update', { patch: { appearance: { ...DEFAULTS, ...patch } } });

// ---- the screen ----------------------------------------------------------------------------------------------------

const themes = (page) => page.getByRole('radiogroup', { name: 'Theme' });
const accents = (page) => page.getByRole('radiogroup', { name: 'Accent colour' });
const bar = (page) => page.getByTestId('appearance-bar');
const sample = (page) => page.getByTestId('appearance-sample');
const pickTheme = (page, name) => themes(page).getByRole('radio', { name: new RegExp(`^${THEME_LABEL[name]}\\b`) }).click();
const pickAccent = (page, name) => accents(page).getByRole('radio', { name: ACCENT_LABEL(name), exact: true }).click();

/** The theme and the accent that are ticked, read from the page. */
async function chosen(page) {
  const { theme, accent } = await page.evaluate(() => {
    const ticks = (id) => [...document.querySelectorAll(`[aria-labelledby="${id}"] [role="radio"]`)].map((b) => b.getAttribute('aria-checked') === 'true');
    return { theme: ticks('theme-label'), accent: ticks('accent-label') };
  });
  assert.equal(theme.length, FIXTURE.themes.length, 'one card for every theme');
  assert.equal(accent.length, FIXTURE.accents.length, 'one swatch for every accent');
  assert.equal(theme.filter(Boolean).length, 1, 'exactly one theme is ticked');
  assert.equal(accent.filter(Boolean).length, 1, 'exactly one accent is ticked');
  return { theme: FIXTURE.themes[theme.indexOf(true)], accent: FIXTURE.accents[accent.indexOf(true)] };
}

// ---- colours: written out here, so the application is not marked with its own ruler ---------------------------------

const hexToRgb = (hex) => {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim());
  assert.ok(m, `"${hex}" is a six-digit colour`);
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
};
/** `#rrggbb`, `rgb(1, 2, 3)`, `rgba(1, 2, 3, .5)` or `rgb(1 2 3 / .5)` as [r, g, b, a]. */
const parseColour = (text) => {
  const s = String(text).trim();
  if (s.startsWith('#')) return [...hexToRgb(s), 1];
  const n = s.match(/[\d.]+/g)?.map(Number);
  assert.ok(n && n.length >= 3 && s.startsWith('rgb'), `"${text}" is a colour written as rgb()`);
  return [n[0], n[1], n[2], n.length > 3 ? n[3] : 1];
};
const lin = (v) => {
  const c = v / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};
const luminance = ([r, g, b]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
const contrast = (a, b) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
const hueOf = ([r, g, b]) => {
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  if (max === min) return 0;
  const d = max - min;
  const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return (h * 60 + 360) % 360;
};
const hueGap = (a, b) => Math.min(Math.abs(a - b), 360 - Math.abs(a - b));
const hex2 = (n) => Math.round(n).toString(16).padStart(2, '0');
const toHex = ([r, g, b]) => `#${hex2(r)}${hex2(g)}${hex2(b)}`;

const VARS = ['--bg', '--bg-raised', '--surface', '--surface-2', '--surface-3', '--bg-rgb', '--raised-rgb', '--line', '--line-strong', '--scrim', '--text', '--text-2', '--text-3', '--accent', '--accent-hover', '--accent-text', '--accent-soft', '--on-accent'];
/** The colours the page is using right now, as the application's own custom properties on <html>. */
const readVars = (page) =>
  page.evaluate((names) => {
    const style = getComputedStyle(document.documentElement);
    return Object.fromEntries(names.map((n) => [n, style.getPropertyValue(n).trim()]));
  }, VARS);

/**
 * What "readable" means, measured on the colours as the page has them: body text 10 : 1 or better, secondary text 6 : 1,
 * quiet text 4.5 : 1 (3.9 : 1 on the lightest surface), the accent used as text 4.5 : 1, the writing on a button 4.5 : 1
 * (also when the pointer is on it), the button itself clearly visible on the lightest surface (2.2 : 1), and the
 * lightest surface still dark enough for the picture to be the brightest thing on the screen.
 */
function assertReadable(v, what) {
  const rgb = (name) => hexToRgb(v[name]);
  const plain = ['--bg', '--bg-raised', '--surface', '--surface-2'].map(rgb);
  const lightest = rgb('--surface-3');
  const worst = (fg, grounds) => Math.min(...grounds.map((g) => contrast(rgb(fg), g)));
  const check = (ok, message) => assert.ok(ok, `${what}: ${message}`);
  const ratio = (n) => n.toFixed(2);
  check(worst('--text', [...plain, lightest]) >= 10, `text ${ratio(worst('--text', [...plain, lightest]))} : 1`);
  check(worst('--text-2', [...plain, lightest]) >= 6, `secondary text ${ratio(worst('--text-2', [...plain, lightest]))} : 1`);
  check(worst('--text-3', plain) >= 4.5, `quiet text ${ratio(worst('--text-3', plain))} : 1`);
  check(contrast(rgb('--text-3'), lightest) >= 3.9, `quiet text on the lightest surface ${ratio(contrast(rgb('--text-3'), lightest))} : 1`);
  check(worst('--accent-text', [...plain, lightest]) >= 4.5, `accent text ${ratio(worst('--accent-text', [...plain, lightest]))} : 1`);
  check(contrast(rgb('--on-accent'), rgb('--accent')) >= 4.5, `button writing ${ratio(contrast(rgb('--on-accent'), rgb('--accent')))} : 1`);
  check(contrast(rgb('--on-accent'), rgb('--accent-hover')) >= 4.5, `button writing under the pointer ${ratio(contrast(rgb('--on-accent'), rgb('--accent-hover')))} : 1`);
  check(contrast(rgb('--accent'), lightest) >= 2.2, `the button against the surface ${ratio(contrast(rgb('--accent'), lightest))} : 1`);
  check(luminance(lightest) <= 0.05, `the lightest surface is too bright (${luminance(lightest).toFixed(4)})`);
}

/** A computed colour of a real element, as [r, g, b, a]. */
const colourOf = (locator, property = 'color', pseudo = null) =>
  locator.evaluate((el, [p, ps]) => getComputedStyle(el, ps)[p], [property, pseudo]).then(parseColour);
/** The colour a variable holds, as [r, g, b, a]. */
const asColour = (v, name) => parseColour(v[name]);
const close = (actual, expected) => actual.slice(0, 3).every((c, i) => Math.abs(c - expected[i]) <= 1) && Math.abs(actual[3] - expected[3]) <= 0.011;
function sameColour(actual, expected, what) {
  assert.ok(close(actual, expected), `${what}: the page draws rgba(${actual.join(', ')}) and the colour chosen is rgba(${expected.join(', ')})`);
}
/**
 * Waits until a real element is drawn with `expected` (a colour change runs through a short transition, and a
 * reading taken in the middle of it is neither colour), and says what it saw when it never was.
 */
async function drawn(locator, property, expected, what, pseudo = null) {
  let seen = null;
  try {
    await waitFor(
      async () => {
        seen = await colourOf(locator, property, pseudo);
        return close(seen, expected);
      },
      { label: what, timeout: 4000, interval: 60 },
    );
  } catch {
    assert.fail(`${what}: the page draws rgba(${seen?.join(', ')}) and the colour chosen is rgba(${expected.join(', ')})`);
  }
  return seen;
}

const rememberedPalette = (page) => page.evaluate(() => JSON.parse(localStorage.getItem('noir.palette.v1') ?? 'null'));
const htmlAttr = (page, name) => page.locator('html').getAttribute(name);

const shot = async (page, name) => {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  await page.screenshot({ path: path.join(SHOTS, `${name}.png`) });
};

// ---------------------------------------------------------------------------------------------------------------------

describe('the colours on offer', () => {
  it('starts as Noir with the violet accent: nothing to apply, nothing to reset, and every colour readable', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      assert.deepEqual(await chosen(page), { theme: 'noir', accent: 'violet' });
      assert.equal(await bar(page).count(), 0, 'nothing is being tried');
      assert.equal(await page.getByTestId('appearance-reset').isDisabled(), true, 'there is nothing to reset');
      assert.equal(await htmlAttr(page, 'data-theme'), 'noir');
      assert.equal(await htmlAttr(page, 'data-accent'), 'violet');
      const v = await readVars(page);
      assert.equal(v['--bg'], '#08080e', 'the same blue-black the application has always had');
      assert.equal(v['--accent'], '#7c3aed', 'and the same violet');
      assertReadable(v, 'Noir with violet');
      assert.deepEqual(await savedColours(), DEFAULTS);
      await shot(page, 'appearance-default');
    }));

  it('offers every theme and accent of the settings fixture, each one named for people and for assistive technology', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      for (const theme of FIXTURE.themes) assert.equal(await themes(page).getByRole('radio', { name: new RegExp(`^${THEME_LABEL[theme]}\\b`) }).count(), 1, `the ${theme} theme`);
      for (const accent of FIXTURE.accents) assert.equal(await accents(page).getByRole('radio', { name: ACCENT_LABEL(accent), exact: true }).count(), 1, `the ${accent} accent`);
      const sampleParts = ['Play', 'Details', 'Not now', 'Unwatched', 'Seasons', 'Episodes'];
      for (const name of sampleParts) await sample(page).getByText(name, { exact: true }).waitFor();
      assert.match(await page.getByTestId('readability').innerText(), /Text \d+\.\d : 1 · accent text \d+\.\d : 1 · button labels \d+\.\d : 1/);
    }));

  it('every theme with a handful of accents reads well, as the real controls draw it', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      const primary = sample(page).locator('.btn--primary');
      for (const theme of FIXTURE.themes) {
        await pickTheme(page, theme);
        for (const accent of ['violet', 'amber', 'lime', 'custom']) {
          await pickAccent(page, accent);
          const what = `${theme} with ${accent}`;
          const v = await readVars(page);
          assertReadable(v, what);
          // the real button: its writing on its colour, and the page's text on the page, as they are drawn
          const fill = await drawn(primary, 'backgroundColor', asColour(v, '--accent'), `${what}: the Play button`);
          const label = await drawn(primary, 'color', asColour(v, '--on-accent'), `${what}: its writing`);
          assert.ok(contrast(label, fill) >= 4.5, `${what}: the Play button reads ${contrast(label, fill).toFixed(2)} : 1`);
          const body = await drawn(page.locator('body'), 'backgroundColor', asColour(v, '--bg'), `${what}: the page`);
          const ink = await drawn(page.locator('body'), 'color', asColour(v, '--text'), `${what}: the text`);
          assert.ok(contrast(ink, body) >= 10, `${what}: the text on the page reads ${contrast(ink, body).toFixed(2)} : 1`);
        }
        await pickAccent(page, 'lime');
        if (SHOTS) {
          await page.locator('.shell__content').evaluate((el) => el.scrollTo(0, 0));
          await shot(page, `appearance-theme-${theme}`);
          await sample(page).scrollIntoViewIfNeeded();
          await shot(page, `appearance-sample-${theme}`);
        }
      }
    }));
});

describe('trying colours before keeping them', () => {
  it('shows a theme and an accent on the whole application at once, and keeps nothing until Apply', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      const before = await readVars(page);

      await pickTheme(page, 'forest');
      await pickAccent(page, 'amber');
      await bar(page).waitFor();
      assert.match(await bar(page).innerText(), /Previewing the Forest theme with the Amber accent\. Not saved yet\./);
      assert.equal(await htmlAttr(page, 'data-theme'), 'forest');
      assert.equal(await htmlAttr(page, 'data-accent'), 'amber');
      const v = await readVars(page);
      assert.notEqual(v['--bg'], before['--bg'], 'the background changed');
      assert.equal(v['--accent'], '#f59e0b', 'the amber of the colour list');
      assert.equal(v['--on-accent'], '#1c1100', 'with dark writing, because white would not read on it');
      assertReadable(v, 'Forest with amber');

      // the application itself, not only the sample: the page, the side bar, the buttons
      await drawn(page.locator('body'), 'backgroundColor', asColour(v, '--bg'), 'the page');
      const current = page.locator('.rail__link.active');
      await drawn(current, 'color', asColour(v, '--accent-text'), 'the open section of the side bar');
      await drawn(current, 'backgroundColor', asColour(v, '--accent-soft'), 'and its background');
      await drawn(current, 'backgroundColor', asColour(v, '--accent-text'), 'and its marker', '::before');
      await drawn(bar(page).locator('.btn--primary'), 'backgroundColor', asColour(v, '--accent'), 'the Apply button');
      await shot(page, 'appearance-preview-forest-amber');

      // nothing is kept
      assert.deepEqual(await savedColours(), DEFAULTS, 'the engine has not been told');
      const remembered = await rememberedPalette(page);
      assert.equal(remembered.theme, 'noir', 'the next start would not use it');
      assert.equal(remembered.vars['--bg'], before['--bg']);

      // leaving the screen without Apply puts the saved colours back
      await page.locator('nav.rail').getByRole('link', { name: 'Library', exact: true }).click();
      await waitFor(async () => (await htmlAttr(page, 'data-theme')) === 'noir', { label: 'the saved theme to come back' });
      assert.equal(await htmlAttr(page, 'data-accent'), 'violet');
      assert.deepEqual(await readVars(page), before);
      await openAppearance(page);
      assert.equal(await bar(page).count(), 0, 'and the screen starts from what is saved');
      assert.deepEqual(await chosen(page), { theme: 'noir', accent: 'violet' });
    }));

  it('Cancel puts the saved colours back, and so does reloading', () =>
    withPage(async (page) => {
      await setColours({ theme: 'midnight', accent: 'teal' });
      await openAppearance(page);
      const saved = await readVars(page);
      assert.equal(await htmlAttr(page, 'data-theme'), 'midnight');

      await pickTheme(page, 'ocean');
      await pickAccent(page, 'pink');
      await bar(page).waitFor();
      assert.notDeepEqual(await readVars(page), saved);
      await page.getByTestId('appearance-cancel').click();
      await bar(page).waitFor({ state: 'detached' });
      assert.deepEqual(await readVars(page), saved, 'every colour is back');
      assert.deepEqual(await chosen(page), { theme: 'midnight', accent: 'teal' }, 'and so are the ticks');
      assert.equal(await htmlAttr(page, 'data-theme'), 'midnight');
      assert.deepEqual(await savedColours(), { ...DEFAULTS, theme: 'midnight', accent: 'teal' });

      await pickTheme(page, 'wine');
      await bar(page).waitFor();
      await page.reload();
      await page.getByRole('heading', { name: 'Colours' }).waitFor();
      assert.equal(await bar(page).count(), 0, 'a try that was never applied is gone after a reload');
      assert.equal(await htmlAttr(page, 'data-theme'), 'midnight');
      assert.deepEqual(await readVars(page), saved);
    }));

  it('Apply keeps them: a notice, the engine, the colours remembered for the next start, which is painted before the engine answers', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      await pickTheme(page, 'plum');
      await pickAccent(page, 'lime');
      await page.getByTestId('appearance-apply').click();
      const notice = page.locator('.toast', { hasText: 'Colours applied' });
      await notice.waitFor();
      assert.match(await notice.innerText(), /Plum theme, Lime accent/);
      await bar(page).waitFor({ state: 'detached' });
      await waitFor(async () => {
        const c = await savedColours();
        return c.theme === 'plum' && c.accent === 'lime';
      }, { label: 'the engine to have the colours' });
      const v = await readVars(page);
      assertReadable(v, 'Plum with lime');
      const remembered = await rememberedPalette(page);
      assert.equal(remembered.theme, 'plum');
      assert.equal(remembered.accent, 'lime');
      for (const name of ['--bg', '--accent', '--accent-text', '--on-accent', '--text']) assert.equal(remembered.vars[name], v[name], `${name} is remembered`);

      // the next start: hold the engine's answer to the settings and look at what the page is drawn with meanwhile
      let asked = 0;
      let release;
      const gate = new Promise((resolve) => (release = resolve));
      await page.route('**/api/settings_get', async (route) => {
        asked += 1;
        await gate;
        await route.continue().catch(() => undefined);
      });
      await page.reload({ waitUntil: 'commit' });
      await waitFor(() => asked >= 1, { label: 'the page to ask the engine for its settings', timeout: 15_000 });
      const early = await page.evaluate(() => ({
        bg: document.documentElement.style.getPropertyValue('--bg').trim(),
        accent: document.documentElement.style.getPropertyValue('--accent').trim(),
        theme: document.documentElement.dataset.theme,
        painted: getComputedStyle(document.body).backgroundColor,
      }));
      assert.equal(early.bg, v['--bg'], 'the remembered background is in place while the settings are still on their way');
      assert.equal(early.accent, v['--accent']);
      assert.equal(early.theme, 'plum');
      sameColour(parseColour(early.painted), asColour(v, '--bg'), 'and the page is painted with it');
      release();
      await page.locator('nav.rail').waitFor();
      await page.unroute('**/api/settings_get');
      assert.equal(await htmlAttr(page, 'data-theme'), 'plum', 'nothing changed when the settings arrived');
      assert.deepEqual(await readVars(page), v);
      await openAppearance(page);
      assert.deepEqual(await chosen(page), { theme: 'plum', accent: 'lime' });
    }));

  it('saves the animation setting at once and separately: a colour being tried stays being tried', () =>
    withPage(async (page) => {
      await setColours();
      await stack.api('settings_update', { patch: { appearance: { animations: 'system' } } });
      await openAppearance(page);
      await pickTheme(page, 'graphite');
      await bar(page).waitFor();
      await page.getByRole('radio', { name: 'Reduced', exact: true }).click();
      await waitFor(async () => (await stack.api('settings_get')).appearance.animations === 'reduced', { label: 'the setting to be saved' });
      assert.equal(await htmlAttr(page, 'data-motion'), 'reduced');
      assert.equal(await bar(page).count(), 1, 'the colours are still being tried');
      assert.equal(await htmlAttr(page, 'data-theme'), 'graphite');
      assert.equal((await savedColours()).theme, 'noir', 'and still not saved');
      await page.getByTestId('appearance-cancel').click();
      await stack.api('settings_update', { patch: { appearance: { animations: 'system' } } });
    }));
});

describe('Reset to default', () => {
  it('puts Noir and the violet accent back, the custom colours with them, and drops what was being tried', () =>
    withPage(async (page) => {
      await setColours({ theme: 'custom', accent: 'custom', customAccent: '#22c55e', customBackground: '#0a1a14' });
      await openAppearance(page);
      assert.deepEqual(await chosen(page), { theme: 'custom', accent: 'custom' });
      assert.equal((await readVars(page))['--bg'], '#0a1a14', 'the custom background is in use');
      assert.equal(await page.getByTestId('appearance-reset').isDisabled(), false);

      await pickTheme(page, 'wine'); // something being tried at the same time
      await bar(page).waitFor();
      await page.getByTestId('appearance-reset').click();
      const notice = page.locator('.toast', { hasText: 'Colours reset' });
      await notice.waitFor();
      await bar(page).waitFor({ state: 'detached' });
      assert.deepEqual(await chosen(page), { theme: 'noir', accent: 'violet' });
      assert.equal(await htmlAttr(page, 'data-theme'), 'noir');
      assert.equal(await htmlAttr(page, 'data-accent'), 'violet');
      const v = await readVars(page);
      assert.equal(v['--bg'], '#08080e');
      assert.equal(v['--accent'], '#7c3aed');
      assert.equal(await page.getByTestId('appearance-reset').isDisabled(), true, 'nothing left to reset');
      await waitFor(async () => JSON.stringify(await savedColours()) === JSON.stringify(DEFAULTS), { label: 'the engine to have the defaults, custom colours included' });
      assert.equal((await rememberedPalette(page)).theme, 'noir');
    }));
});

describe('colours of your own', () => {
  it('a custom background is used when it is dark enough, and otherwise shown as the same colour, darker, with a note', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      await pickTheme(page, 'custom');
      const picker = page.getByTestId('background-picker');
      const hex = picker.getByTestId('picker-hex');
      await picker.waitFor();
      assert.equal(await hex.inputValue(), DEFAULTS.customBackground, 'it starts from the colour saved last time');
      assert.match(await bar(page).innerText(), /Previewing your own background with the Violet accent/);

      // dark: used as it is
      await hex.fill('#0a1411');
      await waitFor(async () => (await readVars(page))['--bg'] === '#0a1411', { label: 'the page to take the colour' });
      let v = await readVars(page);
      assertReadable(v, 'custom #0a1411');
      assert.match(await page.getByTestId('background-note').innerText(), /Cards, panels and menus are made from this colour/);
      await drawn(page.locator('body'), 'backgroundColor', hexToRgb('#0a1411').concat(1), 'the page');

      // too light for a film: the same hue, darker, said so
      for (const typed of ['#9fb4ff', '#d8a0ff', '#e8e8e8', '#ffffff', '#ffd400']) {
        await hex.fill(typed);
        await waitFor(async () => (await readVars(page))['--bg'] !== '#0a1411', { label: `the page to take ${typed}` });
        v = await readVars(page);
        const shown = hexToRgb(v['--bg']);
        const wanted = hexToRgb(typed);
        const note = await page.getByTestId('background-note').innerText();
        assert.match(note, /lighter than a background for films can be/, `${typed}: the note says what happened`);
        assert.equal(note.match(/shown as (#[0-9a-f]{6})/)?.[1], v['--bg'], `${typed}: the note names the colour that is used`);
        assert.ok(luminance(shown) < luminance(wanted), `${typed} is drawn darker`);
        if (new Set(wanted).size > 1 && Math.max(...wanted) - Math.min(...wanted) > 40) {
          assert.ok(hueGap(hueOf(shown), hueOf(wanted)) <= 8, `${typed} keeps its hue (${hueOf(wanted).toFixed(0)}° → ${hueOf(shown).toFixed(0)}°)`);
        }
        if (typed === '#ffffff' || typed === '#e8e8e8') assert.ok(shown[0] === shown[1] && shown[1] === shown[2], `${typed} stays a grey`);
        assertReadable(v, `custom ${typed}`);
      }
      await shot(page, 'appearance-custom-background');

      // Apply keeps the choice the person made (not the adjusted one), and the page uses the adjusted one after a reload
      await hex.fill('#9fb4ff');
      const shownLight = (await readVars(page))['--bg'];
      await page.getByTestId('appearance-apply').click();
      await page.locator('.toast', { hasText: 'Colours applied' }).waitFor();
      await waitFor(async () => (await savedColours()).customBackground === '#9fb4ff', { label: 'the colour to be saved' });
      assert.equal((await savedColours()).theme, 'custom');
      await page.reload();
      await page.getByRole('heading', { name: 'Colours' }).waitFor();
      assert.equal((await readVars(page))['--bg'], shownLight);
      assert.equal(await page.getByTestId('background-picker').getByTestId('picker-hex').inputValue(), '#9fb4ff', 'the picker still has the colour that was chosen');
    }));

  it('a custom accent is used when it shows, and otherwise shown lighter with a note; the writing on it is always readable', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      await pickAccent(page, 'custom');
      const picker = page.getByTestId('accent-picker');
      const hex = picker.getByTestId('picker-hex');
      await picker.waitFor();
      assert.equal(await hex.inputValue(), DEFAULTS.customAccent);
      assert.match(await bar(page).innerText(), /with your own accent/);
      const primary = sample(page).locator('.btn--primary');

      await hex.fill('#22c55e');
      await waitFor(async () => (await readVars(page))['--accent'] === '#22c55e', { label: 'the page to take the colour' });
      let v = await readVars(page);
      assertReadable(v, 'custom #22c55e');
      assert.match(await page.getByTestId('accent-note').innerText(), /Buttons get this colour/);
      await drawn(primary, 'backgroundColor', hexToRgb('#22c55e').concat(1), 'the Play button');
      await drawn(primary, 'color', asColour(v, '--on-accent'), 'and its writing');
      assert.notEqual(v['--on-accent'].toLowerCase(), '#ffffff', 'white would not read on this green');

      // too dark to be seen on dark surfaces: the same hue, lighter
      for (const typed of ['#1a0033', '#000000', '#001a0d', '#0a0a30']) {
        await hex.fill(typed);
        await waitFor(async () => (await readVars(page))['--accent'] !== '#22c55e', { label: `the page to take ${typed}` });
        v = await readVars(page);
        assert.notEqual(v['--accent'], typed, `${typed} is not used as it is`);
        const note = await page.getByTestId('accent-note').innerText();
        assert.match(note, /too dark to be seen on these surfaces/, `${typed}: the note says what happened`);
        assert.equal(note.match(/drawn as (#[0-9a-f]{6})/)?.[1], v['--accent'], `${typed}: the note names the colour that is used`);
        assert.ok(luminance(hexToRgb(v['--accent'])) > luminance(hexToRgb(typed)), `${typed} is drawn lighter`);
        assertReadable(v, `custom ${typed}`);
      }

      // bright ones are kept, and get the writing that reads best
      for (const typed of ['#ffffff', '#ffd400', '#ff2d95', '#3b82f6']) {
        await hex.fill(typed);
        await waitFor(async () => (await readVars(page))['--accent'] === typed, { label: `the page to take ${typed}` });
        v = await readVars(page);
        assertReadable(v, `custom ${typed}`);
        // the button fades from its last colours (0.18 s), so what it draws is read once it has arrived
        const fill = await drawn(primary, 'backgroundColor', asColour(v, '--accent'), `${typed}: the Play button`);
        const label = await drawn(primary, 'color', asColour(v, '--on-accent'), `${typed}: its writing`);
        assert.ok(contrast(label, fill) >= 4.5, `${typed}: the Play button reads ${contrast(label, fill).toFixed(2)} : 1`);
      }

      // the colour under the pointer
      await hex.fill('#3b82f6');
      v = await readVars(page);
      await primary.hover();
      await drawn(primary, 'backgroundColor', asColour(v, '--accent-hover'), 'the button to take its hover colour');
      assert.notDeepEqual(asColour(v, '--accent-hover'), asColour(v, '--accent'), 'which is a different colour');
      await shot(page, 'appearance-custom-accent');
    }));

  it('a colour typed wrongly is never used', () =>
    withPage(async (page) => {
      await setColours({ accent: 'custom', customAccent: '#e11d48' });
      await openAppearance(page);
      const picker = page.getByTestId('accent-picker');
      const hex = picker.getByTestId('picker-hex');
      assert.equal((await readVars(page))['--accent'], '#e11d48');

      for (const wrong of ['#12', 'zzz', '#12345', '##ff00ff', '#gg0000', '']) {
        await hex.fill(wrong);
        if (wrong === '') {
          // an empty field is not an error to shout about, but it is not a colour either
          assert.equal((await readVars(page))['--accent'], '#e11d48', 'an empty field changes nothing');
          continue;
        }
        assert.equal(await hex.getAttribute('aria-invalid'), 'true', `"${wrong}" is marked as wrong`);
        assert.equal(await picker.getByRole('alert').innerText(), 'Use six digits, like #7c3aed');
        assert.equal((await readVars(page))['--accent'], '#e11d48', `"${wrong}" changed nothing`);
        assert.equal(await bar(page).count(), 0, `"${wrong}" is not a change`);
      }
      // short and long forms, with and without the #, are fine
      await hex.fill('abc');
      await waitFor(async () => (await readVars(page))['--accent'] === '#aabbcc', { label: 'the short form to be understood' });
      assert.equal(await hex.getAttribute('aria-invalid'), null);
      await hex.fill('#FF8800');
      await waitFor(async () => (await readVars(page))['--accent'] === '#ff8800', { label: 'capital letters to be understood' });

      // leaving the field in the middle of a typo shows the colour that is in use again
      await hex.fill('#12');
      assert.equal(await hex.getAttribute('aria-invalid'), 'true');
      await hex.blur();
      assert.equal(await hex.inputValue(), '#ff8800');
      assert.equal(await hex.getAttribute('aria-invalid'), null);
      assert.equal(await picker.getByRole('alert').count(), 0);
      assert.equal((await readVars(page))['--accent'], '#ff8800');
    }));

  it('the picker works with the pointer, the arrow keys, the hue slider and the quick picks', () =>
    withPage(async (page) => {
      await setColours();
      await openAppearance(page);
      await pickAccent(page, 'custom');
      const picker = page.getByTestId('accent-picker');
      const hex = picker.getByTestId('picker-hex');
      const area = picker.getByTestId('picker-area');
      const accentNow = async () => (await readVars(page))['--accent'];

      // the pointer: pressing in the square picks the colour under it
      await area.scrollIntoViewIfNeeded();
      const box = await area.boundingBox();
      assert.ok(box && box.width > 100 && box.height > 80, 'the square has a usable size');
      const before = await hex.inputValue();
      await page.mouse.click(box.x + box.width * 0.8, box.y + box.height * 0.3);
      await waitFor(async () => (await hex.inputValue()) !== before, { label: 'the hex field to follow the pointer' });
      const clicked = await hex.inputValue();
      assert.match(clicked, /^#[0-9a-f]{6}$/);
      await waitFor(async () => (await accentNow()) === clicked, { label: 'the page to follow the pointer' }).catch(async () => {
        // a click on a colour that is too dark is shown lighter: the page must at least have taken the family
        assert.ok(hueGap(hueOf(hexToRgb(await accentNow())), hueOf(hexToRgb(clicked))) <= 8);
      });
      const [, s, v] = (await area.getAttribute('aria-valuetext')).match(/Saturation (\d+) percent, brightness (\d+) percent/).map(Number);
      assert.ok(s >= 60 && s <= 95, `pressing at 80 % across gave a saturation of ${s} %`);
      assert.ok(v >= 55 && v <= 85, `and pressing 30 % from the top a brightness of ${v} %`);

      // dragging
      await page.mouse.move(box.x + box.width * 0.8, box.y + box.height * 0.3);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.2, box.y + box.height * 0.2, { steps: 6 });
      await page.mouse.up();
      assert.notEqual(await hex.inputValue(), clicked, 'dragging changes the colour');

      // the keyboard: the square is a slider
      await area.focus();
      const afterDrag = await hex.inputValue();
      await page.keyboard.press('Shift+ArrowLeft');
      await waitFor(async () => (await hex.inputValue()) !== afterDrag, { label: 'an arrow key to change the colour' });
      const afterLeft = await hex.inputValue();
      await page.keyboard.press('Shift+ArrowDown');
      await waitFor(async () => (await hex.inputValue()) !== afterLeft, { label: 'another arrow key to change it again' });
      const darker = hexToRgb(await hex.inputValue());
      assert.ok(luminance(darker) < luminance(hexToRgb(afterLeft)), 'down is darker');

      // the hue slider: 120° is a green, 240° a blue
      const hue = picker.getByTestId('picker-hue');
      await area.focus();
      for (let i = 0; i < 6; i += 1) await page.keyboard.press('Shift+ArrowUp');
      for (let i = 0; i < 5; i += 1) await page.keyboard.press('Shift+ArrowRight');
      await hue.fill('120');
      await waitFor(async () => hueGap(hueOf(hexToRgb(await hex.inputValue())), 120) <= 3, { label: 'the hue slider to give a green' });
      await hue.fill('240');
      await waitFor(async () => hueGap(hueOf(hexToRgb(await hex.inputValue())), 240) <= 3, { label: 'and then a blue' });

      // the quick picks give exactly their colour, and say which one is in use
      const orange = picker.getByRole('button', { name: 'Orange', exact: true });
      await orange.click();
      assert.equal(await hex.inputValue(), '#f97316');
      assert.equal(await orange.getAttribute('aria-pressed'), 'true');
      assert.equal(await accentNow(), '#f97316');
      assert.equal(await picker.getByRole('button', { name: 'Teal', exact: true }).getAttribute('aria-pressed'), 'false');
      assertReadable(await readVars(page), 'custom orange');
    }));
});

describe('the whole application follows the colours that were applied', () => {
  it('the side bar, buttons, switches, progress bars, chips, links, focus ring, notices and dialogs use them', () =>
    withPage(async (page) => {
      await setColours({ theme: 'wine', accent: 'amber' });
      await openAppearance(page);
      const v = await readVars(page);
      assertReadable(v, 'Wine with amber');
      const accent = asColour(v, '--accent');
      const accentText = asColour(v, '--accent-text');
      const soft = asColour(v, '--accent-soft');
      const panel = sample(page);

      await drawn(page.locator('body'), 'backgroundColor', asColour(v, '--bg'), 'the page');
      const current = page.locator('.rail__link.active');
      await drawn(current, 'color', accentText, 'the open section of the side bar');
      await drawn(current, 'backgroundColor', soft, 'its background');
      await drawn(current, 'backgroundColor', accentText, 'its marker', '::before');

      const primary = panel.locator('.btn--primary');
      await drawn(primary, 'backgroundColor', accent, 'a main button');
      await drawn(primary, 'color', asColour(v, '--on-accent'), 'its writing');
      await primary.hover();
      await drawn(primary, 'backgroundColor', asColour(v, '--accent-hover'), 'a main button under the pointer');

      await drawn(panel.locator('.switch__track'), 'backgroundColor', accent, 'a switch that is on');
      await drawn(panel.locator('.progress > span'), 'backgroundColor', accentText, 'a progress bar');
      await drawn(panel.locator('.appearance-sample__link'), 'color', accentText, 'a link');
      const chip = panel.locator('.chip[aria-pressed="true"]');
      await drawn(chip, 'color', accentText, 'a chip that is on');
      await drawn(chip, 'backgroundColor', soft, 'and its background');
      const track = await colourOf(panel.locator('.progress'), 'backgroundColor');
      assert.ok(contrast(accentText, track) >= 3, `the progress bar stands out of its track (${contrast(accentText, track).toFixed(2)} : 1)`);

      // the focus ring is drawn in the accent, wherever the keyboard goes
      await page.mouse.click(5, 5);
      await page.keyboard.press('Tab');
      const ring = await page.evaluate(() => {
        const el = document.activeElement;
        const s = getComputedStyle(el);
        return { visible: el.matches(':focus-visible'), color: s.outlineColor, style: s.outlineStyle, width: s.outlineWidth };
      });
      assert.equal(ring.visible, true, 'the keyboard focus is shown');
      assert.equal(ring.style, 'solid');
      assert.equal(ring.width, '2px');
      sameColour(parseColour(ring.color), accentText, 'the focus ring');

      // a notice (from Notifications → Show a sample): its surface, its timer
      await goto(page, '/settings/notifications');
      await page.getByRole('button', { name: 'Show a sample' }).click();
      const toast = page.locator('.toast', { hasText: 'Sample notice' });
      await toast.waitFor();
      await drawn(toast, 'backgroundColor', asColour(v, '--surface-2'), 'a notice');
      await drawn(toast.locator('.toast__timer'), 'backgroundColor', accentText, 'its timer');
      await toast.waitFor({ state: 'detached', timeout: 10_000 });

      // a dialog (the list of keyboard shortcuts)
      await page.mouse.click(5, 5);
      await page.keyboard.press('?');
      const dialog = page.getByRole('dialog', { name: 'Keyboard shortcuts' });
      await dialog.waitFor();
      await drawn(dialog, 'backgroundColor', asColour(v, '--bg-raised'), 'a dialog');
      await page.waitForTimeout(450);
      await shot(page, 'appearance-dialog-wine-amber');
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'detached' });
    }));

  it('the player: the progress bar and the on-screen messages use them, in a window and with no picture of NOIR on the film', () =>
    withPage(async (page) => {
      await setColours({ theme: 'forest', accent: 'rose' });
      const { episodes } = await episodesOf(stack, 'Quiet Company');
      await stack.api('player_stop').catch(() => undefined);
      await goto(page, `/watch/${episodes[0].id}`);
      await page.locator('.player').waitFor();
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start', timeout: 15_000 });
      const v = await readVars(page);
      assertReadable(v, 'Forest with rose');

      await drawn(page.locator('.seek__fill'), 'backgroundColor', asColour(v, '--accent-text'), 'the played part of the progress bar');
      await page.keyboard.press('Space');
      const osd = page.locator('.osd', { hasText: 'Paused' });
      await osd.waitFor();
      const [r, g, b] = hexToRgb(v['--bg']);
      await drawn(osd, 'backgroundColor', [r, g, b, 0.74], 'an on-screen message');
      assert.ok(contrast(await colourOf(osd, 'color'), [r, g, b]) >= 10, 'whose text reads');
      await shot(page, 'appearance-player-forest-rose');
      await stack.api('player_stop').catch(() => undefined);
    }));

  it('every theme draws the home screen and the library without a script error, with its own background', () =>
    withPage(async (page) => {
      const accentFor = ['violet', 'amber', 'cyan', 'rose', 'emerald', 'orange', 'sky', 'fuchsia', 'lime', 'custom'];
      for (const [i, theme] of FIXTURE.themes.entries()) {
        await setColours({ theme, accent: accentFor[i], customBackground: '#0a1020', customAccent: '#14b8a6' });
        await goto(page, '/');
        await page.reload();
        await page.locator('nav.rail').waitFor();
        await page.locator('.poster, .hero, .lib-head').first().waitFor({ timeout: 15_000 });
        assert.equal(await htmlAttr(page, 'data-theme'), theme);
        const v = await readVars(page);
        assertReadable(v, `home, ${theme}`);
        await drawn(page.locator('body'), 'backgroundColor', asColour(v, '--bg'), `the page in ${theme}`);
        await page.waitForLoadState('networkidle');
        await shot(page, `home-${theme}`);
        await goto(page, '/library');
        await page.locator('.lib-head').first().waitFor();
        await page.waitForLoadState('networkidle');
        await shot(page, `library-${theme}`);
      }
      await setColours();
    }));
});

describe('closing the application and opening it again', () => {
  it('keeps the colours: the engine hands them to a page that remembers nothing', async () => {
    await setColours({ theme: 'ocean', accent: 'orange' });
    const demo = stack.demo;
    await stack.stop({ keep: true });
    stack = await startStack({ ...PORTS, demo });
    assert.deepEqual(await savedColours(), { ...DEFAULTS, theme: 'ocean', accent: 'orange' }, 'the engine kept them on disk');
    await withPage(async (page) => {
      await goto(page, '/');
      await page.reload();
      await page.locator('nav.rail').waitFor();
      assert.equal(await htmlAttr(page, 'data-theme'), 'ocean');
      assert.equal(await htmlAttr(page, 'data-accent'), 'orange');
      const v = await readVars(page);
      assertReadable(v, 'Ocean with orange');
      assert.notEqual(v['--bg'], '#08080e');
      assert.equal((await rememberedPalette(page)).theme, 'ocean', 'and the page remembers them again for the next start');
      await openAppearance(page);
      assert.deepEqual(await chosen(page), { theme: 'ocean', accent: 'orange' });
    });
    await setColours();
  });
});
