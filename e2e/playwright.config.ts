import { defineConfig, devices } from '@playwright/test';

/**
 * UI e2e against the mock Transport (issue #20): the browser version's pages, independent of a real
 * daemon (§9.4). The Electron shell was dropped 12/17 (TECH_DESIGN §9.5).
 * The preview server applies the production CSP, so a policy violation fails here first.
 */
const executablePath = process.env['PW_CHROMIUM_PATH'];

export default defineConfig({
  testDir: '.',
  // The real-daemon suite has its own config (real/playwright.config.ts).
  testIgnore: 'real/**',
  timeout: 20_000,
  fullyParallel: true,
  forbidOnly: process.env['CI'] !== undefined,
  reporter: process.env['CI'] === undefined ? 'list' : [['list'], ['github']],
  use: { trace: 'off' },
  projects: [
    {
      name: 'browser-mock',
      use: {
        baseURL: 'http://localhost:4173',
        ...devices['Desktop Chrome'],
        viewport: { width: 1440, height: 900 },
        ...(executablePath === undefined ? {} : { launchOptions: { executablePath } }),
      },
    },
  ],
  webServer: {
    command: 'pnpm --filter @captain/ui build:mock && pnpm --filter @captain/ui preview',
    url: 'http://localhost:4173',
    reuseExistingServer: process.env['CI'] === undefined,
    timeout: 60_000,
  },
});
