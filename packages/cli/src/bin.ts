import { readFileSync } from 'node:fs';
import { main } from './main.ts';

// The only place that touches process globals, so main() stays testable in-process.
process.exitCode = await main({
  argv: process.argv.slice(2),
  env: process.env,
  stdout: (t) => process.stdout.write(t),
  stderr: (t) => process.stderr.write(t),
  readFile: (p) => readFileSync(p, 'utf8'),
  readStdin: () => readFileSync(0, 'utf8'),
});
