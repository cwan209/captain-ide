// Like Claude Code, the daemon looks for .claude.json in $CLAUDE_CONFIG_DIR when it is set. Test
// installs on the Mac mini point it at a throwaway directory; before this the daemon still wrote
// their trust entries into the person's own ~/.claude.json.
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const T = { timeout: 90_000 };

const projectsOf = (file: string): Record<string, { hasTrustDialogAccepted?: boolean }> =>
  (
    JSON.parse(readFileSync(file, 'utf8')) as {
      projects: Record<string, { hasTrustDialogAccepted?: boolean }>;
    }
  ).projects;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('CLAUDE_CONFIG_DIR', T, () => {
  test('trust goes to $CLAUDE_CONFIG_DIR/.claude.json, never to ~/.claude.json', async () => {
    const ws = realpathSync(mkdtempSync('/tmp/cpt-bb-ccdir-'));
    const claudeDir = realpathSync(mkdtempSync('/tmp/cpt-bb-ccdir-cfg-'));
    made.push(ws, claudeDir);
    mkdirSync(join(ws, 'notes'));
    const w = await world({
      agents: { worker: 'trust-check' },
      env: { FAKE_AGENT_TRUST: '1', CAPTAIN_WORKSPACE: ws, CLAUDE_CONFIG_DIR: claudeDir },
    });
    const config = join(claudeDir, '.claude.json');
    writeFileSync(
      config,
      JSON.stringify({ numStartups: 3, projects: { [ws]: { hasTrustDialogAccepted: true } } }),
      { mode: 0o600 },
    );
    const home = join(w.env['HOME'] ?? '', '.claude.json');
    const before = existsSync(home) ? readFileSync(home, 'utf8') : null;

    const task = (await w.capJson<{ task: Task }>`task new ${'Compare duration libs'} --no-repo`)
      .task;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const got = await w.capJson<{ outcome: string }>`wait --any ${run.id}:idle --timeout 30s`;
    expect(got.outcome).toBe('met');

    // The fake agent reads trust where Claude would, so the run starting proves the two agree.
    const dir = join(ws, 'Artifacts', `Compare-duration-libs-${task.id.slice(-8)}`);
    expect(projectsOf(config)[dir]).toMatchObject({ hasTrustDialogAccepted: true });
    expect(existsSync(home) ? readFileSync(home, 'utf8') : null).toBe(before);
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  });
});
