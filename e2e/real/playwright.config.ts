import { defineConfig, devices } from '@playwright/test';

/**
 * The web UI against a real daemon (v2: the Rust one by default), not the mock Transport. Each test
 * gets a black-box world (test/blackbox/harness.ts): temp CAPTAIN_HOME, fake agent, temp repo, and
 * the daemon's own web server on a free port, signed in through `capi open --print`. The mock suite
 * (../playwright.config.ts) covers layout and states the fake agent cannot reach; this one covers the
 * wire: methods, events, terminals and auth as the daemon really answers them.
 */
process.env['CAPTAIN_BLACKBOX_REAL'] ??= '1';
process.env['CAPTAIN_BLACKBOX_IMPL'] ??= 'rust';
const executablePath = process.env['PW_CHROMIUM_PATH'];

export default defineConfig({
  testDir: '.',
  timeout: 60_000,
  expect: { timeout: 15_000 },
  fullyParallel: true,
  forbidOnly: process.env['CI'] !== undefined,
  reporter: process.env['CI'] === undefined ? 'list' : [['list'], ['github']],
  use: { trace: 'off' },
  projects: [
    {
      name: `real-${process.env['CAPTAIN_BLACKBOX_IMPL']}`,
      use: {
        ...devices['Desktop Chrome'],
        viewport: { width: 1440, height: 900 },
        ...(executablePath === undefined ? {} : { launchOptions: { executablePath } }),
      },
    },
  ],
});
