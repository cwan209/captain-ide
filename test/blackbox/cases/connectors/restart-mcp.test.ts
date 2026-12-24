// Luke's install, 12/19: after every daemon restart the recovered Captain launched without
// --mcp-config, so it had no Jira tools while the connector showed connected. The connector proxy
// listens on the web port, which came up only after the domains had resumed their runs.
// Rust daemon only (the TS daemon is frozen).
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  asCaptain,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';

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

/** Signed in: the tokens file a finished login writes. */
function signedIn(w: World): void {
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
}

interface Status {
  run: Run | null;
  mode: string;
  pendingTurns: number;
}

describe.skipIf(!realDaemonAvailable())('connectors across a restart', { timeout: 120_000 }, () => {
  test.each(['SIGTERM', 'SIGKILL'] as const)(
    'the Captain recovered after a %s restart still gets its connectors',
    async (signal) => {
      const w = await world({
        agents: { captain: 'captain' },
        env: { CAPTAIN_WEB_PORT: '0', CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      await w.capJson`connector add atl https://mcp.atlassian.com/v1/sse --roles captain`;
      signedIn(w);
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

  test('a connector signed in while Captain is open is there for the next message', async () => {
    const w = await world({
      agents: { captain: 'captain' },
      env: { CAPTAIN_WEB_PORT: '0', CAPTAIN_CAPTAIN_TERMINAL: '1' },
    });
    const idle = (not?: string) =>
      until(async () => {
        const s = await w.capJson<Status>`captain status`;
        // Busy with the last message, it is not started again: the one after that does it.
        const done = s.run?.state === 'idle' && s.pendingTurns === 0;
        return done && s.run?.id !== not ? (s.run ?? undefined) : undefined;
      });
    await w.capJson`captain send ${'hello'}`;
    const first = await idle();
    expect(await until(() => mcpServers(w, first.id))).toEqual([]);

    await w.capJson`connector add atl https://mcp.atlassian.com/v1/sse --roles captain`;
    // Not signed in: nothing to start again for.
    await w.capJson`captain send ${'still here?'}`;
    expect((await idle()).id).toBe(first.id);
    signedIn(w);
    await w.capJson`captain send ${'look at my tickets'}`;
    const second = await idle(first.id);
    expect(await until(() => mcpServers(w, second.id))).toEqual(['atl']);
    // The same conversation, not a new one.
    expect(second.sessionRef).toBe(first.sessionRef);
    // It has the task list already: once more made a pasted block of a one-line message.
    const given = await until(() => {
      const got = w.agentLog().map((e) => JSON.stringify(e));
      return got.find((t) => t.includes('look at my tickets'));
    });
    expect(given).not.toContain('The task list as it is now');

    // Nothing new since: the session stays as it is.
    await w.capJson`captain send ${'and now?'}`;
    expect((await idle()).id).toBe(second.id);
  });

  // It asked for the sign-in, was told "done", and had none of the tools (exploratory test 12/23).
  test.each([
    'a message',
    'the answer to its question',
    'a message Captain passes on',
    "Captain's answer to its question",
  ])('a worker at rest gets a connector signed in meanwhile with %s', async (how) => {
    const w = await world({
      agents: { worker: 'asks-and-stops', captain: 'captain-exec' },
      env: { CAPTAIN_WEB_PORT: '0' },
    });
    await w.capJson`connector add atl https://mcp.atlassian.com/v1/sse --roles worker`;
    const { task } = await w.capJson<{
      task: { id: string };
    }>`task new T --brief b --no-repo`;
    await w.capJson`run start ${task.id}`;
    const worker = async () =>
      (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items.filter(
        (r) => r.role === 'worker',
      );
    const idle = (not?: string) =>
      until(async () => (await worker()).find((r) => r.state === 'idle' && r.id !== not));
    const first = await idle();
    expect(await until(() => mcpServers(w, first.id))).toEqual([]);

    signedIn(w);
    if (how === 'a message') {
      await w.capJson`run send ${first.id} --text ${'signed in, go on'}`;
    } else if (how === 'a message Captain passes on') {
      await asCaptain(w, `capi run send ${first.id} --text 'signed in, go on'`);
    } else {
      const { items } = await w.capJson<{
        items: { id: string; runId: string | null }[];
      }>`ask ls`;
      const ask = items.find((a) => a.runId === first.id);
      if (!ask) throw new Error('the worker asked nothing');
      if (how === 'the answer to its question') {
        await w.capJson`ask answer ${ask.id} --text ${'signed in, go on'}`;
      } else {
        await w.capJson`ask route ${ask.id} --route-to captain`;
        await asCaptain(w, `capi ask answer ${ask.id} --text 'signed in, go on'`);
      }
    }
    const second = await idle(first.id);
    expect(await until(() => mcpServers(w, second.id))).toEqual(['atl']);
    expect(second.sessionRef).toBe(first.sessionRef);
    const got = () =>
      w.agentLog().some((e) => e['runId'] === second.id && JSON.stringify(e).includes('go on'));
    expect(await until(() => got() || undefined)).toBe(true);

    await w.capJson`run send ${second.id} --text ${'and now?'}`;
    await new Promise((r) => setTimeout(r, 2000));
    expect(await worker()).toHaveLength(2);
  });
});
