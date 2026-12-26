import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/**
 * A PATH whose `ps` takes `seconds` longer, as on a busy machine. After the spawn the daemon asks it
 * for the start time, and only then the run's row says that it runs: until then it stays `queued`.
 */
export function pathWithSlowPs(seconds: number): string {
  const slow = mkdtempSync(join(tmpdir(), 'slow-ps-'));
  const ps = spawnSync('sh', ['-c', 'command -v ps']).stdout.toString().trim();
  const script = `#!/bin/sh\nsleep ${String(seconds)}\nexec ${ps} "$@"\n`;
  writeFileSync(join(slow, 'ps'), script, { mode: 0o755 });
  return `${slow}:${process.env['PATH'] ?? '/usr/bin:/bin'}`;
}
