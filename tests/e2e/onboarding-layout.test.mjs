// The first-run screens, looked at the way tests/e2e/layout.test.mjs looks at the rest of the application:
// no text runs over other text, none leaves its box or the window, and what is cut short can be read in full.
//
// Each screen is audited at five window widths (the application does not stop a window that a tiling window manager
// makes narrower than the one it asks for). The person's folders are long on purpose: one of the two the walkthrough
// adds is named like nothing anyone would name a folder.
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { launchBrowser, newPage, sleep, startStack } from './harness.mjs';
import { auditPage } from './layoutAudit.mjs';

const WIDTHS = [1440, 1100, 860, 640, 420];
const HEIGHT = 900;
const SHOTS = process.env.SHOTS;

let stack;
let browser;
let scratch;
let longFolder;

before(async () => {
  scratch = mkdtempSync(path.join(tmpdir(), 'noir-onboarding-layout-'));
  stack = await startStack({ port: 5196, mockPort: 4196, args: ['--no-key'] });
  browser = await launchBrowser();
  longFolder = path.join(scratch, `a-folder-named-by-someone-who-never-heard-of-short-names-${'x'.repeat(110)}-and-then-some`);
  mkdirSync(longFolder, { recursive: true });
});

after(async () => {
  await browser?.close();
  await stack?.stop();
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

describe('the first-run screens', () => {
  it('keep their text apart, inside the window and readable at every width', async () => {
    const page = await newPage(browser, { width: WIDTHS[0], height: HEIGHT });
    const failures = [];
    const audit = async (name) => {
      for (const width of WIDTHS) {
        await page.setViewportSize({ width, height: HEIGHT });
        await sleep(300);
        if (SHOTS) {
          mkdirSync(SHOTS, { recursive: true });
          await page.screenshot({ path: path.join(SHOTS, `onboarding-${name}-${width}.png`) });
        }
        failures.push(...(await auditPage(page, { label: `[first run: ${name} @${width}]` })));
      }
      await page.setViewportSize({ width: WIDTHS[0], height: HEIGHT });
    };
    const addFolder = async (folder, shown) => {
      await page.getByLabel('Folder path').fill(folder);
      await page.getByRole('button', { name: 'Go', exact: true }).click();
      await page.getByRole('button', { name: 'Choose this folder' }).click();
      await page.getByRole('button', { name: 'Add this folder' }).click();
      await page.locator('.ob__added li').nth(shown - 1).waitFor();
    };
    try {
      await page.goto(`${stack.base}/`);
      await page.waitForURL(/#\/onboarding/);

      await page.getByRole('heading', { name: 'Welcome to NOIR' }).waitFor();
      // the table of what leaves the computer is filled in once the engine has answered
      await page.locator('.ob__table tbody tr').nth(2).waitFor();
      await audit('welcome');
      assert.equal(await page.locator('.ob__table tbody tr').count(), 3, 'the table lists the three services');

      await page.getByRole('button', { name: 'Next' }).click();
      await page.getByRole('heading', { name: 'Choose Your Media Folder' }).waitFor();
      await page.getByLabel('Folder path').waitFor();
      await audit('media folder');

      await addFolder(stack.library, 1);
      await addFolder(longFolder, 2);
      await audit('media folder, two folders added');

      await page.getByRole('button', { name: 'Next' }).click();
      await page.getByRole('heading', { name: 'Details for your titles' }).waitFor();
      await audit('details');

      await page.getByRole('button', { name: 'Next' }).click();
      await page.getByRole('heading', { name: 'How NOIR should behave' }).waitFor();
      await page.getByRole('switch', { name: 'Add new items automatically' }).waitFor();
      await audit('preferences');

      await page.getByRole('button', { name: 'Next' }).click();
      await page.getByRole('heading', { name: 'Your library is getting ready' }).waitFor();
      await audit('ready');
    } finally {
      await page.context().close();
    }
    assert.deepEqual(failures, [], `\n${failures.join('\n')}`);
  });
});
