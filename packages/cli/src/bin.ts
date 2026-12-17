import { readFileSync } from 'node:fs';
import { main } from './main.ts';

// `capi … | head` closes the pipe early; that is the reader saying it has enough, not a crash.
process.stdout.on('error', (err: NodeJS.ErrnoException) => {
  if (err.code === 'EPIPE') process.exit(0);
  throw err;
});

// The only place that touches process globals, so main() stays testable in-process.
process.exitCode = await main({
  argv: process.argv.slice(2),
  env: process.env,
  stdout: (t) => process.stdout.write(t),
  stderr: (t) => process.stderr.write(t),
  readFile: (p) => readFileSync(p, 'utf8'),
  readStdin: () => readFileSync(0, 'utf8'),
});
