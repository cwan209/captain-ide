import { z } from 'zod';
import type { PtyProcess } from '../blackbox/pty.ts';
import {
  AGENT_REPLY_MS,
  answerPattern,
  CAPTAIN_PLAN_MS,
  echoMessage,
  envelope,
  newScenario,
  pickChildren,
  planMessage,
  type Scenario,
} from './scenario.ts';
import type { Recorder, StepContext } from './steps.ts';

/** What the TUI journey needs from the installed Captain; run.ts provides it. */
export interface InstalledTui {
  capi: (args: readonly string[]) => Promise<string>;
  /** `capi tui` in a real pty, from the installed capi, in the smoke HOME. */
  startTui: () => PtyProcess;
  /** Point the recorder's screenshots at this TUI. */
  showTui: (tui: PtyProcess | undefined) => void;
  workerModel: string;
  /** Stop the run's daemon and start it again (v2 journey: Captain comes back by recovery). */
  restartDaemon?: () => Promise<string>;
}

const PREFIX = '\x02'; // Ctrl+b
const ENTER = '\r';
const ESC = '\x1b';

const HistorySchema = envelope(
  z.object({ items: z.array(z.object({ kind: z.string(), body: z.string() }).loose()) }),
);
const CaptainStatusSchema = envelope(
  z.object({ run: z.object({ state: z.string() }).loose().nullable(), pendingTurns: z.int() }),
);
const TreeNodesSchema = envelope(
  z.object({ nodes: z.array(z.object({ id: z.string(), title: z.string() }).loose()) }),
);
const TaskSchema = envelope(
  z.object({ task: z.object({ version: z.int(), phase: z.string() }).loose() }),
);
const RunsSchema = envelope(
  z.object({
    items: z.array(
      z.object({ id: z.string(), state: z.string(), endedAt: z.string().nullable() }).loose(),
    ),
  }),
);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function until<T>(
  what: string,
  ms: number,
  check: () => Promise<{ done: T } | { seen: string }>,
): Promise<T> {
  const deadline = Date.now() + ms;
  let seen = '';
  while (Date.now() < deadline) {
    const r = await check();
    if ('done' in r) return r.done;
    seen = r.seen;
    await sleep(1500);
  }
  throw new Error(`timed out after ${ms / 1000} s waiting for ${what}; last seen:\n${seen}`);
}

/** Type slowly enough that the TUI's key parser sees keys, not one paste. */
async function type(tui: PtyProcess, text: string): Promise<void> {
  for (const ch of text) {
    tui.write(ch);
    await sleep(4);
  }
}

/** A left click (SGR 1006) on the first place `text` shows on screen. */
async function click(tui: PtyProcess, text: string): Promise<void> {
  const { x, y } = tui.at(text);
  tui.write(`\x1b[<0;${x + 1};${y + 1}M`);
  tui.write(`\x1b[<0;${x + 1};${y + 1}m`);
  await sleep(300);
}

/**
 * `^b :` runs one capi command inside the TUI. Used for the task actions the TUI has no key for
 * yet (start/stop a run, mark done: issue #124); when those keys land, these steps switch to them.
 */
async function tuiCommand(tui: PtyProcess, ctx: StepContext, line: string): Promise<void> {
  tui.write(PREFIX);
  await sleep(150);
  tui.write(':');
  await sleep(150);
  await type(tui, line);
  tui.write(ENTER);
  await sleep(2500);
  ctx.note(`^b : ${line}\nscreen after it:\n${tui.screen()}`);
  // The output overlay closes on q.
  tui.write('q');
  await sleep(300);
}

async function captainReplied(
  app: InstalledTui,
  marker: string,
  ms: number,
): Promise<{ kind: string; body: string }[]> {
  let turn: { kind: string; body: string }[] = [];
  await until(`a Captain reply with ${marker}`, ms, async () => {
    const history = await app.capi(['captain', 'history', '--limit', '50', '--json']);
    const items = HistorySchema.parse(JSON.parse(history)).data.items;
    const start = items.findLastIndex((i) => i.kind === 'user_text' && i.body.includes(marker));
    turn = start < 0 ? [] : items.slice(start + 1);
    return turn.some((i) => i.kind === 'assistant_text' && i.body.includes(marker))
      ? { done: true }
      : { seen: history.slice(-1500) };
  });
  await until('Captain idle with no pending turns', 60_000, async () => {
    const st = CaptainStatusSchema.parse(
      JSON.parse(await app.capi(['captain', 'status', '--json'])),
    ).data;
    return st.run?.state === 'idle' && st.pendingTurns === 0
      ? { done: true }
      : { seen: JSON.stringify(st) };
  });
  return turn;
}

/**
 * The full tier (TECH_DESIGN §9.5, §17.9): the critical journeys in `capi tui`, the main interface,
 * in a real pseudo-terminal with real Claude Code. Keys and mouse go in as a terminal would send
 * them; every step is judged from the screen. Returns the scenario so the web check can reuse it.
 */
export async function runTuiJourney(
  rec: Recorder,
  app: InstalledTui,
): Promise<{ sc: Scenario; parentId: string }> {
  const sc = newScenario();
  const { nonce, parentTitle, hello, echo } = sc;
  let tui: PtyProcess | undefined;
  let parentId = '';
  let helloId = '';
  let otherId = '';
  let lastId = '';
  let runId = '';
  const screen = () => tui?.screen() ?? '';
  const need = (): PtyProcess => {
    if (tui === undefined) throw new Error('the TUI is not running');
    return tui;
  };

  try {
    await rec.step(
      {
        id: 'open-tui',
        journey: 'Open Captain',
        title: 'Start `capi tui` in a terminal',
        expect:
          'The Captain TUI home screen in a terminal: an empty task list (fresh install) that says there are no tasks yet, a "等你" (needs you) box, and a Captain chat box.',
      },
      ['install', 'daemon-up'],
      async () => {
        tui = app.startTui();
        app.showTui(tui);
        await tui.waitFor('还没有任务', 30_000);
      },
    );

    await rec.step(
      {
        id: 'create-task',
        journey: 'Create a main task',
        title: `\`^b c\`, type "${parentTitle}", Enter`,
        expect: `The home screen's task list shows a row "${parentTitle}" (it may be cut short with …), marked 📝 as a draft plan.`,
      },
      ['open-tui'],
      async (ctx) => {
        const t = need();
        t.write(PREFIX);
        await sleep(150);
        t.write('c');
        await sleep(300);
        await type(t, parentTitle);
        t.write(ENTER);
        await t.waitFor(`Smoke ${nonce}`, 15_000);
        const tree = TreeNodesSchema.parse(JSON.parse(await app.capi(['task', 'tree', '--json'])));
        parentId = tree.data.nodes.find((n) => n.title === parentTitle)?.id ?? '';
        ctx.note(`task id from \`capi task tree\`: ${parentId}`);
        if (parentId === '') throw new Error('the new task is not in `capi task tree`');
        const phase = TaskSchema.parse(
          JSON.parse(await app.capi(['task', 'get', parentId, '--json'])),
        ).data.task.phase;
        if (phase !== 'draft') throw new Error(`^b c made a ${phase} task, not a draft`);
      },
    );

    await rec.step(
      {
        id: 'captain-plan',
        journey: 'Captain plans the task into a tree',
        title: '`^b C`, ask Captain in the chat box to plan the task into three subtasks',
        expect: `The Captain chat box on the home screen shows the person's message and Captain's reply containing PLAN-DONE-${nonce}; the task now has three subtasks (its tree shows three child boxes).`,
      },
      ['create-task'],
      async (ctx) => {
        const t = need();
        t.write(PREFIX);
        await sleep(150);
        t.write('C');
        await sleep(300);
        await type(t, planMessage(sc, parentId, app.workerModel));
        t.write(ENTER);
        try {
          const turn = await captainReplied(app, `PLAN-DONE-${nonce}`, CAPTAIN_PLAN_MS);
          ctx.note(`Captain's turn:\n${turn.map((i) => `[${i.kind}] ${i.body}`).join('\n')}`);
          // The reply shows in the chat box; wait for the TUI to have drawn it.
          await t.waitFor(
            (s) => s.split(`PLAN-DONE-${nonce}`).length > 2 || s.includes('Say hello'),
            30_000,
          );
          // Leave the chat box so later keys don't type into it.
          t.write(ESC);
          await sleep(300);
        } finally {
          ctx.note(`screen:\n${screen()}`);
        }
      },
    );

    await rec.step(
      {
        id: 'tree-cli',
        journey: 'Captain plans the task into a tree',
        title: `\`capi task tree ${parentId}\`: the parent has three subtasks`,
        expect:
          'The evidence is `capi task tree` output: the parent task with exactly three child tasks under it, one of them titled "Say hello".',
        textOnly: true,
      },
      ['captain-plan'],
      async (ctx) => {
        ctx.note(await app.capi(['task', 'tree', parentId]));
        ({ helloId, otherId, lastId } = pickChildren(
          await app.capi(['task', 'tree', parentId, '--json']),
          parentId,
        ));
        // Approving lets the scheduler start every ready subtask: the third waits on "Say hello",
        // which is stopped rather than finished, so only "Say hello" runs.
        ctx.note(await app.capi(['task', 'block', helloId, lastId]));
      },
    );

    await rec.step(
      {
        id: 'tree-tui',
        journey: 'Interact with the task tree',
        title: '`^b 1`: open the task page; its tree shows the three subtasks',
        expect:
          'The task page: a top bar with "home ›" and the task name with a progress bar at 0/3, a tree of boxes with the parent and three subtasks, one of them "Say hello".',
      },
      ['tree-cli'],
      async () => {
        const t = need();
        t.write(PREFIX);
        await sleep(150);
        t.write('1');
        await t.waitFor((s) => s.includes('home ›') && s.includes('Say hello'), 15_000);
        await t.waitFor('0/3', 10_000);
      },
    );

    await rec.step(
      {
        id: 'node-done',
        journey: 'Interact with the task tree',
        title: 'Mark another subtask done (from `^b :` until the TUI has a key for it, #124)',
        expect: 'The task page: one subtask now shows ✅ done and the progress reads 1/3.',
      },
      ['tree-tui'],
      async (ctx) => {
        const t = need();
        const v = TaskSchema.parse(JSON.parse(await app.capi(['task', 'get', otherId, '--json'])))
          .data.task.version;
        await tuiCommand(t, ctx, `task set ${otherId} --intent done --expect-version ${v}`);
        await t.waitFor('1/3', 15_000);
      },
    );

    await rec.step(
      {
        id: 'approve-plan',
        journey: 'Interact with the task tree',
        title: 'Press `y` (twice if the TUI asks again): approve the draft plan',
        expect:
          'The task page: the status line says the plan was approved (已批准), and the tree no longer shows the draft (📝) markers on the parent and the subtasks.',
      },
      ['node-done'],
      async (ctx) => {
        const t = need();
        const phase = async () =>
          TaskSchema.parse(JSON.parse(await app.capi(['task', 'get', helloId, '--json']))).data.task
            .phase;
        // With Captain's review card y approves at once; without it, a second y confirms.
        for (let i = 0; i < 3 && (await phase()) === 'draft'; i++) {
          t.write('y');
          await sleep(1500);
          ctx.note(`after y #${String(i + 1)}:\n${screen()}`);
        }
        await until('the plan to be approved', 15_000, async () =>
          (await phase()) === 'approved' ? { done: true } : { seen: screen() },
        );
      },
    );

    await rec.step(
      {
        id: 'run-node',
        journey: 'Run a task node and talk to its agent',
        title:
          'Click "Say hello" in the tree; its run starts (the scheduler starts it after the approval, else `^b :`): a real Claude Code fills the terminal pane',
        expect: `The task page with "Say hello" selected and its terminal pane (middle column) running Claude Code; the agent has answered ${hello.want}.`,
      },
      ['approve-plan'],
      async (ctx) => {
        const t = need();
        await click(t, 'Say hello');
        const runsOf = async () =>
          RunsSchema.parse(
            JSON.parse(await app.capi(['run', 'list', '--task-id', helloId, '--json'])),
          ).data.items;
        // The scheduler starts an approved, ready subtask by itself; start it only if it did not.
        const auto = Date.now() + 30_000;
        while (Date.now() < auto && (await runsOf()).length === 0) await sleep(1500);
        if ((await runsOf()).length === 0) await tuiCommand(t, ctx, `run start ${helloId}`);
        else ctx.note('the scheduler started "Say hello" after the approval');
        runId = (await runsOf())[0]?.id ?? '';
        if (runId === '') throw new Error('no run started for "Say hello"');
        await click(t, 'Say hello');
        await t.waitFor((s) => answerPattern(hello).test(s), AGENT_REPLY_MS);
      },
    );

    await rec.step(
      {
        id: 'message-agent',
        journey: 'Run a task node and talk to its agent',
        title: `Enter the terminal pane and type to the agent: "${echo.ask}"`,
        expect: `The terminal pane shows the typed message and the agent's answer ${echo.want}.`,
      },
      ['run-node'],
      async () => {
        const t = need();
        t.write(ENTER); // tree → terminal: from here every key goes to Claude Code
        await sleep(800);
        await type(t, echoMessage(sc));
        await sleep(300);
        t.write(ENTER);
        await t.waitFor((s) => answerPattern(echo).test(s), AGENT_REPLY_MS);
      },
    );

    await rec.step(
      {
        id: 'stop-run',
        journey: 'Run a task node and talk to its agent',
        title: 'Back to the tree (`^b o`) and stop the run',
        expect:
          'The task page: "Say hello" is no longer running (its box is not 🔄), and the terminal pane shows the ended run.',
      },
      ['run-node'],
      async (ctx) => {
        const t = need();
        t.write(PREFIX);
        await sleep(150);
        t.write('o');
        await sleep(400);
        await tuiCommand(t, ctx, `run stop ${runId} --yes`);
        await until('the run to end', 60_000, async () => {
          const r = RunsSchema.parse(
            JSON.parse(await app.capi(['run', 'list', '--task-id', helloId, '--json'])),
          ).data.items.find((x) => x.id === runId);
          return r?.endedAt ? { done: true } : { seen: JSON.stringify(r) };
        });
        await sleep(1500);
      },
    );

    await rec.step(
      {
        id: 'quit-tui',
        journey: 'Open Captain',
        title: '`^b d` leaves the TUI; agents and Captain keep running in the daemon',
        expect:
          'The evidence: the TUI process exited with code 0, and `capi status` still answers afterwards.',
        textOnly: true,
      },
      ['open-tui'],
      async (ctx) => {
        const t = need();
        t.write(PREFIX);
        await sleep(150);
        t.write('d');
        const code = await Promise.race([t.exited, sleep(10_000).then(() => -1)]);
        ctx.note(`capi tui exit code: ${code}`);
        if (code !== 0) throw new Error(`capi tui exited with ${code}`);
        ctx.note(`$ capi status\n${await app.capi(['status'])}`);
      },
    );
  } finally {
    app.showTui(undefined);
    tui?.kill();
  }
  return { sc, parentId };
}
