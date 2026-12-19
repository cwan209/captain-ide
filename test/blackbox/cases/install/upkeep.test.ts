// Upkeep commands (§7.8) from outside, on a machine with no install: what the person sees and the
// guards that keep agents away from them. The full install → self-update path is install.test.ts.
// - uninstall removes nothing without --yes (exit 9) and previews with --dry-run (#79);
// - self-update and uninstall refuse agent runs (#79: they change the person's install);
// - self-update from a checkout says how to update instead (#79);
// - doctor answers in the usual envelope, one entry per check, and finds the daemon (#79).
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Check {
  id: string;
  status: 'ok' | 'warn' | 'fail' | 'skip';
  summary: string;
  fix?: string;
}

describe.skipIf(!realDaemonAvailable())('upkeep without an install', () => {
  test('uninstall previews, needs --yes, and is not for agents', async () => {
    const w = await world();
    const dry = await w.cap`uninstall --dry-run`;
    expect(dry.code).toBe(0);
    expect(dry.stdout).not.toContain('removed');
    const noYes = await w.cap`uninstall`;
    expect(noYes.code).toBe(9);
    const agent = await w.capArgv(['uninstall', '--yes'], {
      CAPTAIN_RUN_ID: 'r_0123456789abcdef0123456789abcdef',
    });
    expect(agent.code).toBe(5);
    expect(agent.stdout + agent.stderr).toContain('not for agent runs');
  });

  test('self-update from a checkout says how to update; agents are refused', async () => {
    const w = await world();
    const r = await w.cap`self-update`;
    expect(r.code).toBe(2);
    expect(r.stdout + r.stderr).toContain('no installed Captain');
    const agent = await w.capArgv(['self-update'], {
      CAPTAIN_RUN_ID: 'r_0123456789abcdef0123456789abcdef',
    });
    expect(agent.code).toBe(5);
  });

  test('doctor lists its checks and sees the running daemon', async () => {
    const w = await world();
    const r = await w.capArgv(['doctor', '--json']);
    const env = JSON.parse(r.stdout) as { ok: boolean; data: { ok: boolean; checks: Check[] } };
    expect(env.ok).toBe(true);
    const ids = env.data.checks.map((c) => c.id);
    for (const id of ['install', 'daemon', 'path', 'claude', 'workspace'])
      expect(ids).toContain(id);
    const daemon = env.data.checks.find((c) => c.id === 'daemon');
    expect(daemon?.status).not.toBe('fail');
    // Exit 0 only when nothing failed.
    expect(r.code).toBe(env.data.checks.some((c) => c.status === 'fail') ? 1 : 0);
  });
});
