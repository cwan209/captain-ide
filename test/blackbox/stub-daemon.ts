// A stand-in for captaind that speaks the real wire protocol (§9.1) with in-memory tasks. It exists so
// the CLI contract tests (envelope, exit codes, credentials, --dry-run, --yes, CAS) run before the
// daemon lands (#13), and so the harness itself is tested. It is not a second daemon: it knows a
// handful of task methods and nothing about runs. When the real daemon exists, the contract cases
// run against both.
import { rmSync } from 'node:fs';
import { createServer, type Socket } from 'node:net';
import {
  type Actor,
  CaptainError,
  ClientFrameSchema,
  encodeFrame,
  FrameDecoder,
  idMatches,
  isMethodName,
  type MethodDef,
  METHODS,
  newId,
  PROTOCOL_VERSION,
  type Task,
  type TaskNode,
} from '@captain/protocol';

export interface StubDaemon {
  close(): Promise<void>;
}

type Handler = (params: Record<string, unknown>, ctx: { actor: Actor; dryRun: boolean }) => unknown;

export async function startStubDaemon(socketPath: string, userKey: string): Promise<StubDaemon> {
  const tasks = new Map<string, Task>();
  const now = (): string => new Date().toISOString().replace(/\.\d{3}Z$/, '.000Z');

  const find = (ref: unknown): Task => {
    const hits = [...tasks.values()].filter((t) => typeof ref === 'string' && idMatches(t.id, ref));
    if (hits.length === 0)
      throw new CaptainError(
        'not_found',
        `no task ${String(ref)}`,
        'list tasks with `capi task tree`',
      );
    if (hits.length > 1)
      throw new CaptainError(
        'ambiguous_id',
        `${String(ref)} matches ${hits.length} tasks`,
        'use more characters',
      );
    const [hit] = hits;
    if (!hit) throw new CaptainError('internal', 'unreachable');
    return hit;
  };
  const node = (t: Task): TaskNode => ({
    ...t,
    displayState: 'todo',
    ready: true,
    wave: null,
    onCriticalPath: false,
    currentRunId: null,
    childCount: [...tasks.values()].filter((c) => c.parentId === t.id).length,
    verdict: null,
    badges: {
      total: 0,
      done: 0,
      running: 0,
      failed: 0,
      asksForUser: 0,
      costUsd: 0,
      costIsEstimate: false,
      ownCostUsd: 0,
    },
  });

  const handlers: Readonly<Record<string, Handler>> = {
    'system.whoami': (_p, { actor }) => ({
      actor,
      kind: actor === 'user' ? 'user' : 'external',
      runId: null,
      taskId: null,
      scopeRootId: null,
      allowedMethods: Object.keys(METHODS),
      limits: { spawnsPerMinute: 10, maxTreeDepth: 8, maxChildrenPerAgent: 20 },
    }),
    'task.create': (p, { dryRun }) => {
      const parent = p['parentId'] === undefined ? null : find(p['parentId']);
      const t: Task = {
        id: newId('task') as Task['id'],
        parentId: parent?.id ?? null,
        ord: tasks.size + 1,
        title: String(p['title']),
        brief: typeof p['brief'] === 'string' ? p['brief'] : '',
        acceptance: typeof p['acceptance'] === 'string' ? p['acceptance'] : '',
        phase: 'approved',
        intent: 'todo',
        archivedAt: null,
        model: typeof p['model'] === 'string' ? p['model'] : null,
        effort: null,
        size: null,
        leaderRunId: null,
        pickedRunId: null,
        repo: null,
        isOption: false,
        noRepo: false,
        version: 1,
        createdAt: now(),
        updatedAt: now(),
      };
      if (!dryRun) tasks.set(t.id, t);
      return { task: t };
    },
    'task.get': (p) => ({ task: node(find(p['id'])), blockers: [], blocks: [] }),
    'task.tree': () => ({ nodes: [...tasks.values()].map(node), deps: [] }),
    'task.update': (p, { dryRun }) => {
      const t = find(p['id']);
      if (p['expectVersion'] !== t.version) {
        throw new CaptainError(
          'conflict',
          `task ${t.id} is at version ${t.version}, not ${String(p['expectVersion'])}`,
          're-read it and retry',
          {
            current: t,
          },
        );
      }
      const next = {
        ...t,
        ...(p['patch'] as Partial<Task>),
        version: t.version + 1,
        updatedAt: now(),
      };
      if (!dryRun) tasks.set(t.id, next);
      return { task: next };
    },
    'task.delete': (p, { dryRun }) => {
      const t = find(p['id']);
      if (!dryRun) tasks.delete(t.id);
      return {
        tasks: 1,
        runs: 0,
        bytesFreed: 0,
        dirtyWorktrees: [],
        unmergedBranches: [],
        openPrs: [],
      };
    },
  };

  const dispatch = (
    actor: Actor,
    frame: {
      method: string;
      params: unknown;
      opts?: { dryRun?: boolean | undefined; confirmed?: boolean | undefined } | undefined;
    },
  ): unknown => {
    if (!isMethodName(frame.method))
      throw new CaptainError('not_found', `no method ${frame.method}`);
    const m: MethodDef = METHODS[frame.method];
    const parsed = m.params.safeParse(frame.params);
    if (!parsed.success) {
      throw new CaptainError(
        'validation',
        parsed.error.issues[0]?.message ?? 'invalid',
        undefined,
        {
          issues: parsed.error.issues.map((i) => ({ path: i.path.join('.'), message: i.message })),
        },
      );
    }
    const kind = actor === 'user' ? 'user' : 'external';
    const scope = m.perm[kind];
    if (scope === undefined || (kind === 'external' && scope === 'token')) {
      throw new CaptainError(
        'forbidden',
        `${kind} may not call ${m.name}`,
        'external callers are read-only without a token (§10.4)',
      );
    }
    if (m.destructive && !frame.opts?.confirmed && !frame.opts?.dryRun) {
      throw new CaptainError('confirm_required', `${m.name} needs confirmation`);
    }
    const handler = handlers[m.name];
    if (!handler)
      throw new CaptainError('internal', `the stub daemon does not implement ${m.name}`);
    const result = handler(parsed.data as Record<string, unknown>, {
      actor,
      dryRun: frame.opts?.dryRun === true,
    });
    return m.result.parse(result);
  };

  const onConnection = (sock: Socket): void => {
    const dec = new FrameDecoder();
    let actor: Actor | null = null;
    const send = (f: unknown): void => {
      sock.write(encodeFrame(f));
    };
    sock.on('error', () => undefined);
    sock.on('data', (chunk: Buffer) => {
      for (const raw of dec.push(new Uint8Array(chunk))) {
        const f = ClientFrameSchema.safeParse(raw);
        if (!f.success) {
          sock.destroy();
          return;
        }
        const frame = f.data;
        if (frame.t === 'hello') {
          const cred = frame.credential;
          if (cred && !(cred.kind === 'user' && cred.key === userKey)) {
            send({
              t: 'reject',
              error: { code: 'forbidden', message: `${cred.kind} credential not accepted` },
            });
            sock.end();
            return;
          }
          actor = cred ? 'user' : 'external';
          send({
            t: 'welcome',
            protocol: PROTOCOL_VERSION,
            buildHash: frame.buildHash,
            actor,
            daemonEpoch: 1,
          });
        } else if (frame.t === 'req' && actor !== null) {
          try {
            send({ t: 'res', id: frame.id, ok: true, result: dispatch(actor, frame) });
          } catch (e) {
            const err = e instanceof CaptainError ? e : new CaptainError('internal', String(e));
            send({ t: 'res', id: frame.id, ok: false, error: err.toBody() });
          }
        }
      }
    });
  };

  rmSync(socketPath, { force: true });
  const server = createServer(onConnection);
  await new Promise<void>((r) => server.listen(socketPath, r));
  return {
    close: () =>
      new Promise<void>((r) => {
        server.close(() => {
          r();
        });
        rmSync(socketPath, { force: true });
      }),
  };
}
