// Luke 12/22: "can I comment in the diff?" Comments on a task's diff reach the agent that did the
// work as one message. A finished task is open again for them; a reply in a thread only asks.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { CommentThread, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';
import { live, node, setIntent, until, workers } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const told = (w: World, task: string): string[] => {
  const f = join(dirname(w.home), 'told', task);
  if (!existsSync(f)) return [];
  return readFileSync(f, 'utf8')
    .split('\n=====\n')
    .filter((s) => s !== '');
};

const heard = (w: World, task: string, n: number) => Promise.resolve(told(w, task).length === n);

const on = (line: number, body: string) => ({
  path: 'src/a.rs',
  side: 'new',
  line,
  endLine: line,
  quote: `let n${String(line)} = 3;`,
  body,
});

interface Reviewed {
  threads: CommentThread[];
  to: string;
  reopened: boolean;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'comments on a diff',
  { timeout: 120_000 },
  () => {
    test('a finished task: one message, open again, then a reply that only asks', async () => {
      const w = await world({
        agents: { worker: 'writes-back' },
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '100' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Add retries'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      await setIntent(w, task.id, 'done');
      await until('the worker to stop', async () =>
        (await workers(w, task.id)).every((r) => !live(r)),
      );

      const two = JSON.stringify([on(3, '为什么是 3？'), on(9, 'rename this')]);
      const out = await w.capJson<Reviewed>`comment review ${task.id} --comments ${two}`;
      expect(out).toMatchObject({ to: 'agent', reopened: true });
      expect(out.threads.map((t) => t.code?.line)).toEqual([3, 9]);
      await until('the comments', () => heard(w, task.id, 2));
      const said = told(w, task.id)[1] ?? '';
      expect(said).toMatch(/^write allowed/);
      expect(said).toContain('src/a.rs:3:');
      expect(said).toContain('为什么是 3？');
      expect(said).toContain('rename this');
      expect((await node(w, task.id)).intent).toBe('todo');

      // The verifier checks what was asked, without the instructions around it.
      const { items } = await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`;
      const note = items.map((i) => i.text).find((t) => t.includes('the person typed')) ?? '';
      expect(note).toContain('comment on src/a.rs:9: rename this');
      expect(note).not.toContain('capi comment reply');

      await setIntent(w, task.id, 'done');
      await until('the worker to stop', async () =>
        (await workers(w, task.id)).every((r) => !live(r)),
      );
      await w.capJson`comment reply ${out.threads[0]?.id ?? ''} --body ${'and why not 4?'}`;
      await until('the reply', () => heard(w, task.id, 3));
      expect(told(w, task.id)[2]).toMatch(/^write refused/);
      expect(told(w, task.id)[2]).toContain('and why not 4?');
      expect((await node(w, task.id)).intent).toBe('done');
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
