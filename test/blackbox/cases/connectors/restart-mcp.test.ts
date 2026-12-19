// Luke's install, 12/19: after every daemon restart the recovered Captain launched without
// --mcp-config, so it had no Jira tools while the connector showed connected. The connector proxy
// listens on the web port, which came up only after the domains had resumed their runs.
// Rust daemon only (the TS daemon is frozen).
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 60_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** The MCP servers a run was launched with, from the fake agent's start record. */
function mcpServers(w: World, runId: string): string[] | undefined {
  const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === runId);
  if (!start) return undefined;
  const args = (start['args'] ?? []) as string[];
  const flag = args.find((a) => a.startsWith('--mcp-config'));
  if (!flag) return [];
  const path = flag.includes('=')
    ? flag.slice(flag.indexOf('=') + 1)
    : (args[args.indexOf('--mcp-config') + 1] ?? '');
  const cfg = JSON.parse(readFileSync(path, 'utf8')) as { mcpServers?: Record<string, unknown> };
  return Object.keys(cfg.mcpServers ?? {});
}

interface Status {
  run: Run | null;
  mode: string;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'connectors across a restart',
  { timeout: 120_000 },
  () => {
    test.each(['SIGTERM', 'SIGKILL'] as const)(
      'the Captain recovered after a %s restart still gets its connectors',
      async (signal) => {
        const w = await world({
          agents: { captain: 'captain' },
          env: { CAPTAIN_WEB_PORT: '0', CAPTAIN_CAPTAIN_TERMINAL: '1' },
        });
        await w.capJson`connector add atl https://mcp.atlassian.com/v1/sse --roles captain`;
        // Signed in: the tokens file a finished login writes.
        const dir = join(w.home, 'secrets', 'connectors');
        mkdirSync(dir, { recursive: true, mode: 0o700 });
        writeFileSync(
          join(dir, 'atl.json'),
          JSON.stringify({
            authServer: {
              issuer: 'https://auth.example.test',
              authorization_endpoint: 'https://auth.example.test/authorize',
              token_endpoint: 'https://auth.example.test/token',
            },
            clientId: 'c',
            redirectUri: 'http://127.0.0.1:1/oauth/callback',
            resource: 'https://mcp.atlassian.com/v1/sse',
            accessToken: 'a',
            refreshToken: 'r',
          }),
          { mode: 0o600 },
        );
        await w.capJson`captain send ${'hello'}`;
        const first = await until(async () => {
          const s = await w.capJson<Status>`captain status`;
          return s.run?.state === 'idle' ? s.run : undefined;
        });
        expect(await until(() => mcpServers(w, first.id))).toEqual(['atl']);

        await (signal === 'SIGTERM' ? w.daemon.stop() : w.daemon.kill9());
        await w.daemon.start();
        const next = await until(async () => {
          const s = await w.capJson<Status>`captain status`;
          return s.run && s.run.id !== first.id ? s.run : undefined;
        });
        expect(await until(() => mcpServers(w, next.id))).toEqual(['atl']);
      },
    );
  },
);
