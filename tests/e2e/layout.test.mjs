// Long titles, in every place a title is shown.
//
// The library holds titles far longer than any poster (a three-part episode name like the ones the
// streaming sites use, a single 135-letter word, Arabic, Japanese and Latin in one line), and the
// pages that show them are visited at five window widths. In each, the text must stay inside the
// tile it belongs to and inside the window, cut-off text must say so and be readable in full, the
// pictures of a list must be one size, and the page must not scroll sideways
// (tests/e2e/layoutAudit.mjs says exactly what is checked).
//
// SHOTS=<folder> also writes a screenshot of every page and width.
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { extraCatalog, extraLibrary, TITLES } from '../fixtures/long-titles.mjs';
import { auditPage } from './layoutAudit.mjs';
import { launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

const WIDTHS = [1440, 1100, 860, 640, 420];
const HEIGHT = 900;
const SHOTS = process.env.SHOTS ? path.resolve(process.env.SHOTS) : null;

let stack;
let browser;
let scratch;
/** title key -> media card */
const media = {};

before(async () => {
  scratch = mkdtempSync(path.join(tmpdir(), 'noir-layout-'));
  const catalogFile = path.join(scratch, 'extra-catalog.json');
  writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
  process.env.MOCK_CATALOG_EXTRA = catalogFile;
  stack = await startStack({ port: 5197, mockPort: 4197 });
  browser = await launchBrowser();
  const clips = ensureClips(path.join(stack.demo, 'clips'));
  for (const entry of extraLibrary()) {
    for (const rel of entry.files) writeVideo(clips, path.join(stack.library, entry.folder, rel));
  }
  await setUpLibrary(stack);

  const find = async (key, search) => {
    const found = await waitFor(
      async () => {
        const page = await stack.api('library_list', { query: { search, limit: 5 } });
        const m = page.items[0];
        return m && m.metadataState === 'matched' ? m : null;
      },
      { timeout: 90_000, interval: 500, label: `"${search}" to be found and matched` },
    );
    media[key] = found;
  };
  await find('anime', 'Remarkably Unhurried Chronicles');
  await find('unspaced', 'Pneumonoultramicroscopicsilicovolcanoconiosis');
  await find('movie', 'Quietly Magnificent Film');
  await find('series', 'Everything Everywhere All the Time');
  await find('arabic', 'رحلة');

  // the episode details arrive after the match
  await waitFor(
    async () => {
      const eps = await stack.api('media_episodes', { id: media.series.id });
      return eps.some((e) => e.title && e.title.includes('Pneumono'));
    },
    { timeout: 90_000, interval: 500, label: 'the episode names of the long series' },
  );

  // a favourite and a half-watched episode of each, so that every page has something to show
  for (const m of Object.values(media)) await stack.api('media_favorite', { id: m.id, favorite: true });
  for (const key of ['anime', 'series', 'movie', 'arabic']) {
    const eps = (await stack.api('media_episodes', { id: media[key].id })).filter((e) => e.available).sort((a, b) => a.season - b.season || a.number - b.number);
    await stack.api('player_open', { episodeId: eps[0].id });
    await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
    await stack.api('player_command', { command: { type: 'seekPercent', percent: 40 } });
    await sleep(1500);
    await stack.api('player_stop');
    media[key].firstEpisode = eps[0].id;
  }
  // something to be discovered: a folder that appears while the application is open.
  // (A new quiet period makes the engine start a fresh watcher, so the settings go in first and the
  // watcher gets a moment to be in place; a scan would import the folder instead of leaving it
  // waiting. Should the first file still be missed, another one into the same folder is the retry.)
  await stack.api('settings_update', { patch: { library: { autoImport: false }, performance: { watcherDebounceMs: 250, fileStableMs: 500 } } });
  await sleep(2500);
  const folder = 'Another Spectacularly Overlong Title That Nobody Could Possibly Fit On A Poster Without Cutting It Short,series';
  let episode = 0;
  await waitFor(
    async () => {
      if ((await stack.api('discoveries_list')).length > 0) return true;
      episode += 1;
      const n = String(episode).padStart(2, '0');
      writeVideo(clips, path.join(stack.library, folder, 'Season 1', `Another Spectacularly Overlong Title S01E${n}.mkv`));
      await sleep(8000);
      return (await stack.api('discoveries_list')).length > 0;
    },
    { timeout: 90_000, interval: 500, label: 'the new folder to be discovered' },
  );
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

const PAGES = () => [
  ['home', '/'],
  ['library', '/library'],
  ['movies', '/movies'],
  ['series', '/series'],
  ['anime', '/anime'],
  ['recent', '/recent'],
  ['favorites', '/favorites'],
  ['continue', '/continue'],
  ['search', `/search?q=${encodeURIComponent('Everything')}`],
  ['discoveries', '/discoveries'],
  ['details-anime', `/media/${media.anime.id}`],
  ['details-unspaced', `/media/${media.unspaced.id}`],
  ['details-movie', `/media/${media.movie.id}`],
  ['details-series', `/media/${media.series.id}`],
  ['details-arabic', `/media/${media.arabic.id}`],
  ['anime-movies', '/anime-movies'],
  ...['library', 'updates', 'metadata', 'playback', 'notifications', 'appearance', 'storage', 'advanced'].map((tab) => [`settings-${tab}`, `/settings/${tab}`]),
];

/** Lets the page settle: data loaded, images asked for, fonts applied. */
async function settle(page) {
  await page.waitForLoadState('networkidle').catch(() => undefined);
  await page.evaluate(() => document.fonts?.ready).catch(() => undefined);
  await sleep(250);
}

describe('long titles', () => {
  for (const width of WIDTHS) {
    it(`stay inside their cards at ${width}px wide`, async () => {
      const page = await newPage(browser, { width, height: HEIGHT });
      const failures = [];
      try {
        for (const [name, route] of PAGES()) {
          await page.goto(`${stack.base}/#${route}`);
          await settle(page);
          if (SHOTS) {
            mkdirSync(SHOTS, { recursive: true });
            await page.screenshot({ path: path.join(SHOTS, `${name}-${width}.png`), fullPage: false });
          }
          failures.push(...(await auditPage(page, { label: `[${name} @${width}]` })));
          if (name === 'home') {
            // the featured title changes every few seconds: each of them has to fit, not just the first
            const dots = page.locator('.hero__dot');
            for (let i = 1; i < (await dots.count()); i++) {
              await dots.nth(i).click();
              await sleep(250);
              failures.push(...(await auditPage(page, { label: `[home, featured title ${i + 1} @${width}]` })));
            }
          }
        }
        // the player, with its controls showing
        await page.goto(`${stack.base}/#/watch/${media.anime.firstEpisode}`);
        await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
        await page.mouse.move(width / 2, HEIGHT / 2);
        await sleep(600);
        if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `player-${width}.png`) });
        failures.push(...(await auditPage(page, { label: `[player @${width}]` })));
        await stack.api('player_stop');

        // the search box of the top bar, with results that have long names
        await page.goto(`${stack.base}/#/`);
        await settle(page);
        const box = page.locator('.gsearch input').first();
        await box.click();
        await box.fill('Everything');
        await page.locator('.gsearch__list').waitFor({ timeout: 8000 });
        await sleep(300);
        if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `gsearch-${width}.png`) });
        failures.push(...(await auditPage(page, { label: `[search box @${width}]` })));
      } finally {
        await page.context().close();
      }
      assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
    });
  }
});

describe('dialogs and toasts that name a title', () => {
  // "Choose titles" is there once Refresh Metadata is switched on
  before(async () => {
    await stack.api('settings_update', { patch: { sync: { refreshMetadata: true } } });
  });

  for (const width of WIDTHS) {
    it(`stay inside the window at ${width}px wide`, async () => {
      const page = await newPage(browser, { width, height: HEIGHT });
      const failures = [];
      const shot = async (name) => {
        if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}-${width}.png`) });
      };
      try {
        // "Change match…": the candidates the provider offers, and the one chosen, named in the footer
        await page.goto(`${stack.base}/#/media/${media.anime.id}`);
        await settle(page);
        await page.getByRole('button', { name: 'More actions' }).click();
        await page.getByRole('menuitem', { name: /Change match/ }).click();
        const picker = page.getByRole('dialog');
        await picker.locator('.candidate').first().waitFor({ timeout: 20_000 });
        await picker.locator('.candidate').first().click();
        await sleep(400);
        await shot('match-dialog');
        failures.push(...(await auditPage(page, { label: `[match dialog @${width}]` })));
        await page.keyboard.press('Escape');

        // Settings → Updates → Refresh Metadata → Choose titles: the whole library in one list
        await page.goto(`${stack.base}/#/settings/updates`);
        await settle(page);
        await page.getByRole('button', { name: /Choose titles|Change titles/ }).click();
        await page.locator('.rd__row').first().waitFor({ timeout: 20_000 });
        await sleep(500);
        await shot('refresh-dialog');
        failures.push(...(await auditPage(page, { label: `[refresh dialog @${width}]` })));
        await page.keyboard.press('Escape');

        // "Add a folder": the folders of the library, some with names far longer than the dialog is wide
        await page.goto(`${stack.base}/#/settings/library`);
        await settle(page);
        await page.getByRole('button', { name: 'Add a folder' }).click();
        const chooser = page.getByRole('dialog');
        // the first listing puts the path of the folder it shows into the box; a path typed before it arrives is replaced by it
        const pathBox = chooser.getByLabel('Folder path');
        await waitFor(async () => (await pathBox.inputValue()) !== '', { timeout: 20_000, interval: 100, label: 'the chooser to show its first folder' });
        await pathBox.fill(stack.library);
        await chooser.getByRole('button', { name: 'Go', exact: true }).click();
        const long = chooser.locator('.chooser__row', { hasText: 'Pneumono' }).first();
        await long.waitFor({ timeout: 15_000 });
        await long.click(); // chosen: the footer says where
        await sleep(300);
        await shot('chooser-dialog');
        failures.push(...(await auditPage(page, { label: `[folder chooser @${width}]` })));
        await long.dblclick(); // opened: the breadcrumbs carry the long name
        await sleep(500);
        await shot('chooser-dialog-inside');
        failures.push(...(await auditPage(page, { label: `[folder chooser, inside @${width}]` })));
        await page.keyboard.press('Escape');

        // "Review details" of a folder with a very long name
        await page.goto(`${stack.base}/#/discoveries`);
        await settle(page);
        await page.getByRole('button', { name: 'Review details' }).first().click();
        await page.getByRole('dialog').waitFor();
        await sleep(500);
        await shot('discovery-dialog');
        failures.push(...(await auditPage(page, { label: `[discovery dialog @${width}]` })));
        await page.keyboard.press('Escape');
      } finally {
        await page.context().close();
      }
      assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
    });
  }

  // last of all: it takes the discovery off the list (and the test puts it back between the two widths)
  it('show a toast that names a very long title without leaving the window', async () => {
    const failures = [];
    for (const width of [WIDTHS[WIDTHS.length - 1], WIDTHS[0]]) {
      const page = await newPage(browser, { width, height: HEIGHT });
      try {
        await page.goto(`${stack.base}/#/discoveries`);
        await settle(page);
        await page.getByRole('button', { name: 'Ignore', exact: true }).first().click();
        await page.locator('.toast', { hasText: 'Ignoring' }).first().waitFor({ timeout: 10_000 });
        await sleep(400);
        if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `toast-${width}.png`) });
        failures.push(...(await auditPage(page, { label: `[toast @${width}]` })));
      } finally {
        await page.context().close();
      }
      for (const item of await stack.api('ignored_list')) await stack.api('ignored_restore', { id: item.id });
      await waitFor(async () => (await stack.api('discoveries_list', { state: 'pending' })).length > 0, { timeout: 30_000, label: 'the discovery to be offered again' });
    }
    assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
  });
});

describe('the titles themselves', () => {
  it('are the long ones the audit needs (a guard against the fixtures quietly changing)', () => {
    assert.ok(media.anime.title.length > 80, media.anime.title);
    assert.ok(media.unspaced.title.length > 100 && !/\s/.test(media.unspaced.title), media.unspaced.title);
    assert.ok(media.movie.title.length > 100, media.movie.title);
    assert.ok(TITLES.series.episodes.some((n) => n.length > 100 && !/\s/.test(n)));
  });
});

describe('the audit itself', () => {
  // The lettering on the stand-in of a picture is let off being read in full only when the page prints the same words
  // in full somewhere else. These pages are made by hand so that the rule is shown to let off exactly that and no more.
  const TITLE = 'The Remarkably Unhurried Chronicles of the Academy for Misplaced Ambitions and Other Delays '.repeat(2).trim();
  const standIn = (aria = 'aria-hidden="true"') =>
    `<div style="width:180px;height:100px;overflow:hidden"><div ${aria} style="width:180px;height:100px;overflow:hidden">` +
    `<span style="display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;overflow-wrap:anywhere;font:16px sans-serif">${TITLE}</span></div></div>`;
  const check = async (html) => {
    const page = await newPage(browser, { width: 800, height: 600 });
    try {
      await page.setContent(`<!doctype html><body style="margin:0">${html}</body>`);
      return await auditPage(page, { label: '[hand-made page]' });
    } finally {
      await page.context().close();
    }
  };

  it('lets the lettering of a stand-in off when the page prints the title in full beside it', async () => {
    assert.deepEqual(await check(`${standIn()}<h1 style="font:16px sans-serif">${TITLE}</h1>`), []);
  });

  it('still reports it when the title is printed nowhere else', async () => {
    const found = await check(standIn());
    assert.equal(found.length, 1, found.join('\n'));
    assert.match(found[0], /cut off and cannot be read in full/);
  });

  it('does not take a second piece of decoration for the title printed in full', async () => {
    const found = await check(standIn() + standIn());
    assert.equal(found.length, 2, found.join('\n'));
  });

  it('counts only the lines of a clamped box that are shown when it asks whether text is cut off sideways', async () => {
    const box = (text) =>
      `<div style="width:180px"><span title="${text}" style="display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;overflow-wrap:normal;font:16px sans-serif">${text}</span></div>`;
    const wide = 'unbreakable'.repeat(8);
    // a line that is shown and sticks out is cut off sideways, and a clamp has no ellipsis for that
    const out = await check(box(`first ${wide}`));
    assert.equal(out.length, 1, out.join('\n'));
    assert.match(out[0], /cut off without an ellipsis/);
    // a line that is not shown does not count (the box is cut off at its foot, and has its tooltip for that)
    const hidden = await check(box(`${'x'.repeat(14)} ${'y'.repeat(14)} ${wide}`));
    assert.deepEqual(hidden, []);
  });

  it('reports text that is written over other text', async () => {
    const found = await check(
      '<p style="font:16px sans-serif;margin:0">The first line of a paragraph that goes on for a while</p>' +
        '<span style="position:absolute;left:40px;top:2px;font:16px sans-serif">written over it</span>',
    );
    assert.equal(found.length, 1, found.join('\n'));
    assert.match(found[0], /other text written over it/);
  });

  it('is not put off by text that stands next to or under other text', async () => {
    const found = await check(
      '<h1 style="font:700 34px/1 sans-serif;margin:0 0 6px">A title set tight</h1>' +
        '<p style="font:14px sans-serif;margin:0">Its line below</p>' +
        '<div style="display:flex;gap:8px;font:14px sans-serif"><b>Label</b><span>and its value</span><i>and a note</i></div>',
    );
    assert.deepEqual(found, []);
  });

  it('lets a dialog lie over the page, and lets decoration lie over text', async () => {
    const page = '<p style="font:16px sans-serif;margin:0">Text of the page that a dialog is drawn over</p>';
    const dialog = '<div role="dialog" style="position:fixed;left:20px;top:0;padding:4px;background:#000;color:#fff;font:16px sans-serif">Text of the dialog</div>';
    const decoration = '<span aria-hidden="true" style="position:absolute;left:30px;top:0;font:16px sans-serif">lettering of a stand-in</span>';
    assert.deepEqual(await check(page + dialog), []);
    assert.deepEqual(await check(page + decoration), []);
  });

  it('does not let anything but decoration off', async () => {
    // the same lettering, but part of the page's text (not aria-hidden), is a title that is cut short: it needs its tooltip
    const found = await check(`${standIn('')}<h1 style="font:16px sans-serif">${TITLE}</h1>`);
    assert.equal(found.length, 1, found.join('\n'));
    assert.match(found[0], /cut off and cannot be read in full/);
  });
});

describe('a card with a long title, reached with the keyboard', () => {
  // A card that has the keyboard focus shows its whole title in a note (the pointer has `title`). The note has to be
  // on top of whatever lies below the card and must not be cut off by the box the card sits in (a shelf that scrolls
  // sideways, a row of the virtual grid), or the cut-off text could not be read after all.
  const CASES = [
    ['the library grid', '/library', '.vgrid .poster'],
    ['a shelf on Home', '/', '.shelf .poster'],
    ['Continue watching', '/continue', '.continue__link'],
    ['search results', `/search?q=${encodeURIComponent('the')}`, '.search-grid .poster'],
  ];
  for (const [name, route, selector] of CASES) {
    it(`shows the whole title, uncut and on top: ${name}`, async () => {
      const page = await newPage(browser, { width: 1100, height: HEIGHT });
      try {
        await page.goto(`${stack.base}/#${route}`);
        await settle(page);
        // the note takes part in hit testing, so that "on top" and "not cut off" can be asked of the page
        await page.addStyleTag({ content: '.has-full:focus-visible::after { pointer-events: auto !important; }' });
        await page.keyboard.press('Tab'); // keyboard use: :focus-visible applies to what is focused next
        const cards = page.locator(selector);
        const count = await cards.count();
        assert.ok(count >= 3, `${count} cards for ${selector}`);
        const seen = [];
        for (let i = 0; i < Math.min(count, 8); i++) {
          const card = cards.nth(i);
          await card.focus();
          await card.evaluate((el) => el.scrollIntoView({ block: 'center', inline: 'nearest' }));
          await sleep(200);
          seen.push(
            await card.evaluate((el) => {
              const b = el.getBoundingClientRect();
              const note = getComputedStyle(el, '::after');
              const shown = note.content !== 'none' && note.content !== 'normal';
              // where the note is: the page reports the used position and size of the box (it lies in the card)
              const top = b.top + parseFloat(note.top);
              const height = parseFloat(note.height);
              const x = b.left + parseFloat(note.left) + parseFloat(note.width) / 2;
              // its first line, its middle and its last line must all be the note (which is the card's) and nothing else
              const hits = [top + 8, top + height / 2, top + height - 8].map((y) => document.elementFromPoint(x, y));
              return {
                title: (el.getAttribute('data-full') ?? '').slice(0, 36),
                focused: document.activeElement === el,
                noteShown: shown,
                noteHeight: Math.round(height),
                onTop: shown && hits.every((h) => h === el),
                hit: hits.map((h) => (h ? `${h.tagName.toLowerCase()}.${String(h.className).split(' ')[0]}` : null)),
              };
            }),
          );
        }
        const bad = seen.filter((r) => !(r.focused && r.noteShown && r.onTop));
        assert.deepEqual(bad, [], `${name}: ${bad.length} of ${seen.length} notes are cut off or covered\n${JSON.stringify(seen, null, 1)}`);
      } finally {
        await page.context().close();
      }
    });
  }
});

describe('a picture that does not arrive', () => {
  // Until its picture has come, a card shows a stand-in with the title in lettering of its own (cut short there when it
  // is long: the page prints it in full beside it, or the card carries it). Whether a picture has arrived when a page
  // is looked at is a matter of timing, so the stand-in is looked at on purpose too: every picture is refused.
  // (This goes last: a refused picture is reported to the engine as one that could not be shown.)
  const NAMES = ['home', 'library', 'continue', 'search', 'details-anime', 'details-unspaced', 'details-series', 'details-arabic', 'details-movie'];
  // the pages whose cards letter the title on the stand-in (a wide card of Home or Continue watching shows none: it is a
  // backdrop, and the title is printed under it)
  const LETTERED = ['library', 'search', 'details-anime', 'details-unspaced', 'details-series', 'details-arabic', 'details-movie'];
  for (const width of [1440, 860, 420]) {
    it(`keeps the long titles of the stand-ins inside their cards at ${width}px wide`, async () => {
      const page = await newPage(browser, { width, height: HEIGHT });
      await page.route('**/art/**', (route) => route.abort());
      const failures = [];
      try {
        for (const [name, route] of PAGES().filter(([n]) => NAMES.includes(n))) {
          await page.goto(`${stack.base}/#${route}`);
          await settle(page);
          const standIns = await page.locator('.art__card-title').count();
          if (LETTERED.includes(name)) assert.ok(standIns > 0, `${name}: no stand-in lettering on show, so nothing was looked at`);
          if (SHOTS) {
            mkdirSync(SHOTS, { recursive: true });
            await page.screenshot({ path: path.join(SHOTS, `no-pictures-${name}-${width}.png`) });
          }
          failures.push(...(await auditPage(page, { label: `[${name}, no pictures @${width}]` })));
        }
      } finally {
        await page.context().close();
      }
      assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
    });
  }
});
