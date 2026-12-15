import { defineConfig } from 'vitest/config';

// Black-box layer (docs/TECH_DESIGN.md §17.2): real processes, temp dirs, sockets. Slower than unit
// tests and kept out of `pnpm verify`; CI runs it as its own job.
export default defineConfig({
  test: {
    include: ['test/**/*.test.ts'],
    globalSetup: ['test/blackbox/global-setup.ts'],
    testTimeout: 30_000,
    hookTimeout: 30_000,
  },
});
