// PR #80: MCP servers per role from ~/.captain/config.json, `{{secret:name}}` filled from
// ~/.captain/secrets, a server whose secret is missing left out, and `agents.loadUserSettings`.
import { readFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => boolean, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

function startArgs(w: World, runId: string): string[] {
  const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === runId);
  return (start?.['args'] ?? []) as string[];
}

describe.skipIf(!realDaemonAvailable())('MCP servers from config.json', { timeout: 90_000 }, () => {
  test('a worker gets its role’s servers with secrets filled; a missing secret drops one', async () => {
    const w = await world({ agents: { worker: 'idle' } });
    await w.daemon.stop();
    mkdirSync(join(w.home, 'secrets'), { recursive: true });
    writeFileSync(join(w.home, 'secrets', 'gh-token'), 's3cret\n');
    writeFileSync(
      join(w.home, 'config.json'),
      JSON.stringify({
        agents: { loadUserSettings: true },
        mcp: {
          servers: {
            gh: { command: 'gh-mcp', env: { TOKEN: '{{secret:gh-token}}' } },
            lost: { url: 'https://example.test/{{secret:nowhere}}' },
            leaderOnly: { command: 'other' },
          },
          roles: { worker: ['gh', 'lost'], leader: ['leaderOnly'] },
        },
      }),
    );
    await w.daemon.start();

    const { task } = await w.capJson<{ task: Task }>`task new ${'Use the GitHub server'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the worker to log its start', () => startArgs(w, run.id).length > 0);
    const args = startArgs(w, run.id);
    const flag = args.find((a) => a.startsWith('--mcp-config'));
    expect(flag).toBeDefined();
    const path = flag?.includes('=')
      ? flag.slice(flag.indexOf('=') + 1)
      : (args[args.indexOf('--mcp-config') + 1] ?? '');
    const cfg = JSON.parse(readFileSync(path, 'utf8')) as {
      mcpServers: Record<string, { env?: Record<string, string> }>;
    };
    expect(Object.keys(cfg.mcpServers)).toEqual(['gh']);
    expect(cfg.mcpServers['gh']?.env?.['TOKEN']).toBe('s3cret');
    // loadUserSettings: the person's own settings load (no project,local restriction).
    expect(args).not.toContain('--setting-sources');
  });
});
