// Exploratory TP4 (12/23): a task marked done by hand kept its commits on its own branch, with no PR
// and no word about it. The person is told and can have the PR opened; nothing goes out before that.
import { execFileSync } from 'node:child_process';
import { basename, dirname, relative } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const OFFER = 'Its commits are only on the branch';

const offers = async (w: World, id: string) =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${id}`).items.filter((a) =>
    a.body.includes(OFFER),
  );

const gh = (w: World, verb: string) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === verb);

const heads = (w: World, branch: string) =>
  execFileSync('git', ['ls-remote', '--heads', w.remote, branch], { encoding: 'utf8' });

async function setIntent(w: World, id: string, intent: string): Promise<void> {
  const { task } = await w.capJson<{ task: Task }>`task get ${id}`;
  await w.capJson`task set ${id} --intent ${intent} --expect-version ${task.version}`;
}

/** A task whose worker committed, marked done by the person without a check. */
async function doneByHand(): Promise<{ w: World; task: Task; branch: string }> {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '0', CAPTAIN_AUTO_PR: '1' },
  });
  // An absolute path means "no PR host" to the daemon, a relative one does not.
  const near = `${relative(w.repo, dirname(w.remote))}/${basename(w.remote)}`;
  execFileSync('git', ['remote', 'set-url', 'origin', near], { cwd: w.repo });
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief hi --acceptance ok`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  const branch = `captain/${task.id}`;
  // It commits, then hands over; nothing checks it.
  await until('the worker to hand over', async () =>
    Promise.resolve(
      (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'verify',
    ),
  );
  await setIntent(w, task.id, 'done');
  await until('the card', async () => (await offers(w, task.id)).length === 1);
  return { w, task, branch };
}

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())(
  'a task marked done by hand',
  { timeout: 120_000 },
  () => {
    test('its work goes out as a PR when the person says so, and not before', async () => {
      const { w, task, branch } = await doneByHand();
      const [card] = await offers(w, task.id);
      expect(card?.body).toContain(`${OFFER} ${branch}, not in main.`);
      expect(card?.options).toEqual(['Open the PR']);
      expect(gh(w, 'create')).toEqual([]);
      expect(heads(w, branch)).toBe('');

      await w.capJson`ask answer ${card?.id ?? ''} --text ${'Open the PR'}`;
      await until('the PR', () => Promise.resolve(gh(w, 'create').length === 1));
      expect(heads(w, branch)).toContain(branch);
      const body = gh(w, 'create')[0]?.join('\n') ?? '';
      expect(body).toContain('did not pass a verification');
      expect(body).not.toContain('after its tree passed');
    });

    test('reopening it closes the card and delivers nothing', async () => {
      const { w, task, branch } = await doneByHand();
      await setIntent(w, task.id, 'todo');
      await until('the card to close', async () =>
        (await offers(w, task.id)).every((a) => a.state !== 'open'),
      );
      expect(gh(w, 'create')).toEqual([]);
      expect(heads(w, branch)).toBe('');
    });
  },
);
