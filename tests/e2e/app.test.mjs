// The application around the player, against the real engine and the mock providers: first run,
// browsing, search, matching, watching, new files appearing while the app is open, files that move
// or vanish, the media folders, and what each Settings screen does. One stack serves the whole file,
// so the tests run in order and build on each other (the first one adds the media folder and the
// credential, the way a person would; the last one takes the credential away again).
import assert from 'node:assert/strict';
import { existsSync, renameSync } from 'node:fs';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { episodesOf, launchBrowser, newPage, sleep, startStack, waitFor } from './harness.mjs';

const CREDENTIAL = 'e2e-credential-not-a-real-key-c9f2';
const pad2 = (n) => String(n).padStart(2, '0');
/** The episodes of a title that have a file (the list also holds those only the provider knows). */
const withFiles = (episodes) => episodes.filter((e) => e.fileCount > 0);

let stack;
let browser;
let clips;

before(async () => {
  stack = await startStack({ port: 5195, mockPort: 4195, args: ['--no-key'] });
  browser = await launchBrowser();
  clips = ensureClips(path.join(stack.demo, 'clips'));
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Artwork the engine has not fetched yet answers 404; the page asks again later. That is not an error. */
const EXPECTED = [/Failed to load resource.*\/art\//s];

/** A fresh page; the test body runs, then the page must have reported no script errors. */
async function withPage(run, { allow = [] } = {}) {
  const page = await newPage(browser);
  try {
    await run(page);
    const ignored = [...EXPECTED, ...allow];
    const problems = page.problems.filter((p) => !ignored.some((re) => re.test(p)));
    assert.deepEqual(problems, [], 'the page reported no script errors');
  } finally {
    await page.context().close();
  }
}

const idle = async () => !(await stack.api('scan_status')).some((s) => s.state === 'running');
const scanDone = () => waitFor(idle, { timeout: 90_000, interval: 250, label: 'the scan to finish' });
async function rescan() {
  await stack.api('scan_start', { rootId: null });
  await sleep(400);
  await scanDone();
}

const text = (locator) => locator.innerText({ timeout: 3000 });
const cardsNamed = (page, title) => page.getByRole('link', { name: new RegExp(`^${title}`) });
const titleCount = (page) => page.locator('.lib-head__title .num');
const noun = (n) => `${n} ${n === 1 ? 'title' : 'titles'}`;
const goto = (page, hash) => page.goto(`${stack.base}/#${hash}`);

/** Opens the player on an episode, seeks to `percent` and stops: what a person leaves behind who watched that far and quit. */
async function watchUntil(page, episodeId, percent) {
  await goto(page, `/watch/${episodeId}`);
  await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
  await stack.api('player_command', { command: { type: 'seekPercent', percent } });
  await sleep(1500);
  await stack.api('player_stop');
}

/** Quick discovery timings and the "ask me" mode, so a test sees a new file within a few seconds. */
const settle = () =>
  stack.api('settings_update', {
    patch: {
      library: { autoImport: false },
      performance: { watcherDebounceMs: 250, fileStableMs: 500 },
      sync: { updateNewEpisodes: true, updateNewShows: true },
      notifications: { enabled: true },
    },
  });

describe('first run', () => {
  it('walks through the onboarding, adds the media folder and the credential, and opens the library', () =>
    withPage(async (page) => {
      await page.goto(`${stack.base}/`);
      await page.waitForURL(/#\/onboarding/);
      await page.getByRole('heading', { name: 'Welcome to NOIR' }).waitFor();
      await page.getByRole('button', { name: 'Next' }).click();

      await page.getByRole('heading', { name: 'Choose Your Media Folder' }).waitFor();
      assert.equal(await page.getByRole('button', { name: 'Next' }).isDisabled(), true, 'cannot go on without a folder');
      await page.getByLabel('Folder path').fill(stack.library);
      await page.getByRole('button', { name: 'Go', exact: true }).click();
      await page.getByRole('button', { name: 'Choose this folder' }).click();
      await page.getByRole('button', { name: 'Add this folder' }).click();
      await page.locator('.ob__added').getByText(stack.library).waitFor();
      await page.getByRole('button', { name: 'Next' }).click();

      // a key TMDB refuses is not saved, and a good one is only ever shown as its last four characters
      await page.getByRole('heading', { name: 'Details for your titles' }).waitFor();
      await page.getByLabel('TMDB credential').fill('invalid-mock-key');
      await page.getByRole('button', { name: 'Test', exact: true }).click();
      await page.getByText(/TMDB did not accept it/).first().waitFor();
      await page.getByRole('button', { name: 'Save', exact: true }).click();
      await page.locator('.toast', { hasText: 'Nothing was saved' }).waitFor();
      assert.equal((await stack.api('credential_status')).configured, false, 'a key TMDB refuses is not kept');
      await page.getByLabel('TMDB credential').fill(CREDENTIAL);
      await page.getByRole('button', { name: 'Save', exact: true }).click();
      await page.getByText('A TMDB credential is set').waitFor();
      await page.getByText(/••••c9f2/).first().waitFor();
      assert.equal((await page.content()).includes(CREDENTIAL), false, 'the page never contains the credential');
      const status = await stack.api('credential_status');
      assert.equal(status.configured, true);
      assert.equal(JSON.stringify(status).includes(CREDENTIAL), false, 'the engine never sends the credential back');
      assert.equal(stack.log().includes(CREDENTIAL), false, 'the logs never contain the credential');
      await page.getByRole('button', { name: 'Next' }).click();

      await page.getByRole('heading', { name: 'How NOIR should behave' }).waitFor();
      await page.getByRole('switch', { name: 'Add new items automatically' }).waitFor();
      await page.getByRole('button', { name: 'Next' }).click();

      await page.getByRole('heading', { name: 'Your library is getting ready' }).waitFor();
      await page.getByRole('button', { name: 'Open my library' }).click();
      await page.waitForURL((u) => !u.hash.includes('onboarding'));
      await scanDone();
      assert.equal((await stack.api('app_info')).onboarded, true);
      await page.getByRole('heading', { name: 'Recently added' }).waitFor({ timeout: 20_000 });
    }));

  it('does not send the person back to the onboarding once it is done', () =>
    withPage(async (page) => {
      await goto(page, '/library');
      await page.getByRole('heading', { name: 'Library', exact: true }).waitFor();
      await sleep(500);
      assert.match(page.url(), /#\/library/);
    }));
});

describe('browsing', () => {
  it('shows the shelves of the home page, with trending titles while the providers answer', () =>
    withPage(async (page) => {
      await goto(page, '/');
      await page.getByRole('heading', { name: 'Recently added' }).waitFor();
      await page.getByRole('heading', { name: 'Trending now' }).waitFor({ timeout: 20_000 });
      assert.equal(await page.locator('.status-chip--offline').count(), 0, 'no offline notice while the providers answer');
    }));

  it('lists each category with the right number of titles, and they add up', () =>
    withPage(async (page) => {
      const counts = await stack.api('library_counts');
      assert.equal(counts.all, counts.movies + counts.series + counts.anime + counts.animeMovies);
      assert.ok(counts.all >= 10, `the demo library has titles (${counts.all})`);
      const expected = {
        library: counts.all,
        movies: counts.movies,
        series: counts.series,
        anime: counts.anime + counts.animeMovies,
        'anime-movies': counts.animeMovies,
      };
      for (const [route, n] of Object.entries(expected)) {
        await goto(page, `/${route}`);
        await waitFor(async () => (await text(titleCount(page))) === noun(n), { label: `${noun(n)} on ${route}` });
        assert.ok((await page.locator('a.poster').count()) >= 1, `posters on ${route}`);
      }
    }));

  it('leads to every place from the rail, says how many titles are behind it, and offers shortcuts on the home page', () =>
    withPage(async (page) => {
      await goto(page, '/');
      const rail = page.getByRole('navigation', { name: 'Main' });
      const places = [
        ['Continue watching', /#\/continue$/],
        ['Library', /#\/library$/],
        ['Movies', /#\/movies$/],
        ['Series', /#\/series$/],
        ['Anime', /#\/anime$/],
        ['Anime movies', /#\/anime-movies$/],
        ['Favorites', /#\/favorites$/],
        ['Recently added', /#\/recent$/],
        ['Settings', /#\/settings/],
        ['Home', /#\/$/],
      ];
      for (const [name, url] of places) {
        await rail.getByRole('link', { name, exact: true }).click();
        await page.waitForURL(url);
      }
      const counts = await stack.api('library_counts');
      const tip = (name) => rail.getByRole('link', { name, exact: true }).getAttribute('data-tip');
      assert.equal(await tip('Movies'), `Movies · ${counts.movies}`);
      assert.equal(await tip('Anime movies'), `Anime movies · ${counts.animeMovies}`);
      assert.equal(await tip('Home'), 'Home', 'a place without a count says only its name');

      // quick category shortcuts, each with its number of titles
      const shortcuts = page.getByRole('navigation', { name: 'Browse by category' });
      const expected = { Movies: counts.movies, Series: counts.series, Anime: counts.anime + counts.animeMovies, 'Anime movies': counts.animeMovies, Favorites: counts.favorites };
      for (const [name, n] of Object.entries(expected)) {
        await shortcuts.getByRole('link', { name: new RegExp(`^${name}\\s*${n}$`) }).waitFor();
      }
      await shortcuts.getByRole('link', { name: /^Series\s*\d+$/ }).click();
      await page.waitForURL(/#\/series$/);

      // the places that are only lists of the library
      await goto(page, '/anime-movies');
      await page.getByRole('heading', { name: 'Anime movies', level: 1 }).waitFor();
      await waitFor(async () => (await text(titleCount(page))) === noun(counts.animeMovies), { label: 'every anime movie' });
      await cardsNamed(page, 'Sky Over Tenmei').first().waitFor();
      assert.equal(await cardsNamed(page, 'Kinoko Station').count(), 0, 'a series is not an anime movie');

      await goto(page, '/recent');
      await page.getByRole('heading', { name: 'Recently added', level: 1 }).waitFor();
      const recent = (await stack.api('library_list', { query: { recentlyAdded: true, sort: 'recentlyAdded', dir: 'desc', limit: 3 } })).items;
      assert.ok(recent.length > 0, 'the demo library was only just added');
      await cardsNamed(page, recent[0].title.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).first().waitFor();
      assert.equal(await page.getByRole('button', { name: 'Recently added', pressed: true }).count(), 1, 'the page opens with that filter on');
    }));

  it('filters by recently added, missing local files and available episodes, together with the other filters', () =>
    withPage(async (page) => {
      await goto(page, '/library');
      const chips = page.getByRole('group', { name: 'Filters' });
      const total = async (query) => (await stack.api('library_list', { query: { ...query, limit: 1 } })).total;
      const all = (await stack.api('library_counts')).all;
      await waitFor(async () => (await text(titleCount(page))) === noun(all), { label: 'the whole library' });

      await chips.getByRole('button', { name: 'Available episodes' }).click();
      await waitFor(async () => (await text(titleCount(page))) === noun(await total({ hasLocal: true })), { label: 'the titles that can be played' });
      await chips.getByRole('button', { name: 'Recently added' }).click();
      await waitFor(async () => (await text(titleCount(page))) === noun(await total({ hasLocal: true, recentlyAdded: true })), {
        label: 'recently added, and playable',
      });
      // nothing has gone missing, so asking for it leaves nothing, and the page says so
      await chips.getByRole('button', { name: 'Missing local files' }).click();
      await page.getByRole('heading', { name: 'Nothing matches' }).waitFor();
      assert.equal(await total({ missingOnly: true }), 0);
      await page.getByRole('button', { name: 'Clear filters' }).first().click();
      await waitFor(async () => (await text(titleCount(page))) === noun(all), { label: 'the whole library again' });
    }));

  it('narrows the list as the person types, and clears it again', () =>
    withPage(async (page) => {
      const all = (await stack.api('library_counts')).all;
      await goto(page, '/library');
      await waitFor(async () => (await text(titleCount(page))) === noun(all), { label: 'the whole library' });
      await page.getByLabel('Search in library').fill('night ferry');
      await waitFor(async () => (await text(titleCount(page))) === noun(1), { label: 'one title for "night ferry"' });
      await cardsNamed(page, 'Night Ferry').first().waitFor();
      await page.getByRole('button', { name: 'Clear filters' }).first().click();
      await waitFor(async () => (await text(titleCount(page))) === noun(all), { label: 'the whole library again' });
    }));

  it('finds a title from the top bar, opens the full list with Enter, and says so when nothing matches', () =>
    withPage(async (page) => {
      await goto(page, '/');
      const box = page.getByPlaceholder('Search your library');
      await box.fill('night fer');
      await page.getByRole('listbox', { name: 'Search results' }).getByText('Night Ferry').first().waitFor();
      await box.press('Enter');
      await page.waitForURL(/#\/search\?q=night/);
      await page.getByRole('heading', { name: /Results for .night fer./ }).waitFor();
      await cardsNamed(page, 'Night Ferry').first().waitFor();
      await goto(page, '/search?q=zzzzqqq');
      await page.getByRole('heading', { name: 'Nothing found' }).waitFor();
    }));

  it('opens a title, and says that artwork and fan art are not here yet', () =>
    withPage(async (page) => {
      const { media } = await episodesOf(stack, 'Cartographers');
      await goto(page, `/media/${media.id}`);
      await page.getByRole('heading', { name: 'The Cartographers', level: 1 }).waitFor();
      await page.getByRole('heading', { name: /Art & Fan Art — Coming Soon/ }).waitFor();
      await page.getByRole('heading', { name: 'Episodes', exact: true }).waitFor();
    }));

  it('adds a title to the favorites, lists it there and on the home page, and takes it out again', () =>
    withPage(async (page) => {
      const { media } = await episodesOf(stack, 'Cartographers');
      await goto(page, `/media/${media.id}`);
      await page.getByRole('button', { name: 'Add to favorites' }).click();
      await page.getByRole('button', { name: 'Remove from favorites' }).waitFor();
      assert.equal((await stack.api('media_details', { id: media.id })).favorite, true);
      await goto(page, '/favorites');
      await cardsNamed(page, 'The Cartographers').first().waitFor();
      await goto(page, '/');
      await page.getByRole('heading', { name: 'Favorites', exact: true }).waitFor();
      await goto(page, `/media/${media.id}`);
      await page.getByRole('button', { name: 'Remove from favorites' }).click();
      await page.getByRole('button', { name: 'Add to favorites' }).waitFor();
      assert.equal((await stack.api('media_details', { id: media.id })).favorite, false);
    }));
});

describe('matching', () => {
  it('does not guess between two shows with the same name, and keeps the choice the person makes', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Night Ferry');
      await waitFor(async () => (await stack.api('media_details', { id: media.id })).metadataState === 'ambiguous', {
        timeout: 30_000,
        label: 'the two shows called Night Ferry to be reported as ambiguous',
      });
      await stack.api('episode_watched', { id: episodes[0].id, watched: true });

      await goto(page, `/media/${media.id}`);
      await page.getByText('NOIR found several possible matches').waitFor();
      await page.getByRole('button', { name: 'Choose the right one' }).click();
      const dialog = page.getByRole('dialog', { name: 'Choose the right match' });
      await dialog.getByRole('radio').first().waitFor();
      assert.ok((await dialog.getByRole('radio').count()) >= 2, 'both shows are offered');
      await dialog.getByRole('radio', { name: /2017/ }).click();
      await dialog.getByRole('button', { name: 'Use this match' }).click();
      await page.locator('.toast', { hasText: 'Matched to Night Ferry (2017)' }).waitFor();
      await page.getByText('NOIR found several possible matches').waitFor({ state: 'detached' });
      let details = await stack.api('media_details', { id: media.id });
      assert.equal(details.metadataState, 'manual');
      assert.equal(details.externalId, '9201');

      // a scan does not take the choice back, and the person can change their mind
      await rescan();
      details = await stack.api('media_details', { id: media.id });
      assert.equal(details.metadataState, 'manual', 'a scan leaves a manual choice alone');
      assert.equal(details.externalId, '9201');
      await page.getByRole('button', { name: 'More actions' }).click();
      await page.getByRole('menuitem', { name: /Change match/ }).click();
      await page.getByRole('dialog', { name: 'Choose the right match' }).getByRole('radio', { name: /1998/ }).click();
      await page.getByRole('button', { name: 'Use this match' }).click();
      await page.locator('.toast', { hasText: 'Matched to Night Ferry (1998)' }).waitFor();
      await waitFor(async () => (await stack.api('media_details', { id: media.id })).externalId === '9202', { label: 'the new match to be saved' });

      // what was watched is kept through all of it
      const again = await stack.api('media_episodes', { id: media.id });
      assert.equal(again.find((e) => e.id === episodes[0].id).progress.watched, true, 'the watched mark survives a change of match');
      await stack.api('episode_watched', { id: episodes[0].id, watched: false });
    }));

  it('says plainly that nothing was found, and invents no details', () =>
    withPage(async (page) => {
      const { media } = await episodesOf(stack, 'Zzyzx Quarry');
      await waitFor(async () => (await stack.api('media_details', { id: media.id })).metadataState === 'not_found', {
        timeout: 30_000,
        label: 'the unknown title to be reported as not found',
      });
      const details = await stack.api('media_details', { id: media.id });
      assert.equal(details.description, null, 'no description was made up');
      assert.equal(details.poster, null, 'no artwork was made up');
      assert.equal(details.rating, null, 'no rating was made up');
      await goto(page, `/media/${media.id}`);
      await page.getByText('No match found').waitFor();
      await page.getByRole('button', { name: 'Search by hand' }).waitFor();
      await page.getByRole('heading', { name: 'Zzyzx Quarry', level: 1 }).waitFor();
    }));
});

describe('watching', () => {
  it('plays from the details page, remembers where it stopped, and offers it under Continue watching', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Kinoko Station');
      const first = episodes[0];
      await goto(page, `/media/${media.id}`);
      await page.locator('.dhead__actions a.btn--primary').click();
      await page.waitForURL(new RegExp(`#/watch/${first.id}$`));
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
      await stack.api('player_command', { command: { type: 'seekPercent', percent: 50 } });
      await sleep(1500);
      await stack.api('player_stop');
      await waitFor(
        async () => {
          const ep = (await stack.api('media_episodes', { id: media.id })).find((e) => e.id === first.id);
          return ep.progress.percent > 35 && ep.progress.percent < 65 && !ep.progress.watched;
        },
        { label: 'the position to be saved at about half way' },
      );

      await goto(page, '/');
      await page.getByRole('region', { name: 'Continue watching' }).getByText('Kinoko Station').first().waitFor();

      // the whole list has a page of its own, reached from "See all" and from the rail
      await page.getByRole('region', { name: 'Continue watching' }).getByRole('link', { name: 'See all' }).click();
      await page.waitForURL(/#\/continue$/);
      await page.getByRole('heading', { name: 'Continue watching', level: 1 }).waitFor();
      await page.getByRole('list', { name: 'Continue watching' }).getByText('Kinoko Station').first().waitFor();
      const listed = await stack.api('continue_watching');
      assert.ok(listed.some((c) => c.media.id === media.id && c.target.kind === 'resume'));
      await waitFor(async () => (await text(titleCount(page))) === noun(listed.length), { label: 'the number of titles on the page' });
      await page.getByRole('link', { name: /^Resume Kinoko Station/ }).first().waitFor();
    }));

  it('lets the person forget where an episode was stopped', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Kinoko Station');
      const first = episodes[0];
      const progress = async () => (await stack.api('media_episodes', { id: media.id })).find((e) => e.id === first.id).progress;
      await watchUntil(page, first.id, 50);
      await waitFor(async () => (await progress()).percent > 35, { label: 'the position to be saved' });

      await goto(page, `/media/${media.id}`);
      const row = page.locator(`#ep-${first.id}`);
      await row.getByText(/% watched/).waitFor();
      await row.getByRole('button', { name: /^Reset the progress of/ }).click();
      await waitFor(async () => (await progress()).percent === 0, { label: 'the position to be forgotten' });
      assert.equal((await progress()).watched, false, 'forgetting is not the same as having watched it');
      await row.getByRole('button', { name: /^Reset the progress of/ }).waitFor({ state: 'detached' });
      const listed = await stack.api('continue_watching');
      assert.ok(!listed.some((c) => c.media.id === media.id && c.target.kind === 'resume'), 'it no longer continues from the middle');
    }));

  it('marks an episode watched once it has been seen past the threshold', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Kinoko Station');
      const first = episodes[0];
      const threshold = (await stack.api('settings_get')).player.watchedThresholdPercent;
      assert.equal(threshold, 90, 'the default is ninety per cent');
      await goto(page, `/watch/${first.id}`);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
      await stack.api('player_command', { command: { type: 'seekPercent', percent: 93 } });
      await sleep(1200);
      await stack.api('player_stop');
      await waitFor(async () => (await stack.api('media_episodes', { id: media.id })).find((e) => e.id === first.id).progress.watched, {
        label: 'the episode to count as watched',
      });

      // and the person can take the mark away, or put it on everything, from the details page
      await goto(page, `/media/${media.id}`);
      const label = `E${pad2(first.number)}`;
      const season = `S${pad2(first.season)}E${pad2(first.number)}`;
      const unmark = page.getByRole('button', { name: new RegExp(`^Mark (${label}|${season}) as not watched`) });
      await unmark.click();
      await waitFor(async () => !(await stack.api('media_episodes', { id: media.id })).find((e) => e.id === first.id).progress.watched, {
        label: 'the mark to be taken away',
      });
      await page.getByRole('button', { name: 'Mark all watched' }).click();
      await page.getByRole('button', { name: 'Mark all unwatched' }).waitFor();
      assert.ok((await stack.api('media_episodes', { id: media.id })).filter((e) => e.available).every((e) => e.progress.watched));
      await page.getByRole('button', { name: 'Mark all unwatched' }).click();
      await page.getByRole('button', { name: 'Mark all watched' }).waitFor();
      assert.ok((await stack.api('media_episodes', { id: media.id })).every((e) => !e.progress.watched));
    }));

  it('keeps what the provider lists, what is on disk, what is watched and what is left apart', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Cartographers');
      await stack.api('media_watched', { id: media.id, season: null, watched: false });
      await goto(page, `/media/${media.id}`);
      const stats = page.locator('dl[aria-label="Whole series episode counts"]');
      const read = async (label) => text(stats.locator('.stats__item', { hasText: label }).locator('dd.num').first());
      await waitFor(async () => (await read('On your disk')) === String(episodes.length), { label: 'the number of files on disk' });
      const details = await stack.api('media_details', { id: media.id });
      assert.equal(await read('In the provider'), String(details.stats.metadata ?? 'Unknown'), 'what the provider lists comes from the provider');
      assert.equal(await read('Watched'), '0');
      assert.equal(await read('Still to watch'), String(episodes.length));

      await page.getByRole('button', { name: /^Mark S01E01 as watched/ }).click();
      await waitFor(async () => (await read('Watched')) === '1', { label: 'one episode to count as watched' });
      assert.equal(await read('Still to watch'), String(episodes.length - 1));
      assert.equal(await read('On your disk'), String(episodes.length), 'watching does not change how many files there are');
      assert.equal(await read('In the provider'), String(details.stats.metadata ?? 'Unknown'), 'nor what the provider lists');
      await stack.api('media_watched', { id: media.id, season: null, watched: false });
    }));

  it('shows an episode as "Episode 01" when the provider has no title for it, and no made-up still', () =>
    withPage(async (page) => {
      const { media } = await episodesOf(stack, 'Kinoko Station');
      const all = await stack.api('media_episodes', { id: media.id });
      const untitled = all.filter((e) => e.available && !e.title);
      assert.ok(untitled.length > 0, 'AniList has no episode titles, so there are untitled episodes');
      assert.ok(untitled.every((e) => e.metadataSource == null && !e.still), 'no source and no still were invented for them');
      await goto(page, `/media/${media.id}`);
      const row = page.locator(`#ep-${untitled[0].id}`);
      await row.waitFor();
      assert.equal((await text(row.locator('.ep__title'))).trim(), `Episode ${pad2(untitled[0].number)}`);
    }));
});

describe('files that change while the app is open', () => {
  it('offers a new show with Import, Ignore and Review details, and remembers an ignore', () =>
    withPage(async (page) => {
      await settle();
      await goto(page, '/');
      await page.getByRole('heading', { name: 'Recently added' }).waitFor();
      const dir = path.join(stack.library, 'Fresh Harbor Tales,series', 'Season 1');
      writeVideo(clips, path.join(dir, 'Fresh Harbor Tales S01E01.mkv'));
      writeVideo(clips, path.join(dir, 'Fresh Harbor Tales S01E02.mkv'));
      const toast = page.locator('.toast', { hasText: 'Fresh Harbor Tales' });
      await toast.waitFor({ timeout: 30_000 });
      for (const label of ['Import', 'Ignore', 'Review details']) {
        await toast.getByRole('button', { name: label }).waitFor();
      }
      await toast.getByRole('button', { name: 'Review details' }).click();
      await page.getByRole('dialog').waitFor();
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached' });

      // the notice goes after a few seconds; the page for it always has the choice
      await goto(page, '/discoveries');
      const row = page.locator('li.disc', { hasText: 'Fresh Harbor Tales' });
      await row.getByRole('button', { name: 'Ignore', exact: true }).click();
      await row.waitFor({ state: 'detached' });
      const ignored = page.locator('.disc-ignored__list li', { hasText: 'Fresh Harbor Tales' });
      await ignored.waitFor();
      await rescan();
      assert.ok((await stack.api('discoveries_list')).every((d) => d.title !== 'Fresh Harbor Tales'), 'a scan does not bring back what was ignored');
      assert.equal((await stack.api('library_list', { query: { search: 'Fresh Harbor', limit: 5 } })).total, 0, 'and does not import it');

      await ignored.getByRole('button', { name: 'Restore' }).click();
      await page.locator('li.disc', { hasText: 'Fresh Harbor Tales' }).waitFor({ timeout: 30_000 });
    }));

  it('imports a waiting show from the list, and a repeated scan adds nothing', () =>
    withPage(async (page) => {
      await goto(page, '/discoveries');
      const row = page.locator('li.disc', { hasText: 'Fresh Harbor Tales' });
      await row.getByRole('button', { name: 'Import', exact: true }).click();
      await page.locator('.toast', { hasText: 'Added Fresh Harbor Tales' }).waitFor();
      const shows = async () => (await stack.api('library_list', { query: { search: 'Fresh Harbor', limit: 5 } })).items;
      await waitFor(async () => (await shows()).length === 1, { label: 'the show to be in the library' });
      const { media, episodes } = await episodesOf(stack, 'Fresh Harbor');
      assert.equal(episodes.length, 2);
      await rescan();
      await rescan();
      assert.equal((await shows()).length, 1, 'still one show');
      assert.equal((await episodesOf(stack, 'Fresh Harbor')).episodes.length, 2, 'still two episodes');
      assert.equal((await stack.api('discoveries_list')).filter((d) => d.mediaId === media.id).length, 0, 'nothing is waiting for it');
    }));

  it('adds a new episode to the show it belongs to, without a second show', () =>
    withPage(async (page) => {
      await settle();
      const before = await episodesOf(stack, 'Quiet Company');
      await goto(page, '/');
      writeVideo(clips, path.join(stack.library, 'Quiet Company (2021),series', 'Quiet Company 1x07.mkv'));
      const toast = page.locator('.toast', { hasText: 'New episodes of Quiet Company' });
      await toast.waitFor({ timeout: 30_000 });
      await toast.getByRole('button', { name: 'Import' }).click();
      await page.locator('.toast', { hasText: 'Updated Quiet Company' }).waitFor();
      const after = await episodesOf(stack, 'Quiet Company');
      assert.equal(after.episodes.length, before.episodes.length + 1);
      assert.equal(after.media.id, before.media.id, 'the same show');
      const found = await stack.api('library_list', { query: { search: 'Quiet Company', limit: 10 } });
      assert.equal(found.items.filter((m) => m.title.startsWith('Quiet Company')).length, 1, 'there is still one Quiet Company');
      await rescan();
      await rescan();
      assert.equal((await episodesOf(stack, 'Quiet Company')).episodes.length, after.episodes.length, 'repeated scans add nothing');
    }));

  it('adds what it finds by itself when asked to, and says so', () =>
    withPage(async (page) => {
      await settle();
      await stack.api('settings_update', { patch: { library: { autoImport: true } } });
      await goto(page, '/');
      writeVideo(clips, path.join(stack.library, 'Midnight Cargo,series', 'Season 1', 'Midnight Cargo S01E01.mkv'));
      await page.locator('.toast', { hasText: 'Added Midnight Cargo to your library' }).waitFor({ timeout: 30_000 });
      assert.equal((await stack.api('library_list', { query: { search: 'Midnight Cargo', limit: 5 } })).total, 1);
      await stack.api('settings_update', { patch: { library: { autoImport: false } } });
    }));

  it('leaves a new show alone while Update New Shows & Movies is off, until it is asked to look', () =>
    withPage(async (page) => {
      await settle();
      await stack.api('settings_update', { patch: { sync: { updateNewShows: false } } });
      await goto(page, '/');
      writeVideo(clips, path.join(stack.library, 'Dormant Dock,series', 'Season 1', 'Dormant Dock S01E01.mkv'));
      await sleep(4000);
      assert.equal(await page.locator('.toast', { hasText: 'Dormant Dock' }).count(), 0, 'no notice while the switch is off');
      assert.ok((await stack.api('discoveries_list')).every((d) => d.title !== 'Dormant Dock'));
      assert.equal((await stack.api('library_list', { query: { search: 'Dormant Dock', limit: 5 } })).total, 0, 'nothing was imported on its own');
      await rescan();
      assert.equal((await stack.api('library_list', { query: { search: 'Dormant Dock', limit: 5 } })).total, 1, 'an explicit scan is the person asking');
      await settle();
    }));

  it('never opens a dialog over a film: while one plays, a notice only offers Import and Ignore', () =>
    withPage(async (page) => {
      await settle();
      const { episodes } = await episodesOf(stack, 'Kinoko Station');
      await goto(page, `/watch/${episodes[0].id}`);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
      writeVideo(clips, path.join(stack.library, 'Late Arrival,series', 'Season 1', 'Late Arrival S01E01.mkv'));
      const toast = page.locator('.toast', { hasText: 'Late Arrival' });
      await toast.waitFor({ timeout: 30_000 });
      await toast.getByRole('button', { name: 'Import' }).waitFor();
      await toast.getByRole('button', { name: 'Ignore' }).waitFor();
      assert.equal(await toast.getByRole('button', { name: 'Review details' }).count(), 0);
      assert.equal(await page.getByRole('dialog').count(), 0);
      assert.equal((await stack.api('player_snapshot'))?.state, 'playing', 'the film kept playing');
      await toast.getByRole('button', { name: 'Ignore' }).click();
      await stack.api('player_stop');
    }));

  it('keeps a title whose file is gone, marks it missing, and brings it back when the file returns', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Night Ferry');
      const total = episodes.length;
      const rows = (await stack.api('media_episodes', { id: media.id })).length;
      const file = episodes[0].filePath;
      renameSync(file, `${file}.away`);
      try {
        await rescan();
        const during = await stack.api('media_episodes', { id: media.id });
        assert.equal(during.length, rows, 'the episode is still listed');
        assert.equal(during.find((e) => e.id === episodes[0].id).available, false, 'and marked missing');
        assert.equal(withFiles(during).length, total - 1, 'one file fewer is on disk');
        assert.equal((await stack.api('media_details', { id: media.id })).missingOnDisk, false, 'the title still has files, so it is not missing');
        await goto(page, `/media/${media.id}`);
        await page.locator(`#ep-${episodes[0].id}`).getByText('File missing').waitFor();
        assert.equal(existsSync(`${file}.away`), true, 'NOIR did not touch the file');
        // a single vanished file puts the show on the "Missing local files" list
        await goto(page, '/library?missing=1');
        await cardsNamed(page, 'Night Ferry').first().waitFor();
      } finally {
        renameSync(`${file}.away`, file);
      }
      await rescan();
      const back = await stack.api('media_episodes', { id: media.id });
      assert.equal(withFiles(back).length, total);
      assert.equal(back.find((e) => e.id === episodes[0].id).available, true, 'it is back');
    }));

  it('keeps a whole title when all its files are gone, with its history, and finds it again when they return', () =>
    withPage(async (page) => {
      const { media, episodes } = await episodesOf(stack, 'Paper Moons');
      const file = episodes[0].filePath;
      const total = (await stack.api('library_counts')).all;
      await stack.api('media_favorite', { id: media.id, favorite: true });
      await stack.api('episode_watched', { id: episodes[0].id, watched: true });
      renameSync(file, `${file}.away`);
      try {
        await rescan();
        const details = await stack.api('media_details', { id: media.id });
        assert.equal(details.missingOnDisk, true, 'the title is marked missing');
        assert.equal((await stack.api('library_counts')).all, total, 'and is not deleted');
        assert.equal(details.favorite, true, 'its favorite is kept');
        await goto(page, '/library');
        await cardsNamed(page, 'Paper Moons').first().getByText('Files missing').waitFor();
        await goto(page, '/library?missing=1');
        await cardsNamed(page, 'Paper Moons').first().waitFor();
        await goto(page, '/library?local=1');
        await waitFor(async () => (await text(titleCount(page))) === noun((await stack.api('library_list', { query: { hasLocal: true, limit: 1 } })).total), {
          label: 'the titles that can be played',
        });
        assert.equal(await cardsNamed(page, 'Paper Moons').count(), 0, 'a title with no file on disk cannot be played');
        await goto(page, `/media/${media.id}`);
        await page.getByText('None of its files are on your disk right now').waitFor();
        assert.equal(existsSync(`${file}.away`), true, 'NOIR did not touch the file');
      } finally {
        renameSync(`${file}.away`, file);
      }
      await rescan();
      const back = await stack.api('media_details', { id: media.id });
      assert.equal(back.missingOnDisk, false, 'it is found again');
      assert.equal(back.favorite, true);
      assert.equal((await stack.api('media_episodes', { id: media.id }))[0].progress.watched, true, 'with what was watched');
      await stack.api('media_favorite', { id: media.id, favorite: false });
      await stack.api('episode_watched', { id: episodes[0].id, watched: false });
    }));

  it('follows files that were renamed or moved, keeping the episode and what was watched', () =>
    withPage(async () => {
      const { media, episodes } = await episodesOf(stack, 'Night Ferry');
      const all = await stack.api('media_episodes', { id: media.id });
      const renamedEp = episodes.find((e) => e.season === 1 && e.number === 2);
      const movedEp = episodes.find((e) => e.season === 2 && e.number === 3);
      await stack.api('episode_watched', { id: renamedEp.id, watched: true });
      await stack.api('episode_watched', { id: movedEp.id, watched: true });
      const renamed = renamedEp.filePath.replace(/\.mkv$/, ' (1080p).mkv');
      const moved = path.join(path.dirname(path.dirname(movedEp.filePath)), path.basename(movedEp.filePath));
      renameSync(renamedEp.filePath, renamed);
      renameSync(movedEp.filePath, moved);
      try {
        await rescan();
        const now = await stack.api('media_episodes', { id: media.id });
        assert.equal(withFiles(now).length, episodes.length, 'no duplicate episodes');
        assert.equal(now.length, all.length, 'and no episode went missing from the list');
        for (const [ep, file] of [
          [renamedEp, renamed],
          [movedEp, moved],
        ]) {
          const same = now.find((e) => e.id === ep.id);
          assert.ok(same, 'the episode keeps its identity');
          assert.equal(same.available, true);
          assert.equal(same.filePath, file, 'and points at the new place');
          assert.equal(same.progress.watched, true, 'and keeps its watched mark');
        }
      } finally {
        renameSync(renamed, renamedEp.filePath);
        renameSync(moved, movedEp.filePath);
        await rescan();
      }
      const back = await stack.api('media_episodes', { id: media.id });
      assert.equal(withFiles(back).length, episodes.length);
      assert.equal(back.find((e) => e.id === renamedEp.id).filePath, renamedEp.filePath);
      await stack.api('episode_watched', { id: renamedEp.id, watched: false });
      await stack.api('episode_watched', { id: movedEp.id, watched: false });
    }));
});

describe('media folders', () => {
  it('adds another folder, switches it off and on, and removes it without touching its files', () =>
    withPage(async (page) => {
      const extra = path.join(stack.demo, 'extra');
      const video = writeVideo(clips, path.join(extra, 'Extra Shelf Film (2015),movie', 'Extra Shelf Film (2015).mkv'));
      const before = (await stack.api('library_counts')).all;

      await goto(page, '/settings/library');
      const roots = page.getByRole('list', { name: 'Media folders' });
      await roots.waitFor();
      await page.getByRole('button', { name: 'Add a folder' }).click();
      const dialog = page.getByRole('dialog', { name: 'Add a media folder' });
      await dialog.getByLabel('Folder path').fill(extra);
      await dialog.getByRole('button', { name: 'Go', exact: true }).click();
      await dialog.getByRole('button', { name: 'Choose this folder' }).click();
      await dialog.getByRole('button', { name: 'Add folder', exact: true }).click();
      await page.locator('.toast', { hasText: 'Added extra' }).waitFor();
      await scanDone();
      await waitFor(async () => (await stack.api('library_counts')).all === before + 1, { label: 'the new title to be in the library' });
      assert.equal((await stack.api('roots_list')).length, 2);

      const toggle = page.getByRole('switch', { name: 'Include extra in your library' });
      await toggle.click();
      await roots.locator('li.root', { hasText: 'Switched off' }).waitFor();
      assert.equal((await stack.api('roots_list')).find((r) => r.path.endsWith('extra')).enabled, false);
      await toggle.click();
      await waitFor(async () => (await stack.api('roots_list')).find((r) => r.path.endsWith('extra')).enabled === true, { label: 'the folder to be on again' });
      await sleep(400);
      await scanDone();

      await page.getByRole('button', { name: 'Remove extra' }).click();
      await page.getByRole('dialog', { name: 'Remove extra?' }).getByRole('button', { name: 'Remove folder' }).click();
      await page.locator('.toast', { hasText: 'Removed extra' }).waitFor();
      await waitFor(async () => (await stack.api('roots_list')).length === 1, { label: 'the folder to be gone' });
      assert.equal((await stack.api('library_counts')).all, before, 'its title left the library');
      assert.equal(existsSync(video), true, 'its file is still on disk');
    }));
});

describe('settings', () => {
  it('changes the sync switches and remembers them after a reload', () =>
    withPage(async (page) => {
      await goto(page, '/settings/updates');
      await page.getByRole('heading', { name: 'What NOIR keeps up to date' }).waitFor();
      const sw = page.getByRole('switch', { name: 'Update New Episodes' });
      const was = await sw.isChecked();
      await sw.click();
      await waitFor(async () => (await stack.api('settings_get')).sync.updateNewEpisodes === !was, { label: 'the setting to be saved' });
      await page.reload();
      await page.getByRole('switch', { name: 'Update New Episodes' }).waitFor();
      assert.equal(await page.getByRole('switch', { name: 'Update New Episodes' }).isChecked(), !was);
      await page.getByRole('switch', { name: 'Update New Episodes' }).click();
      await waitFor(async () => (await stack.api('settings_get')).sync.updateNewEpisodes === was, { label: 'the setting to be put back' });
    }));

  it('refreshes only the chosen titles, runs only the switched-on operations, and keeps what the person did', () =>
    withPage(async (page) => {
      const salt = (await episodesOf(stack, 'Salt Road')).media;
      const saltEp = (await stack.api('media_episodes', { id: salt.id }))[0];
      const untouched = (await episodesOf(stack, 'Glass Harbor')).media;
      await stack.api('media_favorite', { id: salt.id, favorite: true });
      await stack.api('episode_watched', { id: saltEp.id, watched: true });
      await stack.api('settings_update', { patch: { sync: { updateNewEpisodes: false, updateNewShows: false, refreshMetadata: false } } });
      const refreshedAt = async (id) => (await stack.api('media_details', { id })).lastMetadataRefresh;
      const untouchedBefore = await refreshedAt(untouched.id);
      const saltBefore = await refreshedAt(salt.id);

      await goto(page, '/settings/updates');
      const confirm = page.getByRole('button', { name: 'Confirm', exact: true });
      await confirm.waitFor();
      assert.equal(await confirm.isDisabled(), true, 'Confirm is off while everything is switched off');
      await page.getByText('Every update is switched off').waitFor();

      await page.getByRole('switch', { name: 'Refresh Metadata' }).click();
      await page.getByRole('button', { name: 'Choose titles' }).click();
      const dialog = page.getByRole('dialog', { name: 'Refresh Metadata' });
      const search = dialog.getByLabel('Search your library');
      await dialog.locator('.rd__row').first().waitFor();
      await dialog.getByRole('button', { name: 'Select All' }).click();
      await dialog.getByText(/^\d+ titles selected$/).waitFor();
      await dialog.getByRole('button', { name: 'Clear Selection' }).click();
      await dialog.getByText('0 titles selected').waitFor();
      await search.fill('Salt Road');
      await dialog.getByRole('checkbox', { name: /Salt Road/ }).check();
      await search.fill('Iron Garden');
      await dialog.getByRole('checkbox', { name: /Iron Garden Academy/ }).check();
      await dialog.getByText('2 titles selected').waitFor();
      await dialog.getByRole('button', { name: 'Confirm selection' }).click();
      await dialog.waitFor({ state: 'detached' });
      await page.getByText(/2 titles chosen: details, artwork and episodes/).waitFor();
      assert.equal(await confirm.isEnabled(), true);
      await sleep(1100);
      const runBefore = (await stack.api('sync_status'))?.startedAt ?? null;
      await confirm.click();

      // until the new run reports, the panel still shows the one before (with a summary that can read the same), so the
      // run is waited for in the engine first, and the panel is read once it shows the end of it
      await waitFor(
        async () => {
          const run = await stack.api('sync_status');
          return run && run.startedAt !== runBefore && run.state !== 'running';
        },
        { timeout: 90_000, label: 'the update run to finish' },
      );
      const op = (label) => page.locator('.sp__op', { hasText: label });
      await op('Refresh Metadata')
        .getByText('Done', { exact: true })
        .waitFor({ timeout: 10_000 })
        .catch(async (e) => {
          throw new Error(`${e.message}\nthe panel says: ${JSON.stringify(await page.locator('.sp').innerText())}\nthe engine says: ${JSON.stringify(await stack.api('sync_status'))}`);
        });
      await page.locator('.sp__summary', { hasText: /^Finished: 1 finished, 2 skipped\.$/ }).waitFor({ timeout: 10_000 });
      assert.match(await text(op('Update New Episodes')), /Skipped/);
      assert.match(await text(op('Update New Shows & Movies')), /Skipped/);
      assert.match(await text(op('Refresh Metadata')), /Done/);
      assert.match(await text(op('Refresh Metadata')), /2 titles refreshed/);

      assert.ok((await refreshedAt(salt.id)) > saltBefore, 'a chosen title was refreshed');
      assert.equal(await refreshedAt(untouched.id), untouchedBefore, 'a title that was not chosen was left alone');
      const kept = await stack.api('media_details', { id: salt.id });
      assert.equal(kept.favorite, true, 'the favorite is kept');
      assert.equal((await stack.api('media_episodes', { id: salt.id }))[0].progress.watched, true, 'and what was watched');
      await stack.api('media_favorite', { id: salt.id, favorite: false });
      await stack.api('episode_watched', { id: saltEp.id, watched: false });
      await settle();
    }));

  it('shows the real state of the player, and saves a skip length inside its range', () =>
    withPage(async (page) => {
      await goto(page, '/settings/playback');
      await page.getByText(/libmpv .* is ready/).waitFor();
      assert.equal((await stack.api('player_status')).available, true);
      const skip = page.getByRole('spinbutton', { name: /Short skip/ });
      await skip.fill('7');
      await skip.press('Enter');
      await waitFor(async () => (await stack.api('settings_get')).player.seekStepSeconds === 7, { label: 'the skip length to be saved' });
      await skip.fill('500');
      await skip.press('Enter');
      await waitFor(async () => (await stack.api('settings_get')).player.seekStepSeconds === 120, { label: 'a value out of range to be brought into range' });
      assert.equal(await skip.inputValue(), '120', 'and the box shows what was really saved');
      await stack.api('settings_update', { patch: { player: { seekStepSeconds: 10 } } });
    }));

  it('shows a theme and an accent at once, keeps them only after Apply, and keeps them after a reload', () =>
    withPage(async (page) => {
      const html = page.locator('html');
      const saved = async () => (await stack.api('settings_get')).appearance;
      await goto(page, '/settings/appearance');
      await page.getByRole('radio', { name: /Midnight/ }).click();
      await waitFor(async () => (await html.getAttribute('data-theme')) === 'midnight', { label: 'the theme to show' });
      await page.getByRole('radio', { name: 'Emerald', exact: true }).click();
      await waitFor(async () => (await html.getAttribute('data-accent')) === 'emerald', { label: 'the accent to show' });
      assert.equal((await saved()).theme, 'noir', 'nothing is kept before Apply');
      await page.getByTestId('appearance-apply').click();
      await waitFor(async () => (await saved()).theme === 'midnight' && (await saved()).accent === 'emerald', { label: 'the colours to be saved' });
      await page.reload();
      await page.getByRole('radio', { name: /Midnight/ }).waitFor();
      await waitFor(async () => (await html.getAttribute('data-theme')) === 'midnight', { label: 'the theme to come back' });
      assert.equal(await html.getAttribute('data-accent'), 'emerald');
      await page.getByRole('radio', { name: /^Noir/ }).click();
      await page.getByRole('radio', { name: 'Violet', exact: true }).click();
      await page.getByTestId('appearance-apply').click();
      await waitFor(async () => (await saved()).theme === 'noir' && (await saved()).accent === 'violet', { label: 'the default colours to be saved again' });
      await waitFor(async () => (await html.getAttribute('data-theme')) === 'noir', { label: 'the theme to go back' });
    }));

  it('shows a sample notice that closes by itself', () =>
    withPage(async (page) => {
      await stack.api('settings_update', { patch: { notifications: { durationMs: 1500 } } });
      await goto(page, '/settings/notifications');
      await page.getByRole('button', { name: 'Show a sample' }).click();
      const toast = page.locator('.toast', { hasText: 'Sample notice' });
      await toast.waitFor();
      await toast.waitFor({ state: 'detached', timeout: 8000 });
      await stack.api('settings_update', { patch: { notifications: { durationMs: 4000 } } });
    }));

  it('clears the saved answers and the artwork on request, and the library stays as it was', () =>
    withPage(async (page) => {
      const { media } = await episodesOf(stack, 'Cartographers');
      const before = await stack.api('media_details', { id: media.id });
      await goto(page, '/settings/storage');
      await page.getByRole('heading', { name: 'Saved on this computer' }).waitFor();
      await page.getByRole('button', { name: 'Clear saved answers' }).click();
      await page.getByRole('dialog', { name: 'Clear what providers answered?' }).getByRole('button', { name: 'Clear saved answers' }).click();
      await page.locator('.toast', { hasText: 'Cleared' }).waitFor();
      assert.equal((await stack.api('cache_stats')).metadataEntries, 0);
      await page.getByRole('button', { name: 'Clear saved artwork' }).click();
      await page.getByRole('dialog', { name: 'Clear saved artwork?' }).getByRole('button', { name: 'Clear saved artwork' }).click();
      await waitFor(async () => (await stack.api('cache_stats')).artworkFiles === 0, { label: 'the artwork to be cleared' });
      const after = await stack.api('media_details', { id: media.id });
      assert.equal(after.description, before.description, 'the details already in the library are kept');
      assert.equal(after.title, before.title);
    }));

  it('shows the log without the credential, and puts every setting back on request, keeping the credential', () =>
    withPage(async (page) => {
      await goto(page, '/settings/advanced');
      await page.getByRole('heading', { name: 'Logs', exact: true }).waitFor();
      await page.getByRole('button', { name: 'Show the latest log lines' }).click();
      await page.locator('pre[aria-label="Latest log lines"], p:has-text("The log is empty.")').first().waitFor();
      const lines = (await stack.api('logs_tail', { lines: 500 })).join('\n');
      assert.equal(lines.includes(CREDENTIAL), false, 'the log never contains the credential');

      await stack.api('settings_update', { patch: { player: { seekStepSeconds: 3 }, appearance: { accent: 'rose' } } });
      await page.reload();
      await page.getByRole('button', { name: 'Reset settings' }).click();
      await page.getByRole('dialog', { name: 'Reset every setting?' }).getByRole('button', { name: 'Reset settings' }).click();
      await page.locator('.toast', { hasText: 'Settings reset' }).waitFor();
      const settings = await stack.api('settings_get');
      assert.equal(settings.player.seekStepSeconds, 10, 'settings are back to their defaults');
      assert.equal(settings.appearance.accent, 'violet');
      assert.equal((await stack.api('credential_status')).configured, true, 'the credential was not touched');
      assert.ok((await stack.api('library_counts')).all >= 10, 'nor the library');
    }));

  it('keeps the TMDB credential out of sight, and can remove it', () =>
    withPage(async (page) => {
      await goto(page, '/settings/metadata');
      await page.getByText('A TMDB credential is set').waitFor();
      await page.getByText(/••••c9f2/).first().waitFor();
      assert.equal((await page.content()).includes(CREDENTIAL), false);
      await page.getByRole('button', { name: 'Remove', exact: true }).click();
      await page.getByText('No TMDB credential yet').waitFor();
      assert.equal((await stack.api('credential_status')).configured, false);
      assert.equal((await page.content()).includes(CREDENTIAL), false);
      assert.equal(stack.log().includes(CREDENTIAL), false, 'and it never reached the logs');
    }));
});
