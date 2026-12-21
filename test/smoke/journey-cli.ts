import { z } from 'zod';
import {
  AGENT_REPLY_MS,
  CAPTAIN_PLAN_MS,
  echoMessage,
  envelope,
  prQuestion,
  SMOKE_PR,
  newScenario,
  pickChildren,
  planMessage,
  replyPattern,
  type Answer,
} from './scenario.ts';
import type { Recorder, StepContext } from './steps.ts';

/** What the CLI journey needs from the installed Captain; run.ts provides it. */
export interface InstalledCli {
  capi: (args: readonly string[]) => Promise<string>;
  workerModel: string;
}

const TaskSchema = envelope(
  z.object({ task: z.object({ id: z.string(), version: z.int() }).loose() }),
);
const RunSchema = envelope(
  z.object({ run: z.object({ id: z.string(), state: z.string() }).loose() }),
);
const ScreenSchema = envelope(z.object({ text: z.string() }));
const HistorySchema = envelope(
  z.object({ items: z.array(z.object({ kind: z.string(), body: z.string() }).loose()) }),
);
const CaptainStatusSchema = envelope(
  z.object({
    run: z.object({ state: z.string() }).loose().nullable(),
    pendingTurns: z.int(),
  }),
);

const LIVE = new Set(['queued', 'starting', 'working', 'idle', 'waiting_permission', 'stuck']);

/** Poll until `check` returns a value, or throw with the last thing seen. */
async function until<T>(
  what: string,
  timeoutMs: number,
  check: () => Promise<{ done: T } | { seen: string }>,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let seen = '';
  while (Date.now() < deadline) {
    const r = await check();
    if ('done' in r) return r.done;
    seen = r.seen;
    await new Promise((res) => setTimeout(res, 2000));
  }
  throw new Error(`timed out after ${timeoutMs / 1000} s waiting for ${what}; last seen:\n${seen}`);
}

/**
 * Send Captain one message and wait for its reply containing `marker`, then for it to be idle.
 * Returns the rows of that turn: what Captain ran (tool_call) and said (assistant_text).
 */
async function askCaptain(
  app: InstalledCli,
  ctx: StepContext,
  text: string,
  marker: string,
  timeoutMs: number,
): Promise<{ kind: string; body: string }[]> {
  await app.capi(['captain', 'send', text]);
  ctx.note(`$ capi captain send ${JSON.stringify(text)}`);
  let turn: { kind: string; body: string }[] = [];
  try {
    await until(`a Captain reply with ${marker}`, timeoutMs, async () => {
      const history = await app.capi(['captain', 'history', '--limit', '50', '--json']);
      const items = HistorySchema.parse(JSON.parse(history)).data.items;
      const start = items.findLastIndex((i) => i.kind === 'user_text' && i.body.includes(marker));
      turn = start < 0 ? [] : items.slice(start + 1);
      const replied = turn.some((i) => i.kind === 'assistant_text' && i.body.includes(marker));
      return replied ? { done: true } : { seen: history.slice(-1500) };
    });
    await until('Captain idle with no pending turns', 60_000, async () => {
      const st = CaptainStatusSchema.parse(
        JSON.parse(await app.capi(['captain', 'status', '--json'])),
      ).data;
      return st.run?.state === 'idle' && st.pendingTurns === 0
        ? { done: true }
        : { seen: JSON.stringify(st) };
    });
  } finally {
    ctx.note(
      `Captain's turn (what it ran and said):\n${turn.map((i) => `[${i.kind}] ${i.body}`).join('\n')}`,
    );
  }
  return turn;
}

/** Captain must have read PR state through capi, and must not have called GitHub itself. */
function checkPrTurn(turn: readonly { kind: string; body: string }[]): string {
  const calls = turn.filter((i) => i.kind === 'tool_call').map((i) => i.body);
  if (!calls.some((c) => c.includes('source pr'))) {
    throw new Error(`Captain never ran \`capi source pr\`; it ran: ${JSON.stringify(calls)}`);
  }
  const own = calls.find((c) => /(^|[\s;&|])(gh|curl)\s/.test(c));
  if (own !== undefined) throw new Error(`Captain called GitHub itself: ${own}`);
  return turn
    .filter((i) => i.kind === 'assistant_text')
    .map((i) => i.body)
    .join('\n');
}

/**
 * The quick tier: the same journeys as the browser run, through `capi` only. No browser, no
 * screenshots; the verifier judges each step from the command output. Fast and cheap enough to run
 * after every fix; the browser run stays the full check before a merge or nightly.
 */
export async function runCliJourney(rec: Recorder, app: InstalledCli): Promise<void> {
  const sc = newScenario();
  const { nonce, parentTitle, hello, echo } = sc;
  const capi = async (ctx: StepContext, args: readonly string[]) => {
    const out = await app.capi(args);
    ctx.note(`$ capi ${args.join(' ')}\n${out}`);
    return out;
  };
  let parentId = '';
  let helloId = '';
  let otherId = '';
  let runId = '';
  const textOnly = true;

  await rec.step(
    {
      id: 'create-task',
      journey: 'Create a main task',
      title: `\`capi task new "${parentTitle}"\``,
      expect: `capi answers with a new top-level task titled "${parentTitle}" and its id.`,
      textOnly,
    },
    ['install', 'daemon-up'],
    async (ctx) => {
      parentId = TaskSchema.parse(
        JSON.parse(await capi(ctx, ['task', 'new', parentTitle, '--json'])),
      ).data.task.id;
    },
  );

  await rec.step(
    {
      id: 'captain-plan',
      journey: 'Captain plans the task into a tree',
      title: '`capi captain send`: ask Captain to plan the task into three subtasks',
      expect: `Captain's history shows the request, the commands Captain ran, and a reply from Captain containing PLAN-DONE-${nonce}; afterwards \`capi captain status\` shows Captain idle with 0 pending turns.`,
      textOnly,
    },
    ['create-task'],
    async (ctx) => {
      await capi(ctx, ['captain', 'send', planMessage(sc, parentId, app.workerModel)]);
      let history = '';
      try {
        await until('a Captain reply with PLAN-DONE', CAPTAIN_PLAN_MS, async () => {
          history = await app.capi(['captain', 'history', '--limit', '50', '--json']);
          const items = HistorySchema.parse(JSON.parse(history)).data.items;
          const replied = items.some(
            (i) => i.kind !== 'user_text' && i.body.includes(`PLAN-DONE-${nonce}`),
          );
          return replied ? { done: true } : { seen: history.slice(-1500) };
        });
        await until('Captain idle with no pending turns', 60_000, async () => {
          const st = CaptainStatusSchema.parse(
            JSON.parse(await app.capi(['captain', 'status', '--json'])),
          ).data;
          return st.run?.state === 'idle' && st.pendingTurns === 0
            ? { done: true }
            : { seen: JSON.stringify(st) };
        });
      } finally {
        ctx.note(`$ capi captain history\n${await app.capi(['captain', 'history']).catch(String)}`);
        ctx.note(`$ capi captain status\n${await app.capi(['captain', 'status']).catch(String)}`);
      }
    },
  );

  await rec.step(
    {
      id: 'tree-cli',
      journey: 'Captain plans the task into a tree',
      title: `\`capi task tree ${parentId}\`: the parent has three subtasks`,
      expect:
        'The parent task with exactly three child tasks under it, one of them titled "Say hello".',
      textOnly,
    },
    ['captain-plan'],
    async (ctx) => {
      await capi(ctx, ['task', 'tree', parentId]);
      ({ helloId, otherId } = pickChildren(
        await app.capi(['task', 'tree', parentId, '--json']),
        parentId,
      ));
    },
  );

  await rec.step(
    {
      id: 'node-done',
      journey: 'Interact with the task tree',
      title:
        'Mark another subtask done with `capi task set --intent done`, then read the tree again',
      expect: 'The subtask is now done and the parent shows 1 of 3 subtasks done.',
      textOnly,
    },
    ['tree-cli'],
    async (ctx) => {
      const t = TaskSchema.parse(JSON.parse(await app.capi(['task', 'get', otherId, '--json'])));
      await capi(ctx, [
        'task',
        'set',
        otherId,
        '--intent',
        'done',
        '--expect-version',
        String(t.data.task.version),
      ]);
      const tree = await capi(ctx, ['task', 'tree', parentId, '--depth', '1']);
      if (!/done: 1\b/.test(tree)) throw new Error('parent does not show 1 subtask done');
    },
  );

  await rec.step(
    {
      id: 'captain-pr-unknown',
      journey: 'Captain reports PR state from the daemon',
      title: `Ask Captain about ${SMOKE_PR.url} while no source follows it`,
      expect:
        'Captain ran `capi source pr` (and no `gh`/`curl`), and its reply says it does not know or has no data on the PR. It does not claim the PR is merged, open, draft or closed.',
      textOnly,
    },
    ['captain-plan'],
    async (ctx) => {
      const marker = `PR-A-${nonce}`;
      const turn = await askCaptain(app, ctx, prQuestion(marker), marker, CAPTAIN_PLAN_MS);
      checkPrTurn(turn);
    },
  );

  await rec.step(
    {
      id: 'captain-pr-known',
      journey: 'Captain reports PR state from the daemon',
      title: `Follow ${SMOKE_PR.key} with a github-pr source, poll it, ask Captain again`,
      expect: `The poll succeeds (the daemon reads GitHub through the person's gh login), \`capi source pr\` shows the PR as MERGED, and Captain (having run \`capi source pr\`, no \`gh\`) replies that it is merged.`,
      textOnly,
    },
    ['captain-pr-unknown'],
    async (ctx) => {
      await capi(ctx, [
        'source',
        'add',
        'smoke-pr',
        '--kind',
        'github-pr',
        '--config',
        JSON.stringify({ mine: false, prs: [SMOKE_PR.key] }),
      ]);
      await capi(ctx, ['source', 'poll', 'smoke-pr']);
      const direct = await capi(ctx, ['source', 'pr', SMOKE_PR.key]);
      if (!/merged/i.test(direct)) throw new Error('capi source pr does not say merged');
      const marker = `PR-B-${nonce}`;
      const reply = checkPrTurn(
        await askCaptain(app, ctx, prQuestion(marker), marker, CAPTAIN_PLAN_MS),
      );
      // Captain answers in the person's reply language, so "merged" may come back as 已合并.
      if (!/merged|已合并/i.test(reply)) {
        throw new Error(`Captain's reply does not say merged: ${reply}`);
      }
    },
  );

  // The agent's reply, not the brief: the brief's acceptance names the answer before it replies.
  const screenHas = (a: Answer) => async () => {
    const text = ScreenSchema.parse(
      JSON.parse(await app.capi(['run', 'screen', runId, '--lines', '80', '--json'])),
    ).data.text;
    return replyPattern(a).test(text) ? { done: text } : { seen: text.slice(-1500) };
  };

  await rec.step(
    {
      id: 'run-node',
      journey: 'Run a task node and talk to its agent',
      title: '`capi run start` on "Say hello": a real Claude Code starts in a terminal',
      expect: `The run starts, and the agent's screen (\`capi run screen\`) shows its answer ${hello.want}.`,
      textOnly,
    },
    ['tree-cli'],
    async (ctx) => {
      runId = RunSchema.parse(JSON.parse(await capi(ctx, ['run', 'start', helloId, '--json']))).data
        .run.id;
      ctx.note(`$ capi run screen\n${await until('the answer', AGENT_REPLY_MS, screenHas(hello))}`);
    },
  );

  await rec.step(
    {
      id: 'message-agent',
      journey: 'Run a task node and talk to its agent',
      title: `\`capi run send\`: "${echoMessage(sc)}"`,
      expect: `The message is delivered, and the agent's screen shows its answer ${echo.want}.`,
      textOnly,
    },
    ['run-node'],
    async (ctx) => {
      await capi(ctx, ['run', 'send', runId, '--text', echoMessage(sc)]);
      ctx.note(`$ capi run screen\n${await until('the answer', AGENT_REPLY_MS, screenHas(echo))}`);
    },
  );

  await rec.step(
    {
      id: 'stop-run',
      journey: 'Run a task node and talk to its agent',
      title: '`capi run stop --yes`: the run ends',
      expect:
        'The stop is accepted and `capi run get` then shows the run ended (exited, killed or stopped), not live.',
      textOnly,
    },
    ['run-node'],
    async (ctx) => {
      await capi(ctx, ['run', 'stop', runId, '--yes']);
      await until('the run to end', 60_000, async () => {
        const run = RunSchema.parse(JSON.parse(await app.capi(['run', 'get', runId, '--json'])))
          .data.run;
        return LIVE.has(run.state) ? { seen: run.state } : { done: true };
      });
      await capi(ctx, ['run', 'get', runId]);
    },
  );
}
