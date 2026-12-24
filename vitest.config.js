import { defineConfig } from 'vitest/config';

// Coverage gate (docs/TECH_DESIGN.md §17.8). Per-package floors sit one point under the measured
// numbers rounded down, so noise between machines does not fail them.
// `pnpm coverage:ratchet` raises a floor when a package improves; floors are never lowered to make
// a check pass.
const ratchet = process.env.COVERAGE_RATCHET === '1';

export default defineConfig({
  test: {
    include: ['packages/*/test/**/*.test.ts', 'scripts/**/*.test.ts'],
    coverage: {
      enabled: true,
      provider: 'v8',
      // Every source file counts, loaded by a test or not: a new untested file lowers the number.
      include: ['packages/*/src/**/*.ts'],
      reporter: ['text-summary', 'json-summary'],
      reportsDirectory: 'coverage',
      thresholds: {
        // vitest calls this whenever measured > floor, so keep the old floor when the slack would lower it.
        autoUpdate: ratchet
          ? (measured, previous) => Math.max(previous, Math.floor(measured) - 1)
          : false,
        'packages/protocol/src/**': { lines: 95, statements: 94, functions: 96, branches: 77 },
      },
    },
  },
});
