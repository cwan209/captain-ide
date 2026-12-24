// CI 12/23 (#1617): an agent whose terminal went with the daemon says so in a last hook. The next
// daemon took that hook for work the agent had in the background, and an idle agent spent a turn on
// hearing that it was lost. Real Claude's status line runs at any moment as well.
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, RUST_CAPI, world } from '../../harness.ts';

const dirs: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

/** A `capi` whose last hook of a session takes its time. */
function slowCapi(): string {
  const dir = mkdtempSync(join(tmpdir(), 'slow-capi-'));
  dirs.push(dir);
  const path = join(dir, 'capi');
  writeFileSync(path, `#!/bin/sh\n[ "$2" = SessionEnd ] && sleep 3\nexec '${RUST_CAPI}' "$@"\n`);
  chmodSync(path, 0o755);
  return path;
}

describe.skipIf(!realDaemonAvailable())('a hook under way when the daemon died', () => {
  test('is not work the idle agent had: it is not told to go on', { timeout: 90_000 }, async () => {
    const w = await world({
      agents: { worker: 'says-done' },
      env: { CAPTAIN_WORKER_HANDOVER: '1', CAPTAIN_CAP_PATH: slowCapi() },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Count lines'} --brief ${'b'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await expect
      .poll(
        async () => (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.length,
        { timeout: 40_000 },
      )
      .toBe(1);
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

    await w.daemon.kill9();
    await w.daemon.start();
    const { items } = await w.capJson<{ items: Run[] }>`run list --limit 100`;
    const next = items.find((r) => r.resumedFrom === run.id);
    await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
    // Long enough for the message to be typed.
    await new Promise((r) => setTimeout(r, 2500));

    const told = w.agentLog().filter((e) => e.t === 'input');
    expect(told.filter((e) => String(e['text']).includes('session was resumed'))).toEqual([]);
  });
});
