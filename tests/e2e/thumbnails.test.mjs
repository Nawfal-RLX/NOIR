// Episode thumbnails, the way the bug report showed them: ten episode files, a provider that lists
// pictures for only five of them, and some of those pictures that cannot be fetched.
//
// What must hold:
//   * an episode without a picture of its own shows the show's art (marked as a stand-in), never a
//     broken-image symbol and never an empty stripe;
//   * a picture that fails does not touch the others, and the engine says why it failed;
//   * a picture that can be had again takes the place of the stand-in, without reloading the page;
//   * "Fill in from TMDB" (off until the person asks) gives the unlisted episodes their own titles and
//     pictures, and leaves the pictures that worked, and their episodes, exactly as they were.
//
// Episodes 1-3 have their pictures; 4 and 5 are listed but their pictures are held back at the
// provider; 6-10 are on disk but not listed. (AniList lists 5 of the show's 12.)
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { ANILIST, extraCatalog, extraLibrary, HELD_BACK, LISTED_STILLS, SHOW, TMDB_TITLES } from '../fixtures/thumbnails.mjs';
import { launchBrowser, newPage, setUpLibrary, startStack, waitFor } from './harness.mjs';

let stack;
let browser;
let scratch;
let show;

/** Tells the mock which pictures to hold back, and how. */
const hold = (files, status = 404) =>
  fetch(`${stack.mock}/__mock/images`, { method: 'POST', body: JSON.stringify({ withhold: files, status }) }).then((r) => r.json());
const imageHits = async () => (await fetch(`${stack.mock}/__mock/stats`).then((r) => r.json())).images;
const onDisk = async () =>
  (await stack.api('media_episodes', { id: show.id })).filter((e) => e.available).sort((a, b) => a.number - b.number);
const failures = async () => (await stack.api('cache_stats')).artworkFailures;
const failureCount = async (kind) => (await failures()).find((f) => f.kind === kind)?.count ?? 0;
const stillKey = async (number) => (await onDisk()).find((e) => e.number === number).still;
/** The engine only tries a picture when something asks for it (the prefetcher aside); this is the asking. */
const ask = async (key) => (await fetch(`${stack.base}/art/${key}`)).status;

/** What each episode row shows: whose picture it is, whether the browser really drew it, and the title. */
const rows = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll('.ep')].map((li) => {
      const art = li.querySelector('.ep__still .art');
      const img = art?.querySelector('img');
      return {
        id: li.id,
        number: li.querySelector('.ep__num')?.textContent?.trim(),
        title: li.querySelector('.ep__title')?.textContent?.trim(),
        shown: art?.getAttribute('data-shown') ?? null,
        state: art?.getAttribute('data-state') ?? null,
        drawn: Boolean(img && img.complete && img.naturalWidth > 0),
        broken: Boolean(img && img.complete && img.naturalWidth === 0),
      };
    }),
  );
const numbered = (list, n) => list.find((r) => r.number === `E${String(n).padStart(2, '0')}`);
/** Waits until `ready(rows)` holds for what the page shows; a timeout says what the page did show. */
const pageShows = async (page, ready, { timeout = 40_000, label }) => {
  try {
    return await waitFor(
      async () => {
        const list = await rows(page);
        return ready(list) ? list : null;
      },
      { timeout, interval: 250, label },
    );
  } catch (e) {
    const list = await rows(page).catch(() => []);
    throw new Error(`${e.message}\n${list.map((r) => `${r.number} "${r.title}" ${r.shown}/${r.state} drawn=${r.drawn}`).join('\n')}`);
  }
};
const settled = (page, count) =>
  pageShows(page, (list) => list.length === count && list.every((r) => r.state === 'ready'), { label: `${count} episodes to show a picture` });

/** The page reported nothing but the browser's own note about a picture that could not be had. */
const quiet = (page) => {
  const unexpected = page.problems.filter((p) => !/Failed to load resource/.test(p));
  assert.deepEqual(unexpected, [], 'the page reported no script errors');
};

/** A page tall enough to show every row, so that the lazy loading of the pictures has nothing to wait for. */
const open = async (route) => {
  const page = await newPage(browser, { width: 1366, height: 2600 });
  await page.goto(`${stack.base}/#${route}`);
  return page;
};

before(async () => {
  scratch = mkdtempSync(path.join(tmpdir(), 'noir-thumbs-'));
  const catalogFile = path.join(scratch, 'extra-catalog.json');
  writeFileSync(catalogFile, JSON.stringify(extraCatalog()));
  process.env.MOCK_CATALOG_EXTRA = catalogFile;
  stack = await startStack({ port: 5198, mockPort: 4198 });
  browser = await launchBrowser();
  // two of the listed pictures do not exist at the provider (yet), from the very beginning
  await hold(HELD_BACK);

  const clips = ensureClips(path.join(stack.demo, 'clips'));
  for (const entry of extraLibrary()) {
    for (const rel of entry.files) writeVideo(clips, path.join(stack.library, entry.folder, rel));
  }
  await setUpLibrary(stack);

  show = await waitFor(
    async () => {
      const page = await stack.api('library_list', { query: { search: SHOW, limit: 5 } });
      const m = page.items[0];
      return m && m.metadataState === 'matched' ? m : null;
    },
    { timeout: 90_000, interval: 500, label: `${SHOW} to be found and matched` },
  );
  // the provider's episode list arrives after the match, and the pictures that can be had are fetched in the background
  await waitFor(async () => (await onDisk()).filter((e) => e.title).length >= 5, { timeout: 90_000, interval: 500, label: "the provider's episode names" });
  await waitFor(async () => (await stack.api('cache_stats')).artworkFiles >= 5, { timeout: 60_000, interval: 500, label: 'the pictures to be cached' });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

describe('episodes of a show the provider lists only in part', () => {
  it('has the ten files the test made, five of them with a picture of their own', async () => {
    const list = await onDisk();
    assert.equal(list.length, 10);
    assert.deepEqual(
      list.map((e) => Boolean(e.still)),
      [true, true, true, true, true, false, false, false, false, false],
      'AniList listed the first five',
    );
    assert.ok(list.slice(5).every((e) => e.metadataSource == null && !e.title), 'nothing was made up for the others');
  });

  it("shows the show's own art for an episode without a picture, and for one whose picture is missing, never a broken image", async () => {
    const page = await open(`/media/${show.id}`);
    try {
      await page.locator('.ep').first().waitFor();
      const list = await settled(page, 10);

      for (const n of [1, 2, 3]) assert.equal(numbered(list, n).shown, 'own', `episode ${n} has its picture`);
      for (const n of [4, 5]) assert.equal(numbered(list, n).shown, 'stand-in', `episode ${n}: its picture is missing at the provider`);
      for (const n of [6, 7, 8, 9, 10]) assert.equal(numbered(list, n).shown, 'stand-in', `episode ${n} was never listed`);
      assert.ok(list.every((r) => r.drawn && !r.broken), 'every row shows a picture the browser really drew');
      for (const n of [6, 7, 8, 9, 10]) assert.equal(numbered(list, n).title, `Episode ${String(n).padStart(2, '0')}`, 'with the plain name, as before');
      for (const n of [1, 2, 3, 4, 5]) assert.match(numbered(list, n).title, /The Lamp Is Lit/);

      // the notice says what is missing and offers the way to fill it (off until the person says so)
      const notice = page.locator('.banner', { hasText: 'AniList has no details for' });
      await notice.waitFor();
      assert.match(await notice.innerText(), /episodes 6[–-]10/);
      await notice.getByRole('button', { name: 'Fill in from TMDB' }).waitFor();
      assert.equal((await stack.api('settings_get')).metadata.animeEpisodeFallback, false, 'TMDB is not asked for episodes until the person says so');
      quiet(page);
    } finally {
      await page.context().close();
    }
  });

  it('keeps the other pictures working when some cannot be fetched, and says why they could not', async () => {
    await waitFor(async () => (await failureCount('http_error')) === 2, { timeout: 30_000, label: 'the two failed pictures to be recorded' });
    const key4 = await stillKey(4);
    const key5 = await stillKey(5);
    for (const key of [key4, key5]) {
      const report = await stack.api('artwork_report', { key });
      assert.equal(report.verdict, 'failed');
      assert.match(report.detail, /^http_error/);
    }

    // what the interface is told: a refusal it may ask about again (the browser must not keep it) ...
    const refused = await fetch(`${stack.base}/art/${key5}`);
    assert.ok([404, 503].includes(refused.status), `status ${refused.status}`);
    assert.equal(refused.headers.get('cache-control'), 'no-store');
    // ... and the pictures that are fine, kept for good
    for (const n of [1, 2, 3]) {
      const good = await fetch(`${stack.base}/art/${await stillKey(n)}`);
      assert.equal(good.status, 200);
      assert.match(good.headers.get('content-type') ?? '', /^image\//);
      assert.match(good.headers.get('cache-control') ?? '', /immutable/);
      assert.ok((await good.arrayBuffer()).byteLength > 100);
    }
  });

  it('tells apart a server that has no picture from one that sent something else', async () => {
    await hold(HELD_BACK, 'html');
    await stack.api('artwork_retry');
    for (const n of [4, 5]) await ask(await stillKey(n)); // asking is what makes the engine try
    await waitFor(async () => (await failureCount('not_an_image')) === 2, { timeout: 30_000, label: 'two pages that are not pictures to be recorded' });
    assert.equal(await failureCount('http_error'), 0, 'the earlier reason was replaced, not piled up');
    const report = await stack.api('artwork_report', { key: await stillKey(4) });
    assert.equal(report.verdict, 'failed');
    assert.match(report.detail, /^not_an_image/);
  });

  it('lists the failed pictures in Settings, with the reason, and gets them with "Try again now"', async () => {
    // back to a server that has no such picture
    await hold(HELD_BACK, 404);
    await stack.api('artwork_retry');
    for (const n of [4, 5]) await ask(await stillKey(n));
    await waitFor(async () => (await failureCount('http_error')) === 2, { timeout: 30_000, label: 'the failures to be recorded again' });

    const page = await open('/settings/storage');
    try {
      const row = page.locator('.setting-row', { hasText: 'could not be fetched' });
      await row.waitFor({ timeout: 20_000 });
      assert.match(await row.innerText(), /2 pictures could not be fetched/);
      assert.match(await row.innerText(), /2 because the server has no such image/);
      // episode 4's picture is there at the provider now; episode 5's still is not
      await hold([HELD_BACK[1]]);
      await row.getByRole('button', { name: 'Try again now' }).click();
      await page.locator('.toast', { hasText: 'Trying again' }).waitFor();
      await waitFor(async () => (await failureCount('http_error')) === 1, { timeout: 60_000, interval: 500, label: 'the one that can be had to be fetched' });
      await page.locator('.setting-row', { hasText: '1 picture could not be fetched' }).waitFor({ timeout: 15_000 });
      quiet(page);
    } finally {
      await page.context().close();
    }

    // the page shows it, with the others as they were
    const page2 = await open(`/media/${show.id}`);
    try {
      await page2.locator('.ep').first().waitFor();
      const list = await settled(page2, 10);
      for (const n of [1, 2, 3, 4]) assert.equal(numbered(list, n).shown, 'own', `episode ${n} has its picture`);
      for (const n of [5, 6, 7, 8, 9, 10]) assert.equal(numbered(list, n).shown, 'stand-in', `episode ${n} still stands in`);
      assert.ok(list.every((r) => r.drawn && !r.broken));
      quiet(page2);
    } finally {
      await page2.context().close();
    }
  });

  it('puts a picture that can be had again in the place of the stand-in, without reloading the page', async () => {
    const page = await open(`/media/${show.id}`);
    try {
      await page.locator('.ep').first().waitFor();
      const before = await settled(page, 10);
      assert.equal(numbered(before, 5).shown, 'stand-in');
      // mark the page: a reload would lose this
      await page.evaluate(() => {
        window.__noReload = true;
      });

      await hold([]);
      await stack.api('artwork_retry');
      // the window coming back to the front is one of the moments the page looks again
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await pageShows(page, (list) => numbered(list, 5)?.shown === 'own', { timeout: 30_000, label: 'episode 5 to get its picture' });

      const after = await rows(page);
      assert.ok(await page.evaluate(() => window.__noReload === true), 'the page was not reloaded');
      assert.ok(numbered(after, 5).drawn && !numbered(after, 5).broken);
      for (const n of [1, 2, 3, 4]) assert.equal(numbered(after, n).shown, 'own', `episode ${n} kept its picture`);
      for (const n of [6, 7, 8, 9, 10]) assert.equal(numbered(after, n).shown, 'stand-in', `episode ${n} still stands in`);
      assert.equal((await stack.api('cache_stats')).artworkFailed, 0, 'nothing is left that failed');
      quiet(page);
    } finally {
      await page.context().close();
    }
  });
});

describe('Fill in from TMDB', () => {
  it('gives the unlisted episodes their titles and pictures, and leaves the rest as it was', async () => {
    const before = await onDisk();
    const hitsBefore = await imageHits();
    const stillsBefore = before.slice(0, 5).map((e) => e.still);
    const titlesBefore = before.slice(0, 5).map((e) => e.title);

    const page = await open(`/media/${show.id}`);
    try {
      await page.locator('.ep').first().waitFor();
      await settled(page, 10);
      const notice = page.locator('.banner', { hasText: 'AniList has no details for' });
      await notice.getByRole('button', { name: 'Fill in from TMDB' }).click();

      // the engine asks TMDB for the episodes and attaches what lines up
      const filled = await waitFor(
        async () => {
          const list = await onDisk();
          return list.slice(5).every((e) => e.metadataSource === 'tmdb-fallback' && e.still) ? list : null;
        },
        { timeout: 90_000, interval: 500, label: 'the unlisted episodes to be filled in' },
      );
      assert.equal((await stack.api('settings_get')).metadata.animeEpisodeFallback, true, "it is the person's choice, and it is saved");
      assert.deepEqual(filled.slice(5).map((e) => e.title), TMDB_TITLES.slice(5, 10));
      assert.deepEqual(filled.slice(0, 5).map((e) => e.still), stillsBefore, 'the pictures of the first five are the same ones');
      assert.deepEqual(filled.slice(0, 5).map((e) => e.title), titlesBefore, 'and so are their names');
      assert.ok(filled.slice(0, 5).every((e) => e.metadataSource !== 'tmdb-fallback'), 'AniList stays the source of what it listed');
      assert.equal(new Set(filled.map((e) => e.still)).size, 10, 'ten episodes, ten different pictures');

      // the open page picks it up by itself: the five episodes on disk, and the two TMDB lists that are not on disk (11 and 12)
      await pageShows(page, (list) => list.length === 12 && list.slice(5).every((r, i) => r.title === TMDB_TITLES[5 + i] && r.shown === 'own' && r.drawn), {
        label: 'the page to show the new titles and pictures',
      });
      const list = await rows(page);
      assert.ok(list.every((r) => !r.broken), 'nothing is broken');
      for (const n of [1, 2, 3, 4, 5]) assert.equal(numbered(list, n).shown, 'own', `episode ${n} keeps its picture`);
      assert.equal(await page.locator('.ep', { hasText: 'Not on your disk' }).count(), 2, 'the two episodes TMDB lists beyond the files are marked as not on disk');
      assert.equal(await page.locator('.banner', { hasText: 'AniList has no details for' }).count(), 0, 'the notice has done its job');
      await page.locator(`#ep-${filled[7].id} .badge`, { hasText: 'TMDB' }).waitFor();
      quiet(page);
    } finally {
      await page.context().close();
    }

    // the pictures that worked were not fetched again for the refresh
    const hitsAfter = await imageHits();
    for (const file of LISTED_STILLS.slice(0, 3).map(ANILIST)) {
      assert.equal(hitsBefore[file], 1, `${file} was fetched once`);
      assert.equal(hitsAfter[file], 1, `${file} came from the cache for the refresh`);
    }
  });
});
