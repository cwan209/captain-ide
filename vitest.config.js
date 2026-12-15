import { defineConfig } from 'vitest/config';

// Coverage gate (docs/TECH_DESIGN.md §17.8). Per-package floors sit at the measured numbers rounded
// down, so the gate passes today and any drop fails. `pnpm coverage:ratchet` raises a floor when a
// package improves; floors are never lowered to make a check pass.
const ratchet = process.env.COVERAGE_RATCHET === '1';

export default defineConfig({
  test: {
    include: ['packages/*/test/**/*.test.ts'],
    coverage: {
      enabled: true,
      provider: 'v8',
      // Every source file counts, loaded by a test or not: a new untested file lowers the number.
      include: ['packages/*/src/**/*.{ts,tsx}'],
      reporter: ['text-summary', 'json-summary'],
      reportsDirectory: 'coverage',
      thresholds: {
        autoUpdate: ratchet ? (measured) => Math.floor(measured) : false,
        'packages/protocol/src/**': { lines: 96, statements: 95, functions: 97, branches: 78 },
        'packages/core/src/**': { lines: 90, statements: 87, functions: 93, branches: 75 },
        'packages/adapters/src/**': { lines: 99, statements: 94, functions: 100, branches: 85 },
        'packages/daemon/src/**': { lines: 70, statements: 67, functions: 66, branches: 56 },
        'packages/cli/src/**': { lines: 73, statements: 72, functions: 72, branches: 63 },
        // ui and desktop are mostly exercised by the Playwright e2e job, which this gate does not
        // see; the floors only stop them sliding further.
        'packages/ui/src/**': { lines: 26, statements: 26, functions: 30, branches: 19 },
        'packages/desktop/src/**': { lines: 44, statements: 41, functions: 35, branches: 37 },
      },
    },
  },
});
