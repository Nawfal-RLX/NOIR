// NOIR closed with the network on and opened again with the network gone. What it already knows
// (titles, details, artwork, favorites, what was watched) keeps working; nothing new is invented;
// new files are still noticed and added, and their details wait for the network. The first run uses
// the mock providers. The second run has no providers at all, so every request is refused the way a
// missing network would refuse it, on the very same data.
import assert from 'node:assert/strict';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { episodesOf, launchBrowser, newPage, setUpLibrary, sleep, startStack, waitFor } from './harness.mjs';

let stack;
let browser;
let clips;
/** What the first (online) run learned, to compare against what the second (offline) run shows. */
const known = {};

before(async () => {
  const online = await startStack({ port: 5197, mockPort: 4197 });
  try {
    await setUpLibrary(online);
    await waitFor(async () => (await online.api('metadata_status')).pending === 0, { timeout: 90_000, label: 'matching to finish' });

    // a short time of use while connected: artwork lands on disk, the person marks things
    const items = (await online.api('library_list', { query: { limit: 100 } })).items;
    let artwork = 0;
    for (const m of items) {
      for (const key of [m.poster, m.backdrop].filter(Boolean)) {
        const response = await fetch(`${online.base}/art/${key}`);
        if (response.ok) artwork += 1;
      }
    }
    assert.ok(artwork > 0, 'some artwork was saved while online');

    const glass = (await episodesOf(online, 'Glass Harbor')).media;
    const details = await online.api('media_details', { id: glass.id });
    assert.ok(details.description, 'a title was matched and described while online');
    known.glass = { id: glass.id, description: details.description, poster: details.poster };
    known.total = (await online.api('library_counts')).all;

    const cart = await episodesOf(online, 'Cartographers');
    await online.api('media_favorite', { id: cart.media.id, favorite: true });
    await online.api('episode_watched', { id: cart.episodes[0].id, watched: true });
    known.cart = { id: cart.media.id, episodeId: cart.episodes[0].id };
  } catch (e) {
    await online.stop();
    throw e;
  }
  await online.stop({ keep: true });

  // opened again, with no providers anywhere
  stack = await startStack({ port: 5199, mockPort: 4199, args: ['--no-mock'], demo: online.demo });
  browser = await launchBrowser();
  clips = ensureClips(path.join(stack.demo, 'clips'));
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

const EXPECTED = [/Failed to load resource/];

async function withPage(run) {
  const page = await newPage(browser);
  try {
    await run(page);
    const problems = page.problems.filter((p) => !EXPECTED.some((re) => re.test(p)));
    assert.deepEqual(problems, [], 'the page reported no script errors');
  } finally {
    await page.context().close();
  }
}

const goto = (page, hash) => page.goto(`${stack.base}/#${hash}`);
const text = (locator) => locator.innerText({ timeout: 3000 });

describe('opened again with no network', () => {
  it('finds out by itself that it is offline, and says so quietly', () =>
    withPage(async (page) => {
      await waitFor(async () => (await stack.api('connectivity_get')).online === false, { timeout: 30_000, label: 'the engine to notice it is offline' });
      await goto(page, '/');
      const chip = page.locator('.status-chip--offline');
      await chip.waitFor();
      assert.match(await text(chip), /Offline/);
      assert.equal(await page.getByRole('dialog').count(), 0, 'no dialog got in the way');
      await chip.click();
      await page.getByText('You are offline').waitFor();
      await page.getByRole('button', { name: 'Try again' }).click();
      // the question is asked again, and the answer is the same
      await waitFor(async () => (await stack.api('connectivity_get')).online === false, { timeout: 15_000, label: 'the answer to be "still offline"' });
      await chip.waitFor();
    }));

  it('keeps the shelves of the home page, and offers no trending titles it cannot fetch', () =>
    withPage(async (page) => {
      await goto(page, '/');
      await page.getByRole('heading', { name: 'Recently added' }).waitFor();
      await sleep(1500);
      assert.equal(await page.getByRole('heading', { name: 'Trending now' }).count(), 0);
      await page.getByRole('region', { name: 'Continue watching' }).or(page.getByRole('heading', { name: 'Favorites', exact: true })).first().waitFor();
    }));

  it('lists the whole library, with the artwork that was saved', () =>
    withPage(async (page) => {
      await goto(page, '/library');
      await waitFor(async () => (await text(page.locator('.lib-head__title .num'))) === `${known.total} titles`, { label: 'every title' });
      const loaded = () =>
        page.evaluate(() => [...document.querySelectorAll('a.poster img')].filter((i) => i.complete && i.naturalWidth > 0).length);
      await waitFor(async () => (await loaded()) > 0, { label: 'saved posters to show' });
    }));

  it('shows the details that were saved, and plays a film', () =>
    withPage(async (page) => {
      await goto(page, `/media/${known.glass.id}`);
      await page.getByRole('heading', { name: 'The Glass Harbor', level: 1 }).waitFor();
      await page.getByText(known.glass.description.slice(0, 40)).first().waitFor();
      assert.equal(await page.getByText('Details will load when you are back online').count(), 0, 'nothing is waiting for a matched title');
      await page.locator('.dhead__actions a.btn--primary').click();
      await page.waitForURL(/#\/watch\/\d+$/);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
      await stack.api('player_stop');
    }));

  it('keeps what the person did: favorites and watched marks survive closing the application', () =>
    withPage(async (page) => {
      const details = await stack.api('media_details', { id: known.cart.id });
      assert.equal(details.favorite, true);
      const episodes = await stack.api('media_episodes', { id: known.cart.id });
      assert.equal(episodes.find((e) => e.id === known.cart.episodeId).progress.watched, true);
      await goto(page, '/favorites');
      await page.getByRole('link', { name: /^The Cartographers/ }).first().waitFor();
    }));

  it('does not dress up a title that was never found', () =>
    withPage(async (page) => {
      await goto(page, '/library');
      const card = page.getByRole('link', { name: /^Zzyzx Quarry/ }).first();
      await card.waitFor();
      assert.equal(await card.locator('img').count(), 0, 'no artwork was made up');
      await card.locator('.art__card').waitFor();
    }));

  it('still notices new files and adds them, and their details wait for the network', () =>
    withPage(async (page) => {
      await stack.api('settings_update', {
        patch: { library: { autoImport: false }, performance: { watcherDebounceMs: 250, fileStableMs: 500 }, notifications: { enabled: true } },
      });
      const before = (await stack.api('library_counts')).all;
      await goto(page, '/');
      writeVideo(clips, path.join(stack.library, 'Offline Arrival,series', 'Season 1', 'Offline Arrival S01E01.mkv'));
      const toast = page.locator('.toast', { hasText: 'Offline Arrival' });
      await toast.waitFor({ timeout: 30_000 });
      await toast.getByRole('button', { name: 'Import' }).click();
      await waitFor(async () => (await stack.api('library_counts')).all === before + 1, { label: 'the new title to be in the library' });
      const { media } = await episodesOf(stack, 'Offline Arrival');
      const details = await stack.api('media_details', { id: media.id });
      assert.equal(details.metadataState, 'pending', 'its details are waiting, not made up');
      assert.equal(details.description, null);
      assert.equal(details.poster, null);
      await goto(page, `/media/${media.id}`);
      await page.getByText('Details will load when you are back online').waitFor();
      await page.getByRole('heading', { name: 'Offline Arrival', level: 1 }).waitFor();
    }));
});

describe('opened once more, with the network back', () => {
  before(async () => {
    const demo = stack.demo;
    await stack.stop({ keep: true });
    stack = await startStack({ port: 5199, mockPort: 4199, demo });
  });

  it('notices the network by itself, and offers trending titles again', () =>
    withPage(async (page) => {
      await waitFor(async () => (await stack.api('connectivity_get')).online === true, { timeout: 30_000, label: 'the engine to notice the network' });
      await goto(page, '/');
      await page.getByRole('heading', { name: 'Trending now' }).waitFor({ timeout: 20_000 });
      assert.equal(await page.locator('.status-chip--offline').count(), 0, 'no offline notice any more');
    }));

  it('looks up the title that was added while it was offline', () =>
    withPage(async () => {
      const { media } = await episodesOf(stack, 'Offline Arrival');
      await waitFor(
        async () => (await stack.api('media_details', { id: media.id })).metadataState !== 'pending',
        { timeout: 60_000, label: 'the waiting title to be looked up' },
      );
      assert.equal((await stack.api('media_details', { id: media.id })).metadataState, 'not_found', 'the mock providers do not know it, and NOIR says so');
    }));
});
