// Mac mini 12/17: a host the sandbox refused reached nobody. Claude's own network prompt cannot be
// answered by a hook, so Captain files a Needs-you ask that names the host and says where to answer;
// it closes once the agent moves on.
import { decidableInCaptain, type Ask, type Run, type Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 20_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const asksOf = async (w: World, taskId: string, state = 'open') =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId} --state ${state}`).items;

describe.skipIf(!realDaemonAvailable())('refused network host', { timeout: 60_000 }, () => {
  test('asks the person, naming the host, and closes once the agent moves on', async () => {
    const w = await world({ agents: { worker: 'network-refused' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Fetch a page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the network ask', async () => (await asksOf(w, task.id)).length > 0);
    const [ask] = await asksOf(w, task.id);
    expect(ask?.kind).toBe('permission');
    expect(ask?.body).toContain('example.com:443');
    expect(ask?.body).toContain('ctrl+x o');
    // No hook can answer it, so no client may offer allow/deny.
    expect(ask === undefined ? true : decidableInCaptain(ask)).toBe(false);
    expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.state).toBe('idle');

    await w.capJson`run send ${run.id} --text ${'do without it'}`;
    await until('the ask to close', async () => (await asksOf(w, task.id)).length === 0);
  });
});
