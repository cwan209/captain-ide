// Luke 12/20: outside AI clients (Claude Code, Claude Desktop) drive Captain through MCP. The
// daemon serves it on its loopback web port, `capi mcp` forwards stdio to it, and the person's
// token (`capi token create`) is the caller: read-only by default, writes only in its scope, and
// never the person's own decisions. Rust daemon only (the TS daemon is frozen).
import { spawnSync } from 'node:child_process';
import { connect } from 'node:net';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  capiCommand,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { freePort } from '../../ports.ts';

afterEach(closeAllWorlds);

interface Issued {
  token: { id: string; scope: string | null; writes: boolean };
  bearer: string;
}

interface Rpc {
  id?: unknown;
  result?: {
    tools?: { name: string }[];
    isError?: boolean;
    content?: { text: string }[];
    structuredContent?: Record<string, unknown>;
    protocolVersion?: string;
  };
  error?: { code: number; message: string };
}

async function mcpWorld(): Promise<{ w: World; url: string }> {
  const port = String(await freePort());
  const w = await world({ agents: { worker: 'idle' }, env: { CAPTAIN_WEB_PORT: port } });
  return { w, url: `http://127.0.0.1:${port}/captain/mcp` };
}

async function rpc(url: string, bearer: string | null, body: unknown, extra = {}) {
  const headers: Record<string, string> = { 'content-type': 'application/json', ...extra };
  if (bearer) headers['authorization'] = `Bearer ${bearer}`;
  const res = await fetch(url, { method: 'POST', headers, body: JSON.stringify(body) });
  const text = await res.text();
  const json = res.headers.get('content-type')?.includes('json') ? (JSON.parse(text) as Rpc) : null;
  return { status: res.status, json, text };
}

const call = (id: number, name: string, args: Record<string, unknown>) => ({
  jsonrpc: '2.0',
  id,
  method: 'tools/call',
  params: { name, arguments: args },
});

describe.skipIf(!realDaemonAvailable())('MCP server', { timeout: 60_000 }, () => {
  test('a read-only token reads over HTTP; no token or a web page is refused', async () => {
    const { w, url } = await mcpWorld();
    const task = await w.capJson<{ task: Task }>`task create ${'Outside view'} --no-repo`;
    const t = await w.capJson<Issued>`token create ${'desktop'}`;
    expect(t.token.writes).toBe(false);

    expect((await rpc(url, null, call(1, 'task_tree', {}))).status).toBe(401);
    const page = await rpc(url, t.bearer, call(1, 'task_tree', {}), { origin: 'http://evil.test' });
    expect(page.status).toBe(403);

    const init = await rpc(url, t.bearer, {
      jsonrpc: '2.0',
      id: 0,
      method: 'initialize',
      params: {
        protocolVersion: '2025-06-18',
        capabilities: {},
        clientInfo: { name: 'bb', version: '1' },
      },
    });
    expect(init.json?.result?.protocolVersion).toBe('2025-06-18');

    const list = await rpc(url, t.bearer, { jsonrpc: '2.0', id: 2, method: 'tools/list' });
    const names = (list.json?.result?.tools ?? []).map((x) => x.name);
    expect(names).toContain('task_get');
    expect(names).toContain('ask_list');
    expect(names).not.toContain('task_create');
    for (const never of [
      'plan_approve',
      'ask_decide',
      'task_verify',
      'task_delete',
      'run_takeover',
    ]) {
      expect(names).not.toContain(never);
    }

    const got = await rpc(url, t.bearer, call(3, 'task_get', { id: task.task.id }));
    expect(got.json?.result?.isError).toBe(false);
    expect(JSON.stringify(got.json?.result?.structuredContent)).toContain('Outside view');

    await w.cap`token revoke ${t.token.id}`;
    expect((await rpc(url, t.bearer, call(4, 'task_tree', {}))).status).toBe(401);
  });

  test('a scoped write token changes its subtree only, and capi mcp speaks stdio', async () => {
    const { w, url } = await mcpWorld();
    const mine = await w.capJson<{ task: Task }>`task create ${'Mine'} --no-repo`;
    const other = await w.capJson<{ task: Task }>`task create ${'Other'} --no-repo`;
    const t =
      await w.capJson<Issued>`token create ${'outside claude'} --writes --scope ${mine.task.id}`;
    expect(t.token.scope).toBe(mine.task.id);

    const lines = [
      { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-11-25' } },
      { jsonrpc: '2.0', method: 'notifications/initialized' },
      call(2, 'task_create', { title: 'Child from MCP', parentId: mine.task.id }),
      call(3, 'task_log', { id: other.task.id, kind: 'note', text: 'not mine' }),
      call(4, 'task_create', { title: 'Top level' }),
    ];
    const [cmd, pre] = capiCommand();
    const out = spawnSync(cmd, [...pre, 'mcp'], {
      input: lines.map((l) => JSON.stringify(l)).join('\n') + '\n',
      encoding: 'utf8',
      env: { ...w.env, CAPTAIN_TOKEN: t.bearer, CAPTAIN_MCP_URL: url },
      timeout: 20_000,
    });
    expect(out.status, out.stderr).toBe(0);
    const replies = out.stdout
      .trim()
      .split('\n')
      .map((l) => JSON.parse(l) as Rpc);
    // The notification gets no line.
    expect(replies.map((r) => r.id)).toEqual([1, 2, 3, 4]);
    expect(replies[1]?.result?.isError).toBe(false);
    expect(replies[2]?.result?.isError).toBe(true);
    expect(replies[2]?.result?.content?.[0]?.text).toContain("outside this token's scope");
    expect(replies[3]?.result?.isError).toBe(true);

    const tree = await w.capJson<{ nodes: Task[] }>`task tree ${mine.task.id}`;
    const child = tree.nodes.find((n) => n.title === 'Child from MCP');
    expect(child?.parentId).toBe(mine.task.id);

    // The scope check reads the same call the handler runs, and the top level is outside a scope.
    const { task: draft } = await w.capJson<{
      task: Task;
    }>`task new ${'Plan'} --parent-id ${mine.task.id} --phase draft`;
    const refused = [
      call(5, 'run_start', { id: mine.task.id, taskId: other.task.id }),
      call(6, 'task_move', { id: child?.id, expectVersion: child?.version, newParentId: null }),
      // Its plan waits for the person's approval.
      call(7, 'run_start', { taskId: draft.id }),
    ];
    for (const body of refused) {
      expect((await rpc(url, t.bearer, body)).json?.result?.isError).toBe(true);
    }
    const after = await w.capJson<{ nodes: Task[] }>`task tree ${mine.task.id}`;
    expect(after.nodes.some((n) => n.id === child?.id)).toBe(true);

    const created = await w.capJson<{ events: { type: string; actor: string }[] }>`events tail`;
    expect(created.events.some((e) => e.actor === `token:${t.token.id}`)).toBe(true);
  });

  // Exploratory test 12/25: the work stopped where it was, and a run stayed queued for good.
  test('an agent is started also when the client hangs up at once', async () => {
    const { w, url } = await mcpWorld();
    const { task } = await w.capJson<{ task: Task }>`task new ${'Mine'} --phase approved`;
    const t = await w.capJson<Issued>`token create ${'outside'} --writes --scope ${task.id}`;
    const { port, host, pathname } = new URL(url);
    const body = JSON.stringify(call(1, 'run_start', { taskId: task.id }));
    const head = [
      `POST ${pathname} HTTP/1.1`,
      `host: ${host}`,
      'content-type: application/json',
      `authorization: Bearer ${t.bearer}`,
      `content-length: ${body.length}`,
    ];
    const socket = connect(Number(port), '127.0.0.1');
    await new Promise<void>((sent) => {
      socket.write(`${head.join('\r\n')}\r\n\r\n${body}`, () => {
        sent();
      });
    });
    // It has the request, and no agent is up this soon.
    await new Promise((r) => setTimeout(r, 20));
    socket.destroy();
    const started = () => w.agentLog().some((e) => e.t === 'start');
    await expect.poll(started, { timeout: 20_000 }).toBe(true);
  });
});
