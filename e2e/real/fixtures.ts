import { join } from 'node:path';
import { test as base, expect, type Page } from '@playwright/test';
import { REPO_ROOT, world, type World, type WorldOptions } from '../../test/blackbox/harness.ts';

export const UI_DIR = join(REPO_ROOT, 'packages/ui/dist-web');

/**
 * `w`: a black-box world whose daemon serves the built UI (pnpm --filter @captain/ui build:web).
 * `app`: a page signed in to it. Any console error or CSP violation fails the test, as in the mock
 * suite; so does an error a daemon call answered with, which the UI may only show as a toast.
 */
export const test = base.extend<{ worldOptions: WorldOptions; w: World; app: Page }>({
  worldOptions: [{}, { option: true }],
  w: async ({ worldOptions }, use) => {
    const w = await world({
      ...worldOptions,
      env: { CAPTAIN_WEB_PORT: '0', CAPTAIN_UI_DIR: UI_DIR, ...worldOptions.env },
    });
    try {
      await use(w);
    } finally {
      await w.close();
    }
  },
  app: async ({ page, w }, use, testInfo) => {
    const problems: string[] = [];
    page.on('console', (m) => {
      if (m.type() === 'error') problems.push(`${m.text()} ${m.location().url}`);
    });
    page.on('pageerror', (e) => problems.push(e.message));
    const r = await w.cap`open --print`;
    const url = /https?:\/\/\S+/.exec(r.stdout)?.[0];
    if (url === undefined)
      throw new Error(`capi open --print gave no link: ${r.stdout}${r.stderr}`);
    await page.goto(url);
    await expect(page.getByText(/daemon · epoch/)).toBeVisible();
    await use(page);
    // CI keeps the error context only as an artifact; the page's own words in the log are quicker.
    if (testInfo.status !== testInfo.expectedStatus) {
      process.stdout.write(`page text at failure:\n${await page.locator('body').innerText()}\n`);
    }
    expect(problems, 'console errors or CSP violations').toEqual([]);
  },
});

/** The app's own origin, for goto with a hash route after sign-in. */
export const origin = (page: Page): string => new URL(page.url()).origin;

export { expect };
