import { defineConfig } from 'vitest/config';

// Coverage gate (docs/TECH_DESIGN.md §17.8). Per-package floors sit one point under the measured
// numbers rounded down: timing- and platform-dependent branches in daemon read 0.2 lower on the CI
// runner than locally, and a floor with no slack fails on that noise rather than on lost tests.
// `pnpm coverage:ratchet` raises a floor when a package improves; floors are never lowered to make
// a check pass.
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
        // vitest calls this whenever measured > floor, so keep the old floor when the slack would lower it.
        autoUpdate: ratchet
          ? (measured, previous) => Math.max(previous, Math.floor(measured) - 1)
          : false,
        'packages/protocol/src/**': { lines: 95, statements: 94, functions: 96, branches: 77 },
        'packages/core/src/**': { lines: 89, statements: 86, functions: 92, branches: 74 },
        'packages/adapters/src/**': { lines: 98, statements: 93, functions: 99, branches: 84 },
        'packages/daemon/src/**': { lines: 69, statements: 66, functions: 65, branches: 55 },
        'packages/cli/src/**': { lines: 72, statements: 71, functions: 71, branches: 62 },
        // ui and desktop are mostly exercised by the Playwright e2e job, which this gate does not
        // see; the floors only stop them sliding further.
        'packages/ui/src/**': { lines: 25, statements: 25, functions: 29, branches: 18 },
        'packages/desktop/src/**': { lines: 43, statements: 40, functions: 34, branches: 36 },
      },
    },
  },
});
