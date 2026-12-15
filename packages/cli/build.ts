// Bundle the capi CLI into one file: no TypeScript at runtime, one module graph to load (§9.3 cold start).
import { build } from 'esbuild';
import { chmodSync } from 'node:fs';

const outfile = new URL('./dist/capi.mjs', import.meta.url).pathname;
await build({
  entryPoints: [new URL('./src/bin.ts', import.meta.url).pathname],
  outfile,
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node22',
  minify: true,
  legalComments: 'none',
  banner: { js: '#!/usr/bin/env node' },
  logLevel: 'warning',
});
chmodSync(outfile, 0o755);
