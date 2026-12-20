// A host the agent's Bash sandbox refused (Mac mini 12/17, desktop dogfood #603). Claude 2.1.353
// ends the turn and leaves its own prompt drawn under it; only a Notification hook says so, and the
// prompt names the host. Captain files a Needs-you card in Chinese naming the host and the task:
// Allow presses ctrl+x o (this run only, Claude retries by itself), Deny presses ctrl+x d and tells
// the agent. The card stays open while the agent goes on, and closes when answered or the run ends.
import { decidableInCaptain, type Ask, type Run, type Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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

const keys = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'keys')
    .map((e) => e['text']);
// The fake agent reads its pty in cooked mode, so a lone ctrl+x key waits in the line buffer and
// shows only as the terminal's echo ("^Xo"); real Claude reads raw keys.
async function pressed(w: World, run: Run, key: string): Promise<boolean> {
  if (keys(w).includes(`ctrl+x ${key}`)) return true;
  const { text } = await w.capJson<{ text: string }>`run screen ${run.id}`;
  return text.includes(`^X${key}`);
}
const typed = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));

async function refused(script: string): Promise<{ w: World; task: Task; run: Run; ask: Ask }> {
  const w = await world({ agents: { worker: script } });
  const { task } = await w.capJson<{ task: Task }>`task new ${'Fetch a page'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('the network card', async () => (await asksOf(w, task.id)).length > 0);
  const [ask] = await asksOf(w, task.id);
  if (ask === undefined) throw new Error('no card');
  return { w, task, run, ask };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'refused network host',
  { timeout: 60_000 },
  () => {
    test('a Chinese card names the host and task; Allow answers the prompt with ctrl+x o', async () => {
      const { w, task, run, ask } = await refused('network-refused-reports');
      expect(ask.kind).toBe('permission');
      expect(ask.body).toContain('example.com');
      expect(ask.body).not.toContain('example.com:443');
      expect(ask.body).toContain('Fetch a page');
      expect(ask.body).toContain('沙箱');
      expect(decidableInCaptain(ask)).toBe(true);
      // The agent going on does not close it: the prompt still waits.
      await new Promise((r) => setTimeout(r, 1500));
      expect((await asksOf(w, task.id)).map((a) => a.id)).toEqual([ask.id]);

      await w.capJson`ask decide ${ask.id} --decision allow`;
      await until('ctrl+x o', () => pressed(w, run, 'o'));
      expect(await asksOf(w, task.id)).toEqual([]);
      // Claude retries by itself once the prompt is answered: nothing typed.
      expect(typed(w).some((t) => t.includes('network access'))).toBe(false);
    });

    test('Deny answers the prompt with ctrl+x d and tells the agent', async () => {
      const { w, run, ask } = await refused('network-refused-reports');
      await w.capJson`ask decide ${ask.id} --decision deny`;
      await until('ctrl+x d', () => pressed(w, run, 'd'));
      await until('the agent told', () =>
        Promise.resolve(
          typed(w).some((t) => t.includes('did not allow network access to example.com')),
        ),
      );
    });

    test('with the prompt gone, Allow tells the agent to retry', async () => {
      const { w, run, ask } = await refused('network-refused');
      await w.capJson`ask decide ${ask.id} --decision allow`;
      await until('the agent told', () =>
        Promise.resolve(typed(w).some((t) => t.includes('allowed network access to example.com'))),
      );
      expect(await pressed(w, run, 'o')).toBe(false);
    });

    test('the card closes when the run ends', async () => {
      const { w, task, run } = await refused('network-refused-reports');
      await w.capJson`run stop ${run.id} --yes`;
      await until('the card to close', async () => (await asksOf(w, task.id)).length === 0);
    });

    test('a prompt under an ended turn gets its card at once, with no handover reminder (#636)', async () => {
      const w = await world({
        agents: { worker: 'network-prompt-silent' },
        env: { CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Pages'} --brief ${'b'}`;
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Fetch a page'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      const started = Date.now();
      await w.capJson`run start ${task.id}`;
      await until('the network card', async () => (await asksOf(w, task.id)).length > 0, 10_000);
      expect(Date.now() - started).toBeLessThan(10_000);
      const [ask] = await asksOf(w, task.id);
      expect(ask?.body).toContain('example.org');
      expect(ask?.body).not.toMatch(/r_[0-9a-f]{8}/u);
      await new Promise((r) => setTimeout(r, 3000));
      expect(typed(w).some((t) => t.includes('is still todo'))).toBe(false);
    });

    test('a refusal mid-turn gets its card at once; Allow is keyed when the prompt comes (#636)', async () => {
      const { w, task, run, ask } = await refused('network-refused-midturn');
      expect(ask.body).toContain('example.com');
      // Its own question about the same host is refused: the card already asks.
      await until('the agent’s question tried', () =>
        Promise.resolve(
          w
            .agentLog()
            .some(
              (e) =>
                e.t === 'hook' &&
                e['event'] === 'PostToolUse' &&
                JSON.stringify(e).includes('ask create'),
            ),
        ),
      );
      expect((await asksOf(w, task.id)).map((a) => a.id)).toEqual([ask.id]);
      // Still mid-turn: allowing now types nothing, since a message would close the prompt.
      await w.capJson`ask decide ${ask.id} --decision allow`;
      await until('the card closed', async () => (await asksOf(w, task.id)).length === 0);
      expect(typed(w).some((t) => t.includes('network access'))).toBe(false);
      await until('ctrl+x o at the turn’s end', () => pressed(w, run, 'o'));
    });
  },
);
