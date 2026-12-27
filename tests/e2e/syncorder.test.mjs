// Settings → Updates when the answer to "how is the update going?" arrives after the news that it is over.
//
// The page learns how an update goes from two places: the engine's own events (a stream that stays open) and a
// status it asks for, once, right after "Confirm". The two travel separately, so a status that was true a moment
// ago can get to the page after the events that came after it. A page that lays the status over what it has just
// been told shows an update that has finished as "Running", for good: nothing more is coming to correct it, and
// Confirm stays off. A browser test that waited for the panel to read "Done" saw exactly that now and then.
//
// Here the late answer is made to happen on purpose: the status the page asks for is held back until the update is
// over and the panel says so, and is then delivered as it was when the update was still running. The panel must
// not go back.
//
// The engine is the real one, the providers are the local fakes, the library is a demo of tiny real videos: nothing
// outside this computer is asked, and every folder is a temporary one.
import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { launchBrowser, newPage, setUpLibrary, startStack, waitFor } from './harness.mjs';

const PORTS = { port: 5240, mockPort: 4240 };

let stack;
let browser;

before(async () => {
  stack = await startStack(PORTS);
  browser = await launchBrowser();
  await setUpLibrary(stack);
});

after(async () => {
  await browser?.close();
  await stack?.stop();
});

/** Artwork the engine has not fetched yet answers 404; the page asks again later. That is not an error. */
const EXPECTED = [/Failed to load resource.*\/art\//s];

describe('an update whose status arrives late', () => {
  it('stays finished on the page when an older status of it comes in after the end', async () => {
    await stack.api('settings_update', { patch: { sync: { updateNewEpisodes: true, updateNewShows: true, refreshMetadata: false } } });
    const runBefore = (await stack.api('sync_status'))?.startedAt ?? null;

    const page = await newPage(browser);
    try {
      let armed = false;
      let held = 0;
      let deliver;
      const delivered = new Promise((resolve) => (deliver = resolve));
      await page.route('**/api/sync_status', async (route) => {
        if (!armed) {
          await route.continue().catch(() => undefined);
          return;
        }
        held += 1;
        await delivered;
        // the picture is of a moment before the end: the run as it stands now, taken back to where it was running
        const end = await stack.api('sync_status');
        const old = {
          ...end,
          state: 'running',
          finishedAt: null,
          operations: end.operations.map((op, i) => (i === 1 ? { ...op, state: 'running' } : op)),
        };
        await route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(old) }).catch(() => undefined);
      });

      await page.goto(`${stack.base}/#/settings/updates`);
      const confirm = page.getByRole('button', { name: 'Confirm', exact: true });
      await confirm.waitFor();
      await waitFor(async () => await confirm.isEnabled(), { label: 'Confirm to be on' });
      await page.waitForTimeout(1100); // the engine counts a run's start in whole seconds
      armed = true;
      await confirm.click();

      // the engine finishes, the events say so, the status the page asked for is still on its way
      await waitFor(
        async () => {
          const run = await stack.api('sync_status');
          return held >= 1 && run && run.startedAt !== runBefore && run.state !== 'running';
        },
        { timeout: 90_000, label: 'the update to finish with the page still waiting for its status' },
      );
      const panel = page.locator('.sp');
      const summary = page.locator('.sp__summary', { hasText: /^Finished:/ });
      await summary.waitFor({ timeout: 10_000 }).catch(async (e) => {
        throw new Error(`${e.message}\nthe panel says: ${JSON.stringify(await panel.innerText())}`);
      });
      assert.equal(await page.getByText('Running now').count(), 0, 'the panel knows the update is over before the late status comes');

      // the late status, as it was when the update was still running
      deliver();
      await page.waitForTimeout(900);
      const after = JSON.stringify(await panel.innerText());
      assert.equal(await page.getByText('Running now').count(), 0, `the late status did not bring "Running" back: ${after}`);
      assert.equal(await summary.count(), 1, `and the end of the update is still what the panel shows: ${after}`);
      assert.equal(await confirm.isEnabled(), true, 'Confirm is on again');
      assert.equal(await page.locator('.sp__op', { hasText: 'Update New Shows & Movies' }).getByText('Running', { exact: true }).count(), 0, 'no operation is shown running');

      const problems = page.problems.filter((p) => !EXPECTED.some((re) => re.test(p)));
      assert.deepEqual(problems, [], 'the page reported no script errors');
    } finally {
      await page.context().close();
    }
  });
});
