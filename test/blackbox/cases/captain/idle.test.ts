// Captain must not burn sessions while nobody talks to it: no checkpoint rotation when idle, its
// questions to the person go to Needs you and expire, and an answer reaches whichever Captain runs
// now. Runs with CAPTAIN_BLACKBOX_REAL=1.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Status {
  run: Run | null;
  lastCheckpointAt: string | null;
}

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );

const inputs = (w: World, text: string) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']))
    .filter((t) => t.includes(text)).length;

const captainAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --route-to user`).items.filter(
    (a) => a.author === 'captain',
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

const idleCaptain = async (w: World, not: string | null) =>
  until(async () => {
    const s = await w.capJson<Status>`captain status`;
    return s.run !== null && s.run.id !== not && s.run.state === 'idle' ? s : false;
  }, 'idle Quoll');

describe.skipIf(!realDaemonAvailable())('captain idle', { timeout: 90_000 }, () => {
  test('checkpoints after activity, never while idle', async () => {
    const w = await world({
      agents: { captain: 'captain-asks' },
      env: { CAPTAIN_CHECKPOINT_EVERY_MIN: '0.01', CAPTAIN_TEST_CAPTAIN_TICK_MS: '200' },
    });
    const first = await w.capJson<{ runId: string }>`captain send ${'hello'}`;
    // The message counts as activity, so the due checkpoint happens and a fresh session follows.
    const fresh = await idleCaptain(w, first.runId);
    expect(fresh.lastCheckpointAt).not.toBeNull();
    await until(
      () => Promise.resolve(inputs(w, 'continuing from Quoll checkpoint') === 1),
      'fresh session',
    );
    expect(inputs(w, 'Checkpoint time')).toBe(1);
    const prime = await w.capJson<{ text: string }>`captain prime`;
    expect(prime.text).toMatch(/The person last wrote to you at \d{4}-/);

    // Nobody writes: the interval passes many times over, and nothing rotates.
    await new Promise((r) => setTimeout(r, 4_000));
    const still = await w.capJson<Status>`captain status`;
    expect(still.run?.id).toBe(fresh.run?.id);
    expect(still.lastCheckpointAt).toBe(fresh.lastCheckpointAt);
    expect(inputs(w, 'Checkpoint time')).toBe(1);

    // The person writes again: the next checkpoint is due again.
    await w.capJson`captain send ${'hello again'}`;
    const second = await idleCaptain(w, fresh.run?.id ?? null);
    expect(second.lastCheckpointAt).not.toBe(fresh.lastCheckpointAt);
    expect(inputs(w, 'Checkpoint time')).toBe(2);
  });

  test('a long conversation nobody goes on with is replaced before reading it gets dear', async () => {
    const w = await world({
      agents: { captain: 'captain-spend' },
      env: {
        CAPTAIN_CHECKPOINT_IDLE_MIN: '0.05',
        CAPTAIN_CHECKPOINT_IDLE_CTX_PCT: '5',
        CAPTAIN_TEST_CAPTAIN_TICK_MS: '200',
      },
    });
    await w.capJson`captain send ${'hello'}`;
    await until(
      () => Promise.resolve(inputs(w, 'Checkpoint time (nobody wrote for a while)') === 1),
      'the checkpoint',
    );
    // Asked once, whatever comes of it: nobody has written since.
    await new Promise((r) => setTimeout(r, 5_000));
    expect(inputs(w, 'Checkpoint time')).toBe(1);
  });

  test('a conversation that begins as full as the last one is not replaced again', async () => {
    const w = await world({
      agents: { captain: 'captain-full' },
      env: { CAPTAIN_CHECKPOINT_AT_CTX_PCT: '5', CAPTAIN_TEST_CAPTAIN_TICK_MS: '1000' },
    });
    const first = await w.capJson<{ runId: string }>`captain send ${'hello'}`;
    const fresh = await idleCaptain(w, first.runId);
    await new Promise((r) => setTimeout(r, 5_000));
    expect(inputs(w, 'Checkpoint time')).toBe(1);
    expect((await w.capJson<Status>`captain status`).run?.id).toBe(fresh.run?.id);
  });

  test("Quoll's question goes to Needs you and expires unanswered", async () => {
    const w = await world({
      agents: { captain: 'captain-asks' },
      env: { CAPTAIN_ASK_TTL_H: '0.0005', CAPTAIN_TEST_CAPTAIN_TICK_MS: '200' },
    });
    await w.capJson`captain send ${'we need a decision on the VPN'}`;
    const [asked] = await until(async () => {
      const a = await captainAsks(w);
      return a.length > 0 ? a : false;
    }, 'ask from Quoll');
    expect(asked).toMatchObject({
      kind: 'question',
      routeTo: 'user',
      body: 'Self-host WireGuard or use Tailscale?',
    });
    await until(
      async () => (await captainAsks(w)).every((a) => a.state === 'dismissed'),
      'ask expired',
      15_000,
    );
    // Who closed it and why is on the ask itself (#103 follow-up), not only in the event.
    const [expired] = await captainAsks(w);
    expect(expired?.closedBy).toBe('system');
    expect(expired?.closeReason).toMatch(/^expired/);
    await until(
      async () => (await rows(w)).includes('user/assistant_text: Asked in Needs you.'),
      'reply',
    );
  });

  test('an answer reaches Quoll after it resumed as a new run', async () => {
    const w = await world({ agents: { captain: 'captain-asks' } });
    const sent = await w.capJson<{ runId: string }>`captain send ${'need a decision'}`;
    const [asked] = await until(async () => {
      const a = await captainAsks(w);
      return a.length > 0 ? a : false;
    }, 'ask from Quoll');
    expect(asked?.state).toBe('open');
    await idleCaptain(w, null);

    await w.daemon.kill9();
    await w.daemon.start();
    const resumed = await idleCaptain(w, sent.runId);
    expect(resumed.run?.resumedFrom).toBe(sent.runId);

    await w.capJson`ask answer ${asked?.id ?? ''} --text ${'Tailscale'}`;
    await until(
      () => Promise.resolve(inputs(w, 'Answer to your question') === 1),
      'answer delivered',
    );
    const answer = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']))
      .find((t) => t.includes('Answer to your question'));
    expect(answer).toContain('Tailscale');
  });

  test('words on a card no agent waits on reach Quoll', async () => {
    // Mac mini 12/23: what the person typed on a card of the daemon went nowhere, and the card
    // was gone.
    const ws = mkdtempSync(join(tmpdir(), 'captain-ws-'));
    const repo = join(ws, 'alpha');
    execFileSync('git', ['init', '-q', '-b', 'main', repo]);
    const commit = ['commit', '-q', '--allow-empty', '-m', 'init'];
    execFileSync('git', ['-C', repo, '-c', 'user.name=t', '-c', 'user.email=t@t', ...commit]);
    const w = await world({
      agents: { captain: 'captain-asks', worker: 'idle' },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '2000' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Rates'} --repo alpha --phase draft --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`plan approve ${task.id} --expect-version ${task.version}`;
    // Before the scheduler gets to it.
    rmSync(repo, { recursive: true, force: true });
    const card = await until(async () => {
      const open = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      return open.find((a) => a.body.startsWith('Quoll could not start')) ?? false;
    }, 'the card of a task that cannot start');

    await w.capJson`ask answer ${card.id} --text ${'Drop it, I deleted that repo'}`;
    await until(() => Promise.resolve(inputs(w, 'Drop it, I deleted that repo') === 1), 'words');
    const said = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']))
      .find((t) => t.includes('Drop it'));
    expect(said).toMatch(/> Needs-you card of task t_\w+: Quoll could not start .*Rates/);
  });

  test('an answer given while Quoll is off starts it and reaches it', async () => {
    // Desktop acceptance 12/20 (Rust daemon; the TS daemon is frozen): the answer went only to a live Captain run, so one given while
    // Captain was stopped was dropped and Captain never heard it.
    const w = await world({ agents: { captain: 'captain-asks' } });
    const sent = await w.capJson<{ runId: string }>`captain send ${'need a decision'}`;
    const [asked] = await until(async () => {
      const a = await captainAsks(w);
      return a.length > 0 ? a : false;
    }, 'ask from Quoll');
    await idleCaptain(w, null);
    await w.capJson`run stop ${sent.runId} --yes`;
    await until(async () => {
      const s = await w.capJson<Status>`captain status`;
      return s.run?.id !== sent.runId || s.run.state === 'killed' ? true : false;
    }, 'Quoll off');

    await w.capJson`ask answer ${asked?.id ?? ''} --text ${'Tailscale'}`;
    await until(
      () => Promise.resolve(inputs(w, 'Answer to your question') === 1),
      'answer delivered',
    );
    const s = await w.capJson<Status>`captain status`;
    expect(s.run?.id).not.toBe(sent.runId);
  });
});
