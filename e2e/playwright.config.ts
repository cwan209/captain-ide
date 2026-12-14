import { defineConfig, devices } from '@playwright/test';

/**
 * UI e2e against the mock Transport (issue #20). The same specs will run against the Electron and
 * browser shells once those talk to a real daemon (§9.4); the mock keeps them independent of it.
 * The preview server applies the production CSP, so a policy violation fails here first.
 */
const executablePath = process.env['PW_CHROMIUM_PATH'];

export default defineConfig({
  testDir: '.',
  timeout: 20_000,
  fullyParallel: true,
  forbidOnly: process.env['CI'] !== undefined,
  reporter: process.env['CI'] === undefined ? 'list' : [['list'], ['github']],
  use: {
    baseURL: 'http://localhost:4173',
    trace: 'off',
    ...devices['Desktop Chrome'],
    viewport: { width: 1440, height: 900 },
    ...(executablePath === undefined ? {} : { launchOptions: { executablePath } }),
  },
  webServer: {
    command: 'pnpm --filter @captain/ui build:mock && pnpm --filter @captain/ui preview',
    url: 'http://localhost:4173',
    reuseExistingServer: process.env['CI'] === undefined,
    timeout: 60_000,
  },
});
