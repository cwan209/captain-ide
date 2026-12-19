// #27 checkpoint/prime: Captain writes a checkpoint, its session ends after the turn, and a fresh
// session (not a resume) starts from `capi captain prime`. Runs with CAPTAIN_BLACKBOX_REAL=1.
import { readFileSync } from 'node:fs';
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Status {
  run: Run | null;
  mode: string;
  lastCheckpointAt: string | null;
}

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );

async function until<T>(fn: () => Promise<T | false>, what: string, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable())('captain checkpoint', { timeout: 90_000 }, () => {
  test('checkpoint → session ends after the turn → fresh session primed from it', async () => {
    const w = await world({ agents: { captain: 'captain-checkpoint' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Auth refactor'}`;
    const asked = await w.capJson<{
      ask: Ask;
    }>`ask create --body ${'Token TTL: 1h or 24h?'} --task-id ${task.id}`;
    await w.capJson`ask answer ${asked.ask.id} --text ${'24h'}`;
    expect((await w.capJson<Status>`captain status`).lastCheckpointAt).toBeNull();
    expect(await w.capJson<{ text: string }>`captain prime`).toMatchObject({ text: '' });

    const first = await w.capJson<{ runId: string }>`captain send ${'please checkpoint now'}`;
    const fresh = await until(async () => {
      const s = await w.capJson<Status>`captain status`;
      return s.run !== null && s.run.id !== first.runId && s.run.state === 'idle' ? s : false;
    }, 'fresh Captain session');
    // A new session, not a resume of the one that checkpointed.
    expect(fresh.run?.resumedFrom).toBeNull();
    expect(fresh.lastCheckpointAt).not.toBeNull();

    const prime = await w.capJson<{ text: string; checkpointId: string }>`captain prime`;
    expect(prime.text).toContain('Luke wants small PRs');
    expect(prime.text).toContain('Auth refactor');
    expect(prime.text).toContain('Token TTL: 1h or 24h? → 24h');
    // The fresh session was told the checkpoint first.
    const inputs = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']));
    expect(inputs.some((t) => t.includes('continuing from Captain checkpoint'))).toBe(true);
    await until(
      async () =>
        (await rows(w)).some((r) => r.includes('Fresh session: picked up the checkpoint.')),
      'fresh session answer',
    );
    expect(await rows(w)).toEqual(
      expect.arrayContaining([
        'user/assistant_text: Checkpoint written.',
        expect.stringMatching(/^system\/event: Fresh session from the checkpoint/),
      ]),
    );
  });

  // The TS daemon (frozen) never wrote these.
  test.skipIf(IMPL !== 'rust')(
    "the snapshot has each tree's PLAN.md, PLAN.tree.json and PLAN.comments.json (§5.7)",
    async () => {
      const w = await world();
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new ${'Fix login retries'} --phase draft`;
      const { task: leaf } = await w.capJson<{
        task: Task;
      }>`task new ${'Add backoff'} --parent ${root.id} --brief ${'Retry 3 times.'} --acceptance ${'tests'}`;
      await w.capJson`plan prose ${root.id} --prose ${'Backoff first.'} --expect-version 0`;
      await w.capJson`comment add ${leaf.id} --field brief --quote ${'3 times'} --body ${'why 3?'}`;

      const cp = await w.capJson<{
        files: string[];
      }>`captain checkpoint --note ${'n'} --rotate false`;
      const file = (name: string): string => {
        const hit = cp.files.find((f) => f.endsWith(`/plans/${root.id}/${name}`));
        if (hit === undefined) throw new Error(`no ${name} in ${cp.files.join(', ')}`);
        return readFileSync(hit, 'utf8');
      };
      const shown = await w.capJson<{ markdown: string }>`plan show ${root.id}`;
      expect(file('PLAN.md')).toBe(shown.markdown);
      expect(file('PLAN.md')).toContain('Backoff first.');
      const tree = JSON.parse(file('PLAN.tree.json')) as { nodes: { id: string }[] };
      expect(tree.nodes.map((n) => n.id).sort()).toEqual([root.id, leaf.id].sort());
      const comments = JSON.parse(file('PLAN.comments.json')) as {
        threads: { taskId: string; comments: { body: string }[] }[];
      };
      expect(comments.threads).toHaveLength(1);
      expect(comments.threads[0]).toMatchObject({
        taskId: leaf.id,
        comments: [{ body: 'why 3?' }],
      });
    },
  );
});
