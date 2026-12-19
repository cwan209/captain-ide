// #342: a tree without a repository works in <workspace>/Artifacts/<title>-<id tail> (#252), a
// folder the daemon makes itself. Its trust was only written under the worktrees directory, so the
// first run sat `queued` at the trust check for good, and answering the trust card did nothing.
// Now the daemon trusts the folders it makes in Artifacts, and answering a trust card starts the
// run again.
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const T = { timeout: 90_000 };
/** The fake agent checks ~/.claude.json trust like Claude (opt-in: HOME is the world's own). */
const TRUST = { FAKE_AGENT_TRUST: '1' };

/** A plain folder (not a repository) as the workspace, trusted by the person. */
function plainWorkspace(): string {
  const ws = realpathSync(mkdtempSync('/tmp/cpt-bb-norepo-trust-'));
  made.push(ws);
  mkdirSync(join(ws, 'notes'));
  return ws;
}

const projectsOf = (file: string): Record<string, { hasTrustDialogAccepted?: boolean }> =>
  (
    JSON.parse(readFileSync(file, 'utf8')) as {
      projects: Record<string, { hasTrustDialogAccepted?: boolean }>;
    }
  ).projects;

async function noRepoTask(w: World, title: string): Promise<Task> {
  return (await w.capJson<{ task: Task }>`task new ${title} --no-repo`).task;
}

async function waitFor<T>(what: string, get: () => Promise<T | undefined>): Promise<T> {
  for (let i = 0; i < 150; i++) {
    const got = await get();
    if (got !== undefined) return got;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`timed out waiting for ${what}`);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('no-repo trees and trust', T, () => {
  test("the daemon trusts the tree's Artifacts folder it made, so the run starts", async () => {
    const ws = plainWorkspace();
    const w = await world({
      agents: { worker: 'trust-check' },
      env: { ...TRUST, CAPTAIN_WORKSPACE: ws },
    });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    writeFileSync(
      config,
      JSON.stringify({ numStartups: 3, projects: { [ws]: { hasTrustDialogAccepted: true } } }),
      { mode: 0o600 },
    );
    const task = await noRepoTask(w, 'Compare duration libs');
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const got = await w.capJson<{ outcome: string }>`wait --any ${run.id}:idle --timeout 30s`;
    expect(got.outcome).toBe('met');
    const dir = join(ws, 'Artifacts', `Compare-duration-libs-${task.id.slice(-8)}`);
    expect(projectsOf(config)[dir]).toMatchObject({ hasTrustDialogAccepted: true });
    // Only the folder Captain made: Artifacts itself stays the person's call.
    expect(projectsOf(config)[join(ws, 'Artifacts')]).toBeUndefined();
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('answering the trust card starts the run again', async () => {
    const ws = plainWorkspace();
    const w = await world({
      agents: { worker: 'trust-check' },
      env: { ...TRUST, CAPTAIN_WORKSPACE: ws },
    });
    // ~/.claude.json as a symlink: Captain reads it but never writes through one, so the run is
    // held at the trust check, as in a folder that is not Captain's.
    const real = join(w.env['HOME'] ?? '', 'claude-config.json');
    writeFileSync(real, JSON.stringify({ numStartups: 3, projects: {} }), { mode: 0o600 });
    symlinkSync(real, join(w.env['HOME'] ?? '', '.claude.json'));
    const task = await noRepoTask(w, 'Write notes');
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    expect(run).toMatchObject({ state: 'queued', lastSignal: 'blocked:workspace_trust' });
    const ask = await waitFor('the trust card', async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.find(
        (a) => a.runId === run.id && a.kind === 'stuck',
      ),
    );
    expect(ask.body).toContain('has not been trusted');

    // The person trusts the folder in Claude, then answers the card.
    const dir = join(ws, 'Artifacts', `Write-notes-${task.id.slice(-8)}`);
    writeFileSync(
      real,
      JSON.stringify({ numStartups: 3, projects: { [dir]: { hasTrustDialogAccepted: true } } }),
    );
    await w.capJson`ask answer ${ask.id} --text ${'已经信任了这个文件夹，请重新开始。'}`;

    const fresh = await waitFor('the new run', async () =>
      (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items.find(
        (r) => r.id !== run.id,
      ),
    );
    expect(fresh.resumedFrom).toBe(run.id);
    const got = await w.capJson<{ outcome: string }>`wait --any ${fresh.id}:idle --timeout 30s`;
    expect(got.outcome).toBe('met');
    const ended = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
    expect(ended).toMatchObject({ state: 'killed', lastSignal: 'restarted:workspace_trust' });
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
