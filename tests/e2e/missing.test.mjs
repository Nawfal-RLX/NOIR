// The Missing Media Manager (Settings → Missing Media Manager → Manage Missing Media), against the real
// engine, the mock providers and a demo library of real, tiny videos. One stack serves the whole file,
// so the tests run in order and build on each other.
//
// What must hold, and what this file looks at:
//   * folders that are deleted from the disk leave their titles in the library marked "Files missing"
//     (that is the behaviour the manager exists for), and the manager lists exactly those titles, grouped
//     as Anime, Anime Movies, TV Series and Movies, each with its poster, title, category and status;
//   * selecting works one title at a time, a group at a time, with Select All and Deselect All, and the
//     counter and the Delete Selected button follow it;
//   * Delete Selected asks first, says how many titles it is about, and Cancel changes nothing at all;
//   * a title whose video files are back on the disk is never deleted, even when it is still marked;
//   * deleting removes the selected titles for good, which this file checks in the database itself (every
//     table that mentions a title), in the artwork cache (files and rows) and in the provider answers
//     that were saved, and checks that nothing else lost anything: the other titles' rows, history,
//     favorites, pictures and saved answers are the same as before, and no video file was touched;
//   * the library, the search, the home page, the counts and the manager itself show the result at once
//     and the notification says how many titles were removed.
//
// Everything lives in a temporary folder; nothing touches the real user folders.
import assert from 'node:assert/strict';
import { existsSync, readdirSync, rmSync, statSync } from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { after, before, describe, it } from 'node:test';
import { ensureClips, writeVideo } from '../../scripts/lib/demo-library.mjs';
import { episodesOf, launchBrowser, newPage, sleep, startStack, waitFor } from './harness.mjs';

/** The folders that are deleted, one per kind of title; what the library calls each is in `TITLE`. */
const FOLDER = {
  ashes: 'Ashes of the Clockwork,anime',
  lantern: 'The Lantern Tide (2017),anime-movie',
  quiet: 'Quiet Company (2021),series',
  moons: 'Paper Moons,movie',
  zzyzx: 'Zzyzx Quarry,movie',
  lowTide: 'Low Tide at Midnight (2008),movie',
};
const TITLE = {
  ashes: 'Ashes of the Clockwork',
  lantern: 'The Lantern Tide',
  quiet: 'Quiet Company',
  moons: 'Paper Moons',
  zzyzx: 'Zzyzx Quarry',
  lowTide: 'Low Tide at Midnight',
};
/** Titles that keep their files all the way through: whatever happens, they must be exactly as they were. */
const SURVIVORS = ['Kinoko Station', 'Iron Garden Academy', 'Sky Over Tenmei', 'Night Ferry', 'The Cartographers', 'The Glass Harbor', 'Salt Road'];
/** What the provider answers are saved under (the mock's ids), to tell whose answer is whose. */
const PROVIDER_IDS = { ashes: '9303', lantern: '9305', quiet: '9204', moons: '9103', lowTide: '9104' };

const SHOTS = process.env.MM_SHOTS || '';

let stack;
let browser;
let clips;
/** Ids by key, taken while every title still had its files. */
let ids = {};
let survivorIds = [];

before(async () => {
  stack = await startStack({ port: 5200, mockPort: 4200 });
  browser = await launchBrowser();
  clips = ensureClips(path.join(stack.demo, 'clips'));
  // the first run of the application: the media folder, then quick discovery timings so a test sees a change within seconds
  await stack.api('root_add', { path: stack.library, label: null });
  await waitFor(async () => !(await stack.api('scan_status')).some((s) => s.state === 'running'), { timeout: 120_000, interval: 300, label: 'the first scan' });
  await stack.api('onboarding_complete');
  await stack.api('settings_update', {
    patch: { library: { autoImport: false }, performance: { watcherDebounceMs: 250, fileStableMs: 500 }, notifications: { enabled: true } },
  });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Artwork the engine has not fetched yet answers 404; the page asks again later. That is not an error. */
const EXPECTED = [/Failed to load resource.*\/art\//s];

/** A fresh page; the test body runs, then the page must have reported no script errors. */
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
const shot = (page, name) => (SHOTS ? page.screenshot({ path: path.join(SHOTS, `${name}.png`) }) : null);

const idle = async () => !(await stack.api('scan_status')).some((s) => s.state === 'running');
async function rescan() {
  await stack.api('scan_start', { rootId: null });
  await sleep(400);
  await waitFor(idle, { timeout: 90_000, interval: 250, label: 'the scan to finish' });
}

/** Waits until no scan has run for a moment: the folder watcher starts one within a second of any change on the disk. */
async function quiet() {
  await waitFor(idle, { timeout: 90_000, interval: 250, label: 'the scan to finish' });
  await sleep(1500);
  await waitFor(idle, { timeout: 90_000, interval: 250, label: 'the scan to finish' });
}

// --- looking at the database and the disk directly, the way a person with a file manager would ---

const dbFile = () => path.join(stack.demo, 'data', 'data', 'noir.db');
const artDir = () => path.join(stack.demo, 'data', 'cache', 'artwork');

/** Runs a read-only query on the engine's own database file. */
function sql(text, ...args) {
  const db = new DatabaseSync(dbFile(), { readOnly: true });
  try {
    return db.prepare(text).all(...args);
  } finally {
    db.close();
  }
}
const marks = (list) => list.map(() => '?').join(',');
const PER_TITLE = ['seasons', 'episodes', 'file_entries', 'watch_progress', 'watch_history', 'favorites'];

/** How many rows of each table belong to these titles. */
function footprint(titleIds) {
  const where = marks(titleIds);
  const out = { media_items: sql(`SELECT count(*) AS n FROM media_items WHERE id IN (${where})`, ...titleIds)[0].n };
  for (const table of PER_TITLE) {
    out[table] = sql(`SELECT count(*) AS n FROM ${table} WHERE media_item_id IN (${where})`, ...titleIds)[0].n;
  }
  out.discoveries = sql(`SELECT count(*) AS n FROM discoveries WHERE media_item_id IN (${where})`, ...titleIds)[0].n;
  out.refresh_queue = sql(`SELECT count(*) AS n FROM refresh_queue WHERE media_item_id IN (${where})`, ...titleIds)[0].n;
  return out;
}

/** Every artwork cache key these titles point at (posters, backdrops, season art, episode pictures). */
function artworkKeys(titleIds) {
  const where = marks(titleIds);
  const rows = sql(
    `SELECT poster_cache_key AS k FROM media_items WHERE id IN (${where})
     UNION SELECT backdrop_cache_key FROM media_items WHERE id IN (${where})
     UNION SELECT poster_cache_key FROM seasons WHERE media_item_id IN (${where})
     UNION SELECT backdrop_cache_key FROM seasons WHERE media_item_id IN (${where})
     UNION SELECT still_cache_key FROM episodes WHERE media_item_id IN (${where})`,
    ...titleIds,
    ...titleIds,
    ...titleIds,
    ...titleIds,
    ...titleIds,
  );
  return new Set(rows.map((r) => r.k).filter(Boolean));
}

/** The cache rows of some keys, with whether their file is really on the disk. */
function cacheRows(keys) {
  const list = [...keys];
  if (list.length === 0) return [];
  return sql(`SELECT cache_key, status, local_path FROM artwork_cache WHERE cache_key IN (${marks(list)})`, ...list).map((r) => ({
    key: r.cache_key,
    status: r.status,
    file: r.local_path,
    onDisk: Boolean(r.local_path) && existsSync(path.join(artDir(), path.basename(r.local_path))),
  }));
}

/** Why a picture is still in the cache: what it is, how old it is and which rows still point at it (for a failing check to say). */
function explain(left) {
  const now = Math.floor(Date.now() / 1000);
  return JSON.stringify(
    left.map((r) => {
      const like = `%${r.key}%`;
      const info = sql('SELECT kind, provider, created_at AS createdAt FROM artwork_cache WHERE cache_key = ?', r.key)[0] ?? {};
      return {
        key: r.key.slice(0, 8),
        kind: info.kind,
        provider: info.provider,
        ageSeconds: info.createdAt ? now - info.createdAt : null,
        posterOf: sql('SELECT id FROM media_items WHERE poster_cache_key = ? OR backdrop_cache_key = ?', r.key, r.key).map((x) => x.id),
        quotedBy: sql('SELECT id FROM media_items WHERE extra LIKE ?', like).map((x) => x.id),
        seasons: sql('SELECT id FROM seasons WHERE poster_cache_key = ? OR backdrop_cache_key = ?', r.key, r.key).map((x) => x.id),
        stills: sql('SELECT id FROM episodes WHERE still_cache_key = ?', r.key).map((x) => x.id),
      };
    }),
  );
}

const artworkFilesOnDisk = () => (existsSync(artDir()) ? readdirSync(artDir()).filter((n) => !n.endsWith('.part')).sort() : []);
const answers = () => sql('SELECT provider, kind, cache_key FROM metadata_cache ORDER BY provider, kind, cache_key').map((r) => `${r.provider}|${r.kind}|${r.cache_key}`);

/** Every file below `dir` with its size: what "the disk was not touched" is measured against. */
function listing(dir) {
  const out = {};
  const walk = (d) => {
    for (const entry of readdirSync(d, { withFileTypes: true })) {
      const full = path.join(d, entry.name);
      if (entry.isDirectory()) walk(full);
      else out[path.relative(dir, full)] = statSync(full).size;
    }
  };
  walk(dir);
  return out;
}

const mediaIdOf = async (title) => {
  const page = await stack.api('library_list', { query: { search: title, limit: 10 } });
  const found = page.items.find((m) => m.title.toLowerCase() === title.toLowerCase());
  if (!found) throw new Error(`"${title}" is not in the library`);
  return found.id;
};

/** Opens the player on an episode, seeks to `percent` and stops: what a person leaves behind who watched that far and quit. */
async function watchUntil(page, episodeId, percent) {
  await goto(page, `/watch/${episodeId}`);
  await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
  await stack.api('player_command', { command: { type: 'seekPercent', percent } });
  await sleep(1500);
  await stack.api('player_stop');
}

// --- looking at the manager ---

const rows = (page) => page.getByTestId('missing-row');
const rowOf = (page, title) => rows(page).filter({ has: page.getByRole('checkbox', { name: `Select ${title}`, exact: true }) });
const counter = (page) => page.getByTestId('missing-count');
const deleteButton = (page) => page.getByTestId('missing-delete');
const toolbar = (page) => page.getByRole('toolbar', { name: 'Selection' });
const toast = (page, text) => page.locator('.toast', { hasText: text });
/** The words of the first notification that shows up (a wrong one says what the application really said). */
const firstToast = async (page) => {
  await page.locator('.toast').first().waitFor({ timeout: 30_000 });
  return page.locator('.toast').first().innerText();
};
const titlesListed = (page) => rows(page).locator('.mrow__title').evaluateAll((els) => els.map((e) => e.firstChild?.textContent?.trim() ?? ''));
const openManager = async (page) => {
  await goto(page, '/settings/missing/manage');
  await page.getByRole('heading', { name: 'Manage Missing Media' }).waitFor();
};
const waitForRows = (page, n, label) => waitFor(async () => (await rows(page).count()) === n, { timeout: 20_000, label: label ?? `${n} titles in the manager` });
const pick = async (page, ...titles) => {
  for (const t of titles) await rowOf(page, t).getByRole('checkbox').check();
};

describe('before anything is missing', () => {
  it('has the pictures and details of every title, and warms the artwork so there is something to delete', async () => {
    // the details come from the mock providers in the background. Every title below gets its poster, except the one
    // the providers do not know (Zzyzx Quarry); the demo's two "Night Ferry" series are ambiguous and wait for a person.
    await waitFor(
      async () => {
        const page = await stack.api('library_list', { query: { limit: 100 } });
        const posters = Object.entries(TITLE).filter(([key]) => key !== 'zzyzx').every(([, title]) => page.items.find((m) => m.title === title)?.poster);
        return page.items.length === 13 && posters && (await stack.api('metadata_status')).pending === 0;
      },
      { timeout: 120_000, interval: 500, label: 'the details and pictures of the demo library' },
    );
    // episode pictures and details are fetched in the background too; give them a moment, but do not depend on them
    await waitFor(async () => sql('SELECT count(*) AS n FROM refresh_queue')[0].n === 0, { timeout: 30_000, interval: 500, label: 'the episode details' }).catch(() => {});

    const all = (await stack.api('library_list', { query: { limit: 100 } })).items;
    ids = Object.fromEntries(Object.entries(TITLE).map(([key, title]) => [key, all.find((m) => m.title === title)?.id]));
    for (const [key, id] of Object.entries(ids)) assert.ok(id, `${TITLE[key]} is in the demo library`);
    survivorIds = SURVIVORS.map((title) => {
      const found = all.find((m) => m.title === title);
      assert.ok(found, `${title} is in the demo library`);
      return found.id;
    });

    // ask for every picture the way the interface does, so each one is a real file in the cache
    const every = artworkKeys(all.map((m) => m.id));
    assert.ok(every.size >= 10, `the demo library has pictures (${every.size})`);
    for (let round = 0; round < 6; round++) {
      await Promise.all([...every].map((key) => fetch(`${stack.base}/art/${key}`).then((r) => r.arrayBuffer()).catch(() => null)));
      const rowsNow = cacheRows(every);
      if (rowsNow.every((r) => r.status === 'ready' && r.onDisk)) break;
      await sleep(1000);
    }
    const state = cacheRows(artworkKeys(Object.values(ids)));
    assert.ok(state.length >= 5, `the titles about to go have cached pictures (${state.length})`);
    assert.ok(state.every((r) => r.status === 'ready' && r.onDisk), `all of them are files on the disk: ${JSON.stringify(state.filter((r) => !r.onDisk || r.status !== 'ready'))}`);
    assert.equal(cacheRows(artworkKeys([ids.zzyzx])).length, 0, 'the unmatched title has no pictures at all');
  });

  it('lists nothing, says so, and refuses to delete a title that still has its files', () =>
    withPage(async (page) => {
      assert.equal((await stack.api('library_counts')).missing, 0, 'no title is marked missing');
      assert.deepEqual(await stack.api('missing_media_list'), [], 'so the list is empty');

      await goto(page, '/settings');
      const nav = page.getByRole('navigation', { name: 'Settings sections' });
      await nav.getByRole('link', { name: 'Missing Media Manager' }).click();
      await page.waitForURL(/#\/settings\/missing$/);
      await page.getByRole('heading', { name: 'Missing Media Manager' }).waitFor();
      await page.getByText('No titles are marked Files missing').waitFor();
      await shot(page, '01-settings-section-nothing-missing');
      await page.getByRole('button', { name: 'Manage Missing Media' }).click();
      await page.waitForURL(/#\/settings\/missing\/manage$/);
      await page.getByRole('heading', { name: 'Nothing is missing' }).waitFor();
      assert.equal(await rows(page).count(), 0);
      assert.equal(await page.getByTestId('missing-delete').count(), 0, 'there is nothing to delete');
      await shot(page, '02-manager-empty');

      // a request that names a title with its files (a stale page, a mistake) is refused by the engine itself
      const before = footprint([ids.moons]);
      const report = await stack.api('missing_media_purge', { ids: [ids.moons] });
      assert.equal(report.removed, 0);
      assert.deepEqual(
        report.skipped.map((s) => [s.id, s.reason]),
        [[ids.moons, 'not-missing']],
      );
      assert.deepEqual(footprint([ids.moons]), before, 'nothing of it changed');
      assert.ok((await stack.api('media_details', { id: ids.moons })).title, 'and it is still in the library');
      await assert.rejects(stack.api('missing_media_purge', { ids: [] }), 'an empty request is refused');
    }));
});

/** What the titles that stay looked like before anything happened to the others. */
let survivorsBefore;
/** The state of the disk and the saved provider answers before the first purge. */
let libraryBefore;
let answersBefore;

describe('titles whose folders are deleted', () => {
  it('give some titles history first: favorites, watched episodes and a half-watched episode', () =>
    withPage(async (page) => {
      const ashes = await episodesOf(stack, TITLE.ashes);
      const quiet = await episodesOf(stack, TITLE.quiet);
      const moons = await episodesOf(stack, TITLE.moons);
      const kinoko = await episodesOf(stack, 'Kinoko Station');
      const ferry = await episodesOf(stack, 'Night Ferry');
      assert.ok(ashes.episodes.length >= 3 && quiet.episodes.length >= 3 && kinoko.episodes.length >= 4 && ferry.episodes.length >= 3);

      for (const media of [ashes.media, moons.media, kinoko.media]) await stack.api('media_favorite', { id: media.id, favorite: true });
      for (const episode of [ashes.episodes[0], quiet.episodes[0], quiet.episodes[1], moons.episodes[0], kinoko.episodes[0], kinoko.episodes[1], ferry.episodes[0]]) {
        await stack.api('episode_watched', { id: episode.id, watched: true });
      }
      await watchUntil(page, ashes.episodes[1].id, 40);
      await watchUntil(page, kinoko.episodes[3].id, 30);

      const items = (await stack.api('continue_watching', { limit: 50 })).map((c) => c.media.title);
      assert.ok(items.includes(TITLE.ashes) && items.includes('Kinoko Station'), `both are on "Continue watching": ${items}`);
      // marking watched writes progress; the history of viewing comes from the two real plays above
      assert.ok(footprint([ids.ashes]).watch_progress >= 2 && footprint([ids.ashes]).watch_history >= 1, `Ashes has progress and history to lose: ${JSON.stringify(footprint([ids.ashes]))}`);
      assert.equal(footprint([ids.ashes]).favorites, 1);

      survivorsBefore = footprint(survivorIds);
      assert.ok(
        survivorsBefore.watch_history >= 1 && survivorsBefore.watch_progress >= 4 && survivorsBefore.favorites >= 1,
        `the others have history too: ${JSON.stringify(survivorsBefore)}`,
      );
    }));

  it('leaves them in the library marked "Files missing" until somebody decides', async () => {
    answersBefore = answers();
    for (const folder of Object.values(FOLDER)) rmSync(path.join(stack.library, folder), { recursive: true, force: true });
    libraryBefore = listing(stack.library);
    assert.ok(Object.keys(libraryBefore).length >= 30, 'the other titles have their files');

    await rescan();
    const counts = await stack.api('library_counts');
    assert.equal(counts.missing, 6, 'six titles are marked');
    for (const key of Object.keys(TITLE)) {
      assert.equal((await stack.api('media_details', { id: ids[key] })).missingOnDisk, true, `${TITLE[key]} is marked missing`);
      assert.ok(footprint([ids[key]]).media_items === 1, `and is still in the library, not deleted (${TITLE[key]})`);
    }
    for (const id of survivorIds) assert.equal((await stack.api('media_details', { id })).missingOnDisk, false);
    assert.deepEqual(footprint(survivorIds), survivorsBefore, 'the rescan changed nothing about the others');
  });
});

describe('the Missing Media Manager', () => {
  it('is a section of Settings with a Manage Missing Media button that says how many titles are marked', () =>
    withPage(async (page) => {
      await goto(page, '/settings');
      const nav = page.getByRole('navigation', { name: 'Settings sections' });
      await nav.getByRole('link', { name: 'Missing Media Manager' }).waitFor();
      assert.equal(await nav.getByRole('link', { name: 'Missing Media Manager' }).count(), 1);
      await nav.getByRole('link', { name: 'Missing Media Manager' }).click();
      await page.getByRole('heading', { name: 'Missing Media Manager' }).waitFor();
      await page.getByText('6 titles marked Files missing').waitFor();
      await shot(page, '03-settings-section');
      await page.getByTestId('manage-missing').click();
      await page.waitForURL(/#\/settings\/missing\/manage$/);
      await page.getByRole('heading', { name: 'Manage Missing Media' }).waitFor();
    }));

  it('lists every missing title in its group with its poster, title, category and status', () =>
    withPage(async (page) => {
      await openManager(page);
      await waitForRows(page, 6);
      const groups = await page.getByTestId('missing-group').evaluateAll((els) => els.map((e) => [e.getAttribute('aria-label'), e.querySelectorAll('[data-testid="missing-row"]').length]));
      assert.deepEqual(groups, [
        ['Anime', 1],
        ['Anime Movies', 1],
        ['TV Series', 1],
        ['Movies', 3],
      ]);

      const kinds = { ashes: 'Anime', lantern: 'Anime Movie', quiet: 'TV Series', moons: 'Movie', zzyzx: 'Movie', lowTide: 'Movie' };
      for (const [key, kind] of Object.entries(kinds)) {
        const row = rowOf(page, TITLE[key]);
        await row.waitFor();
        const text = await row.innerText();
        assert.ok(text.includes(TITLE[key]), `${TITLE[key]} is named`);
        assert.ok(text.includes(kind), `${TITLE[key]} says it is a ${kind}: ${text}`);
        assert.ok(text.includes('Files missing'), `${TITLE[key]} says its files are missing`);
        assert.ok(text.includes(path.join(stack.library, FOLDER[key])), `${TITLE[key]} says which folder it was in: ${text}`);
        assert.equal(Number(await row.getAttribute('data-id')), ids[key]);
      }
      assert.ok((await rowOf(page, TITLE.ashes).innerText()).includes('Favorite'), 'a favorite says so');
      assert.ok(!(await rowOf(page, TITLE.lantern).innerText()).includes('Favorite'));

      // each matched title shows its own poster, really drawn by the browser; the unmatched one a typeset card
      const posters = await rows(page).evaluateAll((els) =>
        els.map((li) => {
          const art = li.querySelector('.art');
          const img = art?.querySelector('img');
          return { id: Number(li.getAttribute('data-id')), shown: art?.getAttribute('data-shown'), drawn: Boolean(img && img.complete && img.naturalWidth > 0) };
        }),
      );
      await waitFor(
        async () => {
          const now = await rows(page).evaluateAll((els) => els.map((li) => li.querySelector('.art')?.getAttribute('data-state')));
          return now.every((s) => s === 'ready' || s === 'failed' || s === 'none');
        },
        { timeout: 20_000, label: 'the posters to settle' },
      );
      const settled = await rows(page).evaluateAll((els) =>
        els.map((li) => {
          const art = li.querySelector('.art');
          const img = art?.querySelector('img');
          return { id: Number(li.getAttribute('data-id')), shown: art?.getAttribute('data-shown'), drawn: Boolean(img && img.complete && img.naturalWidth > 0) };
        }),
      );
      assert.equal(posters.length, 6);
      for (const key of ['ashes', 'lantern', 'quiet', 'moons', 'lowTide']) {
        const p = settled.find((s) => s.id === ids[key]);
        assert.equal(p.shown, 'own', `${TITLE[key]} shows its own poster`);
        assert.equal(p.drawn, true, `and the browser drew it (${TITLE[key]})`);
      }
      assert.notEqual(settled.find((s) => s.id === ids.zzyzx).shown, 'own', 'a title with no picture shows a stand-in, not somebody else’s picture');

      // the counter and the delete button before anything is chosen
      assert.equal(await text(counter(page)), '6 titles missing');
      assert.equal(await deleteButton(page).isDisabled(), true, 'Delete Selected waits for a selection');
      assert.equal(await page.getByRole('button', { name: 'Deselect All' }).isDisabled(), true);
      assert.equal(await page.getByRole('button', { name: 'Select All', exact: true }).isDisabled(), false);
      await shot(page, '04-manager-list');
    }));

  it('selects one title, several, a whole group, everything, and nothing, and the counter follows', () =>
    withPage(async (page) => {
      await openManager(page);
      await waitForRows(page, 6);

      await pick(page, TITLE.moons);
      assert.equal(await text(counter(page)), '1 of 6 selected');
      assert.equal(await deleteButton(page).isDisabled(), false);
      assert.match(await text(deleteButton(page)), /Delete Selected \(1\)/);
      assert.equal(await rowOf(page, TITLE.moons).getAttribute('data-selected'), 'true');

      await pick(page, TITLE.ashes, TITLE.lantern);
      assert.equal(await text(counter(page)), '3 of 6 selected');
      await rowOf(page, TITLE.moons).getByRole('checkbox').uncheck();
      assert.equal(await text(counter(page)), '2 of 6 selected');

      // a row is one big checkbox: clicking its text selects it, and the keyboard works too
      await rowOf(page, TITLE.quiet).locator('.mrow__title').click();
      assert.equal(await text(counter(page)), '3 of 6 selected');
      await rowOf(page, TITLE.zzyzx).getByRole('checkbox').focus();
      await page.keyboard.press('Space');
      assert.equal(await text(counter(page)), '4 of 6 selected');

      await page.getByRole('button', { name: 'Deselect All' }).click();
      assert.equal(await text(counter(page)), '6 titles missing');
      assert.equal(await deleteButton(page).isDisabled(), true);
      assert.equal(await page.locator('.mrow[data-selected]').count(), 0);

      // a group: its box is half-filled while only some of it is chosen, and filled when all of it is
      const movies = page.getByRole('region', { name: 'Movies' });
      const moviesBox = movies.getByRole('checkbox', { name: 'Select all Movies' });
      await pick(page, TITLE.moons);
      assert.equal(await moviesBox.evaluate((el) => el.indeterminate), true, 'one of three is a partial selection');
      await moviesBox.check();
      assert.equal(await text(counter(page)), '3 of 6 selected');
      assert.equal(await moviesBox.isChecked(), true);
      await moviesBox.uncheck();
      assert.equal(await text(counter(page)), '6 titles missing');

      await page.getByRole('button', { name: 'Select All', exact: true }).click();
      assert.equal(await text(counter(page)), '6 of 6 selected');
      assert.equal(await page.getByRole('button', { name: 'Select All', exact: true }).isDisabled(), true, 'nothing is left to select');
      assert.match(await text(deleteButton(page)), /Delete Selected \(6\)/);
      assert.equal(await page.locator('.mrow[data-selected]').count(), 6);
      await shot(page, '05-manager-all-selected');
      await page.getByRole('button', { name: 'Deselect All' }).click();
      assert.equal(await page.locator('.mrow[data-selected]').count(), 0);
    }));

  it('asks first, says how many titles and what happens, and changes nothing on Cancel', () =>
    withPage(async (page) => {
      await openManager(page);
      await waitForRows(page, 6);
      await pick(page, TITLE.ashes, TITLE.moons, TITLE.zzyzx);
      await deleteButton(page).click();

      const dialog = page.getByRole('dialog', { name: 'Delete 3 items permanently?' });
      await dialog.waitFor();
      const body = await dialog.innerText();
      assert.match(body, /permanently remove 3 items/i);
      assert.match(body, /cannot be undone/i);
      for (const title of [TITLE.ashes, TITLE.moons, TITLE.zzyzx]) assert.ok(body.includes(title), `the dialog names ${title}`);
      assert.ok(!body.includes(TITLE.quiet), 'and does not name a title that is not selected');
      assert.match(body, /Your video files and folders are never deleted/);
      assert.match(body, /watch history/i, 'it warns about the history that will be lost');
      assert.equal(await dialog.getByRole('button', { name: 'Delete 3 items permanently' }).count(), 1);
      assert.equal(await dialog.getByRole('button', { name: 'Cancel' }).evaluate((el) => el === document.activeElement), true, 'Cancel has the focus, so Enter cannot delete');
      await shot(page, '06-confirm-dialog');

      const before = { media: footprint(Object.values(ids)), keys: artworkKeys(Object.values(ids)), files: artworkFilesOnDisk(), answers: answers(), listing: listing(stack.library) };
      await dialog.getByRole('button', { name: 'Cancel' }).click();
      await dialog.waitFor({ state: 'detached' });
      assert.equal(await text(counter(page)), '3 of 6 selected', 'the selection is still there');

      // and so does Escape
      await deleteButton(page).click();
      await dialog.waitFor();
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'detached' });

      assert.equal(await rows(page).count(), 6);
      assert.equal((await stack.api('missing_media_list')).length, 6);
      assert.deepEqual(footprint(Object.values(ids)), before.media, 'no row changed');
      assert.deepEqual(artworkFilesOnDisk(), before.files, 'no picture was deleted');
      assert.deepEqual(answers(), before.answers, 'no saved answer was deleted');
      assert.deepEqual(listing(stack.library), before.listing, 'and the disk is as it was');
      assert.equal(await toast(page, 'Permanently removed').count(), 0);
    }));

  it('never deletes a title whose video files are back on the disk, and shows it live when a scan finds them', () =>
    withPage(async (page) => {
      await openManager(page);
      await waitForRows(page, 6);
      await quiet();

      // The folder comes back, but nothing has scanned it yet, so the title is still marked: still listed, still selectable.
      // (With the folder monitor on, the watcher would notice within a second and mark it available; the person's drive that
      // comes back between two scans is the same situation, so the monitor is switched off for this step.)
      await stack.api('settings_update', { patch: { library: { monitorFilesystem: false } } });
      await sleep(600);
      const back = writeVideo(clips, path.join(stack.library, FOLDER.lowTide, 'Low Tide at Midnight (2008).mkv'));
      await sleep(2000);
      await quiet();
      assert.equal((await stack.api('media_details', { id: ids.lowTide })).missingOnDisk, true, 'the title is still marked, although its file is back');
      assert.equal(await rowOf(page, TITLE.lowTide).count(), 1, 'and still listed');

      await pick(page, TITLE.lowTide);
      await deleteButton(page).click();
      const dialog = page.getByRole('dialog', { name: 'Delete 1 item permanently?' });
      await dialog.waitFor();
      const before = footprint([ids.lowTide]);
      await dialog.getByRole('button', { name: 'Delete 1 item permanently' }).click();

      const said = await firstToast(page);
      assert.match(said, /Nothing was removed/, `the notification says nothing was removed (it said: ${said})`);
      assert.match(said, /its files are on the disk again/);
      await dialog.waitFor({ state: 'detached' });
      assert.equal(await toast(page, 'Permanently removed').count(), 0, 'it did not claim to remove anything');
      assert.deepEqual(footprint([ids.lowTide]), before, 'every row of it is still there');
      assert.ok(existsSync(back) && statSync(back).size > 0, 'and so is its video file');
      assert.ok((await stack.api('media_details', { id: ids.lowTide })).title, 'it is in the library');
      assert.equal(await rowOf(page, TITLE.lowTide).count(), 1, 'and in the manager, which has not been told it is back yet');
      await shot(page, '07-nothing-removed');

      // The next scan finds the folder: the title stops being missing and leaves the manager without a reload.
      await stack.api('settings_update', { patch: { library: { monitorFilesystem: true } } });
      await waitFor(
        async () => {
          await rescan();
          return (await stack.api('media_details', { id: ids.lowTide })).missingOnDisk === false;
        },
        { timeout: 60_000, interval: 1000, label: 'the scan to find the folder again' },
      );
      await waitForRows(page, 5, 'the title that came back to leave the list');
      assert.equal(await rowOf(page, TITLE.lowTide).count(), 0);
      assert.equal((await stack.api('library_counts')).missing, 5);
      assert.equal(await text(counter(page)), '5 titles missing', 'the selection was dropped with it');

      // its folder goes away again, so that it can be one of the titles that are removed at the end
      rmSync(path.join(stack.library, FOLDER.lowTide), { recursive: true, force: true });
      await waitFor(
        async () => {
          await rescan();
          return (await stack.api('media_details', { id: ids.lowTide })).missingOnDisk === true;
        },
        { timeout: 60_000, interval: 1000, label: 'the title to be marked missing again' },
      );
      await waitForRows(page, 6, 'the title to be in the manager again');
      await quiet();
    }));

  it('deletes exactly the selected titles for good: rows, history, favorites, pictures and saved answers', () =>
    withPage(async (page) => {
      const gone = [ids.ashes, ids.moons, ids.zzyzx];
      const stay = [ids.lantern, ids.quiet, ids.lowTide, ...survivorIds];
      const goneKeys = artworkKeys(gone);
      const stayKeys = artworkKeys(stay);
      const exclusive = [...goneKeys].filter((k) => !stayKeys.has(k));
      assert.ok(exclusive.length >= 3, `the titles to go have pictures of their own (${exclusive.length})`);
      assert.ok(
        footprint(gone).watch_history >= 1 && footprint(gone).watch_progress >= 2 && footprint(gone).favorites >= 2,
        `and history, progress and favorites: ${JSON.stringify(footprint(gone))}`,
      );
      const stayBefore = footprint(stay);
      const stayCacheBefore = cacheRows(stayKeys);
      const filesBefore = artworkFilesOnDisk();
      const answersNow = answers();
      const diskBefore = listing(stack.library);
      const totalBefore = (await stack.api('library_counts')).all;
      const favoritesBefore = (await stack.api('library_counts')).favorites;

      await openManager(page);
      await waitForRows(page, 6);
      await quiet();
      await pick(page, TITLE.ashes, TITLE.moons, TITLE.zzyzx);
      await deleteButton(page).click();
      const dialog = page.getByRole('dialog', { name: 'Delete 3 items permanently?' });
      await dialog.waitFor();
      await dialog.getByRole('button', { name: 'Delete 3 items permanently' }).click();

      // the notification says how many titles were removed, and the list is redrawn at once
      const said = await firstToast(page);
      assert.match(said, /Permanently removed 3 items/, `the notification says three titles were removed (it said: ${said})`);
      assert.match(await toast(page, 'Permanently removed 3 items').innerText(), /video files were not touched/);
      await dialog.waitFor({ state: 'detached' });
      await waitForRows(page, 3);
      assert.deepEqual((await titlesListed(page)).sort(), [TITLE.lantern, TITLE.lowTide, TITLE.quiet].sort(), 'only the unselected titles are left');
      assert.equal(await text(counter(page)), '3 titles missing');
      assert.equal(await deleteButton(page).isDisabled(), true, 'the selection is gone');
      await shot(page, '08-after-partial-delete');

      // the database itself: nothing of them is left in any table
      assert.deepEqual(footprint(gone), Object.fromEntries(Object.keys(footprint(gone)).map((k) => [k, 0])), 'no row of the removed titles is left in any table');
      for (const key of ['ashes', 'moons', 'zzyzx']) {
        await assert.rejects(stack.api('media_details', { id: ids[key] }), (e) => e.code === 'not_found', `${TITLE[key]} is not found any more`);
        const episodes = await stack.api('media_episodes', { id: ids[key] }).catch(() => []);
        assert.equal(episodes.length, 0, `${TITLE[key]} has no episodes any more`);
      }

      // the pictures: their own files and cache rows are gone, nobody else's changed
      const leftOver = cacheRows(new Set(exclusive));
      assert.deepEqual(leftOver, [], `the cache rows of the removed titles are gone: ${explain(leftOver)}`);
      const filesAfter = artworkFilesOnDisk();
      const lost = filesBefore.filter((f) => !filesAfter.includes(f));
      assert.equal(lost.length, exclusive.length, `exactly the removed titles' picture files were deleted (${lost.length} of ${exclusive.length})`);
      assert.deepEqual(filesAfter.filter((f) => !filesBefore.includes(f)), [], 'and nothing new appeared');
      assert.deepEqual(cacheRows(stayKeys), stayCacheBefore, 'every picture the other titles use is still cached, as it was');
      assert.ok(cacheRows(stayKeys).every((r) => r.status !== 'ready' || r.onDisk), 'with its file');

      // the saved provider answers: only the removed titles' were deleted
      const answersAfter = answers();
      const dropped = answersNow.filter((a) => !answersAfter.includes(a));
      assert.ok(dropped.length >= 2, `answers saved for the removed titles were deleted (${dropped.length})`);
      const theirs = [PROVIDER_IDS.ashes, PROVIDER_IDS.moons].map((id) => new RegExp(`(^|[^0-9])${id}([^0-9]|$)`));
      const names = [TITLE.ashes, TITLE.moons, TITLE.zzyzx].map((t) => t.toLowerCase());
      for (const a of dropped) {
        assert.ok(theirs.some((re) => re.test(a)) || names.some((n) => a.toLowerCase().includes(n)), `only an answer about a removed title was deleted: ${a}`);
      }
      assert.deepEqual(answersAfter.filter((a) => !answersNow.includes(a)), [], 'and nothing was added');
      for (const key of ['lantern', 'quiet', 'lowTide']) {
        const re = new RegExp(`(^|[^0-9])${PROVIDER_IDS[key]}([^0-9]|$)`);
        assert.ok(answersAfter.some((a) => re.test(a)), `the saved details of ${TITLE[key]} are still there`);
      }

      // everybody else: every row, their history and favorites, exactly as before
      assert.deepEqual(footprint(stay), stayBefore, 'the other titles have every row they had');
      assert.deepEqual(listing(stack.library), diskBefore, 'no file on the disk was touched');
      assert.deepEqual((await stack.api('missing_media_list')).map((m) => m.id).sort(), [ids.lantern, ids.lowTide, ids.quiet].sort());

      // the application shows it everywhere
      const counts = await stack.api('library_counts');
      assert.equal(counts.all, totalBefore - 3, 'the library has three titles fewer');
      assert.equal(counts.missing, 3);
      assert.equal(counts.favorites, favoritesBefore - 2, 'two favorites went with their titles');
      const library = await stack.api('library_list', { query: { limit: 100 } });
      assert.equal(library.total, totalBefore - 3);
      assert.ok(![TITLE.ashes, TITLE.moons, TITLE.zzyzx].some((t) => library.items.some((m) => m.title === t)), 'none of them is in the library');
      for (const term of ['Ashes', 'Paper Moons', 'Zzyzx']) assert.deepEqual(await stack.api('search', { text: term, limit: 10 }), [], `a search for ${term} finds nothing`);
      const home = await stack.api('home');
      const onShelves = JSON.stringify(home).includes('"title":"Ashes of the Clockwork"') || JSON.stringify(home).includes('"title":"Paper Moons"');
      assert.equal(onShelves, false, 'the home page shelves do not show them');
      assert.ok(!(await stack.api('continue_watching', { limit: 50 })).some((c) => c.media.title === TITLE.ashes), 'nor "Continue watching"');
      assert.ok((await stack.api('continue_watching', { limit: 50 })).some((c) => c.media.title === 'Kinoko Station'), 'while the other title keeps its place there');

      await goto(page, '/anime');
      await waitFor(async () => (await page.locator('.lib-head__title .num').innerText()) === `${counts.anime + counts.animeMovies} titles`, { label: 'the anime page to count its titles' });
      assert.equal(await page.getByRole('link', { name: /^Ashes of the Clockwork/ }).count(), 0, 'the anime page does not show it');
      await goto(page, '/library');
      await waitFor(async () => (await page.locator('.lib-head__title .num').innerText()) === `${counts.all} titles`, { label: 'the library page to count its titles' });
      assert.equal(await page.getByRole('link', { name: /^Paper Moons/ }).count(), 0, 'the library page does not show it');
    }));

  it('deletes everything that is left with Select All, shows the empty state, and keeps the rest of the library whole', () =>
    withPage(async (page) => {
      const gone = [ids.lantern, ids.quiet, ids.lowTide];
      const goneKeys = artworkKeys(gone);
      const stayKeys = artworkKeys(survivorIds);
      const exclusive = [...goneKeys].filter((k) => !stayKeys.has(k));
      assert.ok(exclusive.length >= 3, `the last titles have pictures of their own (${exclusive.length})`);
      const stayBefore = footprint(survivorIds);
      const stayCacheBefore = cacheRows(stayKeys);
      const diskBefore = listing(stack.library);
      const totalBefore = (await stack.api('library_counts')).all;
      const filesBefore = artworkFilesOnDisk();

      await openManager(page);
      await waitForRows(page, 3);
      await quiet();
      await page.getByRole('button', { name: 'Select All', exact: true }).click();
      assert.equal(await text(counter(page)), '3 of 3 selected');
      await deleteButton(page).click();
      const dialog = page.getByRole('dialog', { name: 'Delete 3 items permanently?' });
      await dialog.waitFor();
      const body = await dialog.innerText();
      for (const title of [TITLE.lantern, TITLE.quiet, TITLE.lowTide]) assert.ok(body.includes(title), `the dialog names ${title}`);
      await dialog.getByRole('button', { name: 'Delete 3 items permanently' }).click();

      await toast(page, 'Permanently removed 3 items').waitFor();
      await page.getByRole('heading', { name: 'Nothing is missing' }).waitFor();
      assert.equal(await rows(page).count(), 0);
      assert.equal(await page.getByRole('button', { name: 'Back to Settings' }).count(), 1);
      await shot(page, '09-manager-empty-after-delete');

      assert.deepEqual(footprint(gone), Object.fromEntries(Object.keys(footprint(gone)).map((k) => [k, 0])), 'no row of them is left in any table');
      const leftOver = cacheRows(new Set(exclusive));
      assert.deepEqual(leftOver, [], `their pictures are gone from the cache: ${explain(leftOver)}`);
      const filesAfter = artworkFilesOnDisk();
      assert.equal(filesBefore.filter((f) => !filesAfter.includes(f)).length, exclusive.length, 'with their files');
      assert.deepEqual(cacheRows(stayKeys), stayCacheBefore, 'the pictures of the titles that stay are untouched');
      assert.deepEqual(footprint(survivorIds), stayBefore, 'and so are their rows, history, progress and favorites');
      assert.equal(footprint(survivorIds).watch_progress >= 1 && footprint(survivorIds).favorites >= 1, true);
      assert.deepEqual(listing(stack.library), diskBefore, 'no video file was touched');
      assert.ok(Object.keys(diskBefore).length >= 30);

      // nothing is left that mentions the removed titles at all: no row, no picture reference, no saved answer
      const left = sql('SELECT count(*) AS n FROM media_items WHERE id IN (?,?,?,?,?,?)', ...Object.values(ids).slice(0, 6))[0].n;
      assert.equal(left, 0, 'none of the six titles is in media_items');
      // no picture file is lying around without a cache row that owns it (no orphans), and no row points at a file that is gone
      const owned = new Set(sql('SELECT local_path FROM artwork_cache WHERE local_path IS NOT NULL').map((r) => path.basename(r.local_path)));
      assert.deepEqual(
        artworkFilesOnDisk().filter((f) => !owned.has(f)),
        [],
        'every picture file in the cache folder belongs to a cache row',
      );
      assert.deepEqual(
        sql(`SELECT cache_key FROM artwork_cache WHERE status = 'ready'`)
          .map((r) => r.cache_key)
          .filter((k) => !cacheRows(new Set([k]))[0]?.onDisk),
        [],
        'every ready cache row has its file',
      );
      const answersAfter = answers();
      for (const key of ['ashes', 'lantern', 'quiet', 'moons', 'lowTide']) {
        const re = new RegExp(`(^|[^0-9])${PROVIDER_IDS[key]}([^0-9]|$)`);
        assert.ok(!answersAfter.some((a) => re.test(a)), `no saved answer about ${TITLE[key]} is left`);
      }
      assert.ok(answersAfter.length >= 4, `the answers saved for the other titles are still there (${answersAfter.length})`);
      assert.equal(sql('PRAGMA foreign_key_check').length, 0, 'the database has no broken reference');
      assert.equal(sql('PRAGMA integrity_check')[0].integrity_check, 'ok', 'and is sound');

      const counts = await stack.api('library_counts');
      assert.equal(counts.all, totalBefore - 3);
      assert.equal(counts.missing, 0);
      assert.deepEqual(await stack.api('missing_media_list'), []);
      for (const id of survivorIds) assert.ok((await stack.api('media_details', { id })).title, 'the other titles still open');

      // the same title coming back later is simply a new title: nothing of the old one returns
      await goto(page, '/settings/missing');
      await page.getByText('No titles are marked Files missing').waitFor();
      await rescan();
      assert.equal((await stack.api('library_counts')).all, totalBefore - 3, 'a rescan does not bring the removed titles back');
    }));

  it('keeps working after all that: the rest of the library opens and plays', () =>
    withPage(async (page) => {
      await goto(page, '/library');
      const counts = await stack.api('library_counts');
      await waitFor(async () => (await page.locator('.lib-head__title .num').innerText()) === `${counts.all} titles`, { label: 'the library to show its titles' });
      const { media, episodes } = await episodesOf(stack, 'Night Ferry');
      await goto(page, `/media/${media.id}`);
      await page.getByRole('heading', { name: 'Night Ferry' }).first().waitFor();
      await goto(page, `/watch/${episodes[0].id}`);
      await waitFor(async () => (await stack.api('player_snapshot'))?.state === 'playing', { label: 'playback to start' });
      await stack.api('player_stop');
    }));
});

/** Text of a locator, quickly. */
function text(locator) {
  return locator.innerText({ timeout: 3000 });
}
