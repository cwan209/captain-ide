// #27 checkpoint/prime: Captain writes a checkpoint, its session ends after the turn, and a fresh
// session (not a resume) starts from `capi captain prime`. Runs with CAPTAIN_BLACKBOX_REAL=1.
import { readFileSync } from 'node:fs';
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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

const idle = (w: World) =>
  until(async () => {
    const s = await w.capJson<Status>`captain status`;
    return s.run?.state === 'idle' ? s : false;
  }, 'idle Quoll');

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
    }, 'fresh Quoll session');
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
    expect(inputs.some((t) => t.includes('continuing from Quoll checkpoint'))).toBe(true);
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

  test('what the person sends while Quoll checkpoints is answered, once, and the fresh session knows', async () => {
    const w = await world({ agents: { captain: 'captain-slow-checkpoint' } });
    await w.capJson`captain send ${'need a decision'}`;
    const asked = await until(async () => {
      const open = await w.capJson<{ items: Ask[] }>`ask list --state open`;
      return open.items[0] ?? false;
    }, 'the question');
    const last = await w.capJson<{ runId: string }>`captain send ${'please checkpoint'}`;
    await until(
      async () => (await w.capJson<Status>`captain status`).lastCheckpointAt !== null,
      'the checkpoint',
    );
    // Its turn goes on: both wait behind it, in a session that is about to end.
    await w.capJson`ask answer ${asked.id} --text ${'Tailscale'}`;
    await w.capJson`captain send ${'a second thought'}`;
    await until(
      async () => (await rows(w)).includes('user/assistant_text: Thought about it.'),
      'the answer to the message',
    );
    await until(
      async () => (await rows(w)).some((r) => r.endsWith('assistant_text: Tailscale it is.')),
      'the answer about the decision',
    );
    const brief = await until(
      async () =>
        (await rows(w)).find((r) => r.includes('Continue from the checkpoint above')) ?? false,
      'the fresh session',
    );
    expect(brief).toContain('The person: a second thought');
    expect(brief).toContain('Tailscale');
    const now = await idle(w);
    expect(now.run?.id).not.toBe(last.runId);
    const all = await rows(w);
    expect(all.filter((r) => r === 'user/user_text: a second thought')).toHaveLength(1);
    expect(all.filter((r) => r.endsWith(': Thought about it.'))).toHaveLength(1);
  });

  // The app writes to the live run with `run.send`, which the chat hears of only from the prompt's
  // hook: these lay in the ended session's directory, and the fresh one heard of nothing new.
  test.each([
    ['dock', {}],
    ['terminal', { CAPTAIN_CAPTAIN_TERMINAL: '1' }],
  ])('what the app sends while Quoll checkpoints is answered, in order (%s)', async (_, env) => {
    const w = await world({ agents: { captain: 'captain-slow-checkpoint' }, env });
    const last = await w.capJson<{ runId: string }>`captain send ${'please checkpoint'}`;
    await until(
      async () => (await w.capJson<Status>`captain status`).lastCheckpointAt !== null,
      'the checkpoint',
    );
    await w.capJson`run send ${last.runId} --text ${'a second thought'}`;
    await w.capJson`run send ${last.runId} --text ${'Tailscale then'}`;
    await until(
      async () => (await rows(w)).includes('user/assistant_text: Tailscale it is.'),
      'the answer to the later message',
    );
    const now = await idle(w);
    expect(now.run?.id).not.toBe(last.runId);
    const all = await rows(w);
    const at = (row: string): number => all.indexOf(row);
    for (const row of [
      'user/user_text: a second thought',
      'user/user_text: Tailscale then',
      'user/assistant_text: Thought about it.',
      'user/assistant_text: Tailscale it is.',
    ])
      expect(all.filter((r) => r === row)).toHaveLength(1);
    expect(at('user/user_text: a second thought')).toBeLessThan(
      at('user/user_text: Tailscale then'),
    );
    expect(at('user/assistant_text: Thought about it.')).toBeLessThan(
      at('user/assistant_text: Tailscale it is.'),
    );
  });

  // The TS daemon (frozen) never wrote these.
  test("the snapshot has each tree's PLAN.md, PLAN.tree.json and PLAN.comments.json (§5.7)", async () => {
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
  });
});
