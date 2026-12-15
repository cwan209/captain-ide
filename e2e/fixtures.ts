import { test as base, expect, type Page } from '@playwright/test';

/**
 * A page that fails the test on any console error or CSP violation: under the strict policy a
 * blocked style or script shows up only as a console message, not as an exception.
 */
export const test = base.extend<{ app: Page }>({
  app: async ({ page }, use) => {
    const problems: string[] = [];
    page.on('console', (m) => {
      if (m.type() === 'error') problems.push(`${m.text()} ${m.location().url}`);
    });
    page.on('pageerror', (e) => problems.push(e.message));
    await page.goto('/?latency=5');
    await use(page);
    expect(problems, 'console errors or CSP violations').toEqual([]);
  },
});

export { expect };
