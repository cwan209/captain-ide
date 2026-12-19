// The full tier's TUI journeys on the v2 TUI (docs/proposals/V2-RUST.md §4): `capi tui` is a mux
// session. Home is the sidebar beside Captain's real terminal; every main task opens its own window
// with the task page (`capi panel task`) left of the agent's terminal. Keys follow the v2 layout:
// `^b c` makes a draft main task, `^b 0`/`^b 1` switch windows, `^b ←/→` (home) and `^b ↑/↓` (task window) move between panes, the
// page's `m` menu runs, stops and finishes tasks, `y` approves, a double-click hands the keyboard to
// the agent pane. The v1 journey (journey-tui.ts) stays for `--impl ts`.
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
  type Answer,
  type Scenario,
} from './scenario.ts';
import type { InstalledTui } from './journey-tui.ts';
import type { Recorder, StepContext } from './steps.ts';

/** A task window: the page on top (45 % of the rows), its agent terminal below, full width. */
export const TUI_V2_SIZE = { cols: 200, rows: 50 } as const;

const PREFIX = '\x02'; // Ctrl+b
const ENTER = '\r';
const RIGHT = '\x1b[C';
const UP = '\x1b[A';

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
  z.object({
    task: z.object({ version: z.int(), phase: z.string(), title: z.string() }).loose(),
  }),
);
/** Only what the smoke checks of `task.report` (protocol 1.20.0); the rest stays loose. */
const ReportSchema = envelope(
  z.object({
    tasks: z.array(
      z
        .object({
          id: z.string(),
          runIds: z.array(z.string()),
          subtree: z.object({ runs: z.int(), costUsd: z.number() }).loose(),
        })
        .loose(),
    ),
    runs: z.array(
      z
        .object({
          runId: z.string(),
          source: z.string(),
          totals: z.object({ costUsd: z.number(), wallMs: z.int() }).loose(),
          segments: z.array(
            z
              .object({
                kind: z.string(),
                ms: z.int(),
                label: z.string(),
                model: z.string().nullable(),
                tokens: z.object({ input: z.int(), output: z.int() }).loose().nullable(),
                costUsd: z.number().nullable(),
              })
              .loose(),
          ),
        })
        .loose(),
    ),
    hints: z.array(z.object({ rule: z.string(), message: z.string() }).loose()),
  }),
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
  throw new Error(
    `timed out after ${String(ms / 1000)} s waiting for ${what}; last seen:\n${seen}`,
  );
}

/** Type slowly enough that the panes see keys, not one paste. */
async function type(tui: PtyProcess, text: string): Promise<void> {
  for (const ch of text) {
    tui.write(ch);
    await sleep(4);
  }
}

/** A mux key: ^b, then the key. The mux needs a moment after a focus or window change. */
async function mux(tui: PtyProcess, key: string): Promise<void> {
  tui.write(PREFIX);
  await sleep(150);
  tui.write(key);
  await sleep(800);
}

/** A left click (SGR 1006) on the first place `text` shows on screen. */
async function click(tui: PtyProcess, text: string): Promise<void> {
  const { x, y } = tui.at(text);
  const pos = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m`);
  await sleep(300);
}

/** Two clicks inside the page's 400 ms double-click window. */
function doubleClick(tui: PtyProcess, text: string): void {
  const { x, y } = tui.at(text);
  const pos = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m\x1b[<0;${pos}M\x1b[<0;${pos}m`);
}

/** What a run's own terminal shows (`capi run screen`), to tell whose pane the TUI shows. */
const RunScreenSchema = envelope(z.object({ text: z.string() }).loose());

/**
 * The agent's own reply in Claude Code: its answer bullet, then the words. The bare answer is not
 * enough: the task's acceptance ("The reply is exactly OTTER-7132") is on screen before it answers.
 */
function replyPattern(a: Answer): RegExp {
  return new RegExp(`⏺\\s*${answerPattern(a).source}`, 'i');
}

/**
 * Whether `re` shows in the agent pane: below the page, which takes the top 45 % of the window.
 * The page itself can quote a run's last words, so a match there proves nothing about the pane.
 */
function inAgentPane(screen: string, re: RegExp): boolean {
  const from = Math.ceil(TUI_V2_SIZE.rows * 0.45);
  return screen
    .split('\n')
    .slice(from)
    .some((line) => re.test(line));
}

/** The tree row marked as selected on the task page. */
const selectedRow = (tui: PtyProcess) =>
  tui
    .screen()
    .split('\n')
    .find((l) => l.includes('▸')) ?? '';

/** Select a node by clicking its title in the page's tree. */
async function select(tui: PtyProcess, title: string): Promise<void> {
  await tui.waitFor(title, 15_000);
  await click(tui, title);
  await until(`"${title}" selected`, 10_000, () =>
    Promise.resolve(selectedRow(tui).includes(title) ? { done: true } : { seen: tui.screen() }),
  );
}

/** The page's `m` menu, then a click on one of its items. */
async function menu(tui: PtyProcess, ctx: StepContext, label: string): Promise<void> {
  tui.write('m');
  await tui.waitFor(label, 10_000);
  ctx.note(`m menu:\n${tui.screen()}`);
  await click(tui, label);
  await sleep(1000);
}

async function captainIdle(app: InstalledTui, ms: number): Promise<void> {
  await until('Captain idle with no pending turns', ms, async () => {
    // Right after a restart the daemon answers "daemon is starting, retry in a few seconds".
    let raw: string;
    try {
      raw = await app.capi(['captain', 'status', '--json']);
    } catch (e) {
      return { seen: String(e) };
    }
    const st = CaptainStatusSchema.parse(JSON.parse(raw)).data;
    return st.run?.state === 'idle' && st.pendingTurns === 0
      ? { done: true }
      : { seen: JSON.stringify(st) };
  });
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
  await captainIdle(app, 60_000);
  return turn;
}

export async function runTuiJourneyV2(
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
  const titleOf = async (id: string) =>
    TaskSchema.parse(JSON.parse(await app.capi(['task', 'get', id, '--json']))).data.task.title;
  const runsOf = async () =>
    RunsSchema.parse(JSON.parse(await app.capi(['run', 'list', '--task-id', helloId, '--json'])))
      .data.items;

  try {
    await rec.step(
      {
        id: 'open-tui',
        journey: 'Open Captain',
        title: 'Start `capi tui` in a terminal',
        expect:
          "The Captain TUI home window: a narrow sidebar on the left saying there are no tasks yet (fresh install) with key hints, and Captain's terminal (Claude Code) filling the rest.",
      },
      ['install', 'daemon-up'],
      async () => {
        tui = app.startTui();
        app.showTui(tui);
        await tui.waitFor('还没有任务', 30_000);
        await tui.waitFor('^b d detach', 15_000);
        // Captain's pane is a real Claude Code: let it start and draw its prompt before the shot.
        await captainIdle(app, 120_000);
        await tui.waitFor('for shortcuts', 30_000).catch(() => undefined);
      },
    );

    await rec.step(
      {
        id: 'create-task',
        journey: 'Create a main task',
        title: `\`^b c\`, type "${parentTitle}", Enter, pick the repo, leave brief and acceptance empty: a draft main task opens in its own window`,
        expect: `The task's own window: the task page on the left with its tree showing "${parentTitle}" (it may be cut short with …) selected and marked 📝 as a draft, and the agent terminal below it saying no agent is running.`,
      },
      ['open-tui'],
      async (ctx) => {
        const t = need();
        await mux(t, 'c');
        await t.waitFor('新主任务', 10_000);
        await type(t, parentTitle);
        t.write(ENTER);
        // Since #285 the form goes on: repo (only when the workspace has repos), brief, acceptance.
        // Brief and acceptance may stay empty: Captain splits the task.
        await t.waitFor((s) => s.includes('在哪个仓库') || s.includes('要做什么'), 10_000);
        const repoAsk = /在哪个仓库（([^；）]+)/.exec(t.screen());
        if (repoAsk) {
          const repo = (repoAsk[1] ?? '').split(' / ')[0]?.trim() ?? '-';
          ctx.note(`repo step: picked "${repo}"`);
          await type(t, repo === '工作区下没有仓库' ? '-' : repo);
          t.write(ENTER);
          await t.waitFor('要做什么', 10_000);
        }
        t.write(ENTER);
        await t.waitFor('怎样算完成', 10_000);
        t.write(ENTER);
        await t.waitFor((s) => s.includes('▸ 📝 Smoke') && s.includes('1 任务'), 15_000);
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
        title:
          "`^b 0` home, `^b →` into Captain's terminal, type a request to plan the task into three subtasks, Enter",
        expect: `Captain's terminal (Claude Code) on the home window shows Captain's answer containing PLAN-DONE-${nonce} (the typed request itself may have scrolled out of the pane; it is in the evidence); the sidebar lists the task with 0/3.`,
      },
      ['create-task'],
      async (ctx) => {
        const t = need();
        await mux(t, '0');
        await t.waitFor('^b d detach', 10_000);
        // Captain's terminal must be at its prompt before the request is typed into it.
        await captainIdle(app, 120_000);
        await mux(t, RIGHT);
        await type(t, planMessage(sc, parentId, app.workerModel));
        await sleep(500);
        t.write(ENTER);
        try {
          const turn = await captainReplied(app, `PLAN-DONE-${nonce}`, CAPTAIN_PLAN_MS);
          ctx.note(
            `The request typed into Captain's terminal:\n${planMessage(sc, parentId, app.workerModel)}`,
          );
          ctx.note(`Captain's turn:\n${turn.map((i) => `[${i.kind}] ${i.body}`).join('\n')}`);
          // Captain's answer on screen (the request may have scrolled out of the pane).
          await t.waitFor(`PLAN-DONE-${nonce}`, 30_000);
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
        // Approving lets the scheduler start every ready subtask. The other two wait on "Say hello",
        // which is stopped rather than finished, so only "Say hello" runs. (The v2 page offers
        // 标为完成 only once a plan is approved, so the done step comes after the approval.)
        ctx.note(await app.capi(['task', 'block', helloId, lastId]));
        ctx.note(await app.capi(['task', 'block', helloId, otherId]));
      },
    );

    await rec.step(
      {
        id: 'tree-tui',
        journey: 'Interact with the task tree',
        title: "`^b 1`: the task's window; its page's tree shows the three subtasks",
        expect:
          'The task window: the page on the left with the task and a progress of 0/3, and a tree with the parent and three subtasks under it, one of them "Say hello"; key hints at the bottom.',
      },
      ['tree-cli'],
      async () => {
        const t = need();
        await mux(t, '1');
        await t.waitFor((s) => s.includes('Say hello') && s.includes('0/3'), 20_000);
      },
    );

    await rec.step(
      {
        id: 'approve-plan',
        journey: 'Interact with the task tree',
        title: 'Select the main task and press `y` twice: approve the draft plan',
        expect:
          'The task page: a notice says the plan was approved (已批准), and the tree no longer shows draft (📝) markers.',
      },
      ['tree-tui'],
      async (ctx) => {
        const t = need();
        await select(t, parentTitle.slice(0, 20));
        const phase = async () =>
          TaskSchema.parse(JSON.parse(await app.capi(['task', 'get', helloId, '--json']))).data.task
            .phase;
        // y twice in a row approves (#285); the second press only counts within a few seconds.
        for (let i = 0; i < 3 && (await phase()) === 'draft'; i++) {
          t.write('y');
          await sleep(500);
          ctx.note(`after the first y (try ${String(i + 1)}):\n${screen()}`);
          t.write('y');
          await sleep(1500);
          ctx.note(`after the second y (try ${String(i + 1)}):\n${screen()}`);
        }
        await until('the plan to be approved', 15_000, async () =>
          (await phase()) === 'approved' ? { done: true } : { seen: screen() },
        );
      },
    );

    await rec.step(
      {
        id: 'node-done',
        journey: 'Interact with the task tree',
        title: 'Select another (waiting) subtask, `m` → 标为完成 (mark done)',
        expect: 'The task page: that subtask now shows as done (✅) and the progress reads 1/3.',
      },
      ['approve-plan'],
      async (ctx) => {
        const t = need();
        const title = await titleOf(otherId);
        await select(t, title);
        await menu(t, ctx, '标为完成');
        // "1/3" alone is no proof (b4j84r passed on it with the menu still open and the row ⚪):
        // wait for the row itself to turn ✅ on the page, the menu gone.
        const done = (sc: string) =>
          sc.split('\n').some((l) => l.includes(`✅ ${title.slice(0, 20)}`)) &&
          !sc.includes('取消任务');
        if (
          !(await t.waitFor(done, 5000).then(
            () => true,
            () => false,
          ))
        ) {
          ctx.note(`after the first click:\n${t.screen()}`);
          if (t.screen().includes('标为完成')) await click(t, '标为完成');
          else await menu(t, ctx, '标为完成');
          await t.waitFor(done, 15_000);
        }
        ctx.note(`screen:\n${t.screen()}`);
      },
    );

    await rec.step(
      {
        id: 'run-node',
        journey: 'Run a task node and talk to its agent',
        title:
          'Select "Say hello"; its run starts (the scheduler starts it after the approval, else `m` → 启动 run); double-click it: its agent pane shows that run, a real Claude Code',
        expect: `The task window with "Say hello" selected on the page and the agent pane below the page running Claude Code; the agent has answered ${hello.want}.`,
      },
      ['node-done'],
      async (ctx) => {
        const t = need();
        await select(t, 'Say hello');
        // The scheduler starts an approved, ready subtask by itself; start it only if it did not.
        const auto = Date.now() + 30_000;
        while (Date.now() < auto && (await runsOf()).length === 0) await sleep(1500);
        if ((await runsOf()).length === 0) await menu(t, ctx, '启动 run');
        else ctx.note('the scheduler started "Say hello" after the approval');
        runId = (await runsOf())[0]?.id ?? '';
        if (runId === '') throw new Error('no run started for "Say hello"');
        // The window's agent pane follows the main task (its lead) until a node is double-clicked:
        // then it shows that node's run and takes the keyboard.
        doubleClick(t, 'Say hello');
        await sleep(800);
        await until('"Say hello" to answer in its agent pane', AGENT_REPLY_MS, async () => {
          const r = (await runsOf()).find((x) => x.id === runId);
          const sc2 = t.screen();
          return inAgentPane(sc2, replyPattern(hello)) && r?.state !== 'queued'
            ? { done: true }
            : { seen: `${JSON.stringify(r)}\n${sc2}` };
        });
        ctx.note(`screen:\n${t.screen()}`);
        const own = RunScreenSchema.parse(
          JSON.parse(await app.capi(['run', 'screen', runId, '--lines', '80', '--json'])),
        ).data.text;
        ctx.note(`$ capi run screen ${runId} (the "Say hello" run)\n${own.slice(-1500)}`);
      },
    );

    await rec.step(
      {
        id: 'message-agent',
        journey: 'Run a task node and talk to its agent',
        title: `In its agent pane (the keyboard is there since the double-click), type: "${echo.ask}"`,
        expect: `The agent pane shows the typed message and the agent's answer ${echo.want}.`,
      },
      ['run-node'],
      async (ctx) => {
        const t = need();
        await type(t, echoMessage(sc));
        await sleep(300);
        t.write(ENTER);
        await t.waitFor((s) => inAgentPane(s, replyPattern(echo)), AGENT_REPLY_MS);
        // The pane must have been "Say hello"'s own terminal: its run saw the message and answered.
        const own = RunScreenSchema.parse(
          JSON.parse(await app.capi(['run', 'screen', runId, '--lines', '80', '--json'])),
        ).data.text;
        ctx.note(`$ capi run screen ${runId} (the "Say hello" run)\n${own.slice(-1500)}`);
        if (!answerPattern(echo).test(own))
          throw new Error(
            'the answer is on screen, but not in the "Say hello" run: the pane showed another run',
          );
      },
    );

    await rec.step(
      {
        id: 'stop-run',
        journey: 'Run a task node and talk to its agent',
        title: 'Back to the page (`^b ↑`), `m` → 停止 run',
        expect:
          'The task page: "Say hello" is no longer running (not 🔄; its run line says 已结束), and the evidence shows its run killed. The agent pane below no longer shows "Say hello"\'s worker: it may say the run ended, that no agent is running, or show the main task\'s lead (another agent, which may be busy).',
      },
      ['run-node'],
      async (ctx) => {
        const t = need();
        await mux(t, UP);
        await select(t, 'Say hello');
        // The run must still be live, or this step would pass on someone else's ending (2fsd62:
        // the lead handed "Say hello" over while the stop sat unconfirmed).
        const before = (await runsOf()).find((x) => x.id === runId);
        if (before?.endedAt) throw new Error(`the run ended before the stop: ${before.state}`);
        await menu(t, ctx, '停止 run');
        // Stopping a live run takes a second ⏎ ("再按 enter 停掉…").
        await t.waitFor('再按 enter', 5000);
        ctx.note(`confirm:\n${t.screen()}`);
        t.write(ENTER);
        await until('the run to be killed', 30_000, async () => {
          const r = (await runsOf()).find((x) => x.id === runId);
          if (r?.endedAt && r.state !== 'killed')
            throw new Error(`the run ended as ${r.state}, not by the stop`);
          return r?.state === 'killed'
            ? { done: true }
            : { seen: `${JSON.stringify(r)}\n${screen()}` };
        });
        const ended = (await runsOf()).find((x) => x.id === runId);
        ctx.note(
          `"Say hello" run ${runId}: state ${String(ended?.state)}, ended ${String(ended?.endedAt)}`,
        );
        await sleep(1500);
      },
    );

    await rec.step(
      {
        id: 'task-report',
        journey: 'Run a task node and talk to its agent',
        title: "`capi task report <main task>`: where the tree's time and tokens went",
        expect:
          "The evidence: the report read the real Claude session logs (source transcript), has model turns with tokens and tool calls, costs that add up per run, and the main task's totals include \"Say hello\"'s run. The note lists `source=transcript` for each run (read from Claude's own session log). Costs marked ~$ / costIsEstimate=true are expected: interactive Claude sessions only report an estimated cost.",
        textOnly: true,
      },
      ['stop-run'],
      async (ctx) => {
        const rep = ReportSchema.parse(
          JSON.parse(await app.capi(['task', 'report', parentId, '--json'])),
        ).data;
        ctx.note(`$ capi task report ${parentId}\n${await app.capi(['task', 'report', parentId])}`);
        const hello = rep.runs.find((r) => r.runId === runId);
        if (hello === undefined) throw new Error(`"Say hello"'s run ${runId} is not in the report`);
        if (hello.source !== 'transcript')
          throw new Error(`"Say hello"'s run was not read from Claude's session log`);
        ctx.note(
          `sources: ${rep.runs.map((r) => `${r.runId} source=${r.source} cost=${String(r.totals.costUsd)}`).join('; ')}`,
        );
        const segs = rep.runs.flatMap((r) => r.segments);
        const turns = segs.filter(
          (s) => s.kind === 'llm' && s.tokens !== null && s.tokens.input + s.tokens.output > 0,
        );
        if (turns.length === 0) throw new Error('no model turn with tokens in the report');
        if (!turns.every((s) => s.model !== null)) throw new Error('a model turn has no model');
        if (!segs.some((s) => s.kind === 'tool')) throw new Error('no tool call in the report');
        for (const r of rep.runs.filter((x) => x.source === 'transcript' && x.totals.costUsd > 0)) {
          const shared = r.segments.reduce((a, s) => a + (s.costUsd ?? 0), 0);
          if (Math.abs(shared - r.totals.costUsd) > 1e-4)
            throw new Error(`run ${r.runId}: segments cost ${shared}, run ${r.totals.costUsd}`);
        }
        const root = rep.tasks[0];
        const helloTask = rep.tasks.find((t) => t.runIds.includes(runId));
        if (root?.id !== parentId || helloTask === undefined)
          throw new Error('the main task does not come first, or "Say hello" is missing');
        if (root.subtree.runs < helloTask.subtree.runs + 1 || root.subtree.costUsd <= 0)
          throw new Error(
            `the main task's totals leave out its subtasks: ${JSON.stringify(root.subtree)}`,
          );
        ctx.note(
          `${String(rep.runs.length)} runs, ${String(turns.length)} model turns, ${String(segs.filter((s) => s.kind === 'tool').length)} tool calls; main task subtree ${JSON.stringify(root.subtree)}; hints: ${rep.hints.map((h) => h.rule).join(', ') || 'none'}`,
        );
      },
    );

    await rec.step(
      {
        id: 'captain-after-restart',
        journey: 'Open Captain',
        title:
          "Restart the daemon (stop + start: recovery starts Captain again), then `^b 0` home, `^b →` into Captain's terminal, type a message, Enter",
        expect: `The home window: Captain's terminal (Claude Code, started again by the restarted daemon) shows the typed message and Captain's answer containing RESTART-OK-${nonce}.`,
      },
      ['open-tui'],
      async (ctx) => {
        const t = need();
        if (app.restartDaemon === undefined)
          throw new Error('this install cannot restart its daemon');
        ctx.note(await app.restartDaemon());
        await until('the restarted daemon to answer', 30_000, async () =>
          (await app.capi(['status']).then(
            () => true,
            () => false,
          ))
            ? { done: true }
            : { seen: 'capi status fails' },
        );
        // Recovery starts Captain again; it must be back at its prompt before anything is typed.
        await captainIdle(app, 120_000);
        await mux(t, '0');
        await t.waitFor('^b d detach', 10_000);
        await mux(t, RIGHT);
        const message = `Smoke ${nonce} after a daemon restart: reply with RESTART-OK-${nonce} and nothing else.`;
        await type(t, message);
        await sleep(500);
        t.write(ENTER);
        try {
          const turn = await captainReplied(app, `RESTART-OK-${nonce}`, CAPTAIN_PLAN_MS);
          ctx.note(`typed into Captain's terminal: ${message}`);
          ctx.note(`Captain's turn:\n${turn.map((i) => `[${i.kind}] ${i.body}`).join('\n')}`);
          await t.waitFor(
            (sc2) => (sc2.match(new RegExp(`RESTART-OK-${nonce}`, 'g')) ?? []).length >= 2,
            30_000,
          );
        } finally {
          ctx.note(`screen:\n${screen()}`);
        }
      },
    );

    await rec.step(
      {
        id: 'quit-tui',
        journey: 'Open Captain',
        title: '`^b d` leaves the TUI; agents and Captain keep running in the daemon',
        expect:
          'The evidence: the TUI client exited with code 0, and `capi status` still answers afterwards.',
        textOnly: true,
      },
      ['open-tui'],
      async (ctx) => {
        const t = need();
        await mux(t, 'd');
        const code = await Promise.race([t.exited, sleep(10_000).then(() => -1)]);
        ctx.note(`capi tui exit code: ${String(code)}`);
        if (code !== 0) throw new Error(`capi tui exited with ${String(code)}`);
        ctx.note(`$ capi status\n${await app.capi(['status'])}`);
      },
    );
  } finally {
    app.showTui(undefined);
    tui?.kill();
  }
  return { sc, parentId };
}
