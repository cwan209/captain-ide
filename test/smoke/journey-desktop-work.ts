// The desktop journey's second half (journey-desktop.ts opens the app and creates the task): the
// worker in the task page's terminal, a Needs-you card answered on Home, and a task marked done from
// its right-click menu in the sidebar. Element ids are the ones the app's views give.
import { z } from 'zod';
import type { Driver } from './driver.ts';
import { envelope } from './scenario.ts';
import type { Recorder } from './steps.ts';

const JOURNEY = 'Desktop app';
const AskListSchema = envelope(
  z.object({ items: z.array(z.object({ id: z.string(), state: z.string() }).loose()) }),
);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export interface WorkDeps {
  capi: (args: readonly string[]) => Promise<string>;
}

/** The id of the node titled `title` anywhere in a `capi … --json` answer. */
export function findId(json: unknown, title: string): string | undefined {
  if (Array.isArray(json)) {
    for (const v of json) {
      const id = findId(v, title);
      if (id !== undefined) return id;
    }
  } else if (typeof json === 'object' && json !== null) {
    const o = json as Record<string, unknown>;
    if (o['title'] === title && typeof o['id'] === 'string') return o['id'];
    for (const v of Object.values(o)) {
      const id = findId(v, title);
      if (id !== undefined) return id;
    }
  }
  return undefined;
}

/** The first string id that looks like an ask's (`a_…`) in a `capi ask create --json` answer. */
export function askId(out: string): string | undefined {
  return /"id"\s*:\s*"(a_[^"]+)"/.exec(out)?.[1];
}

async function until(what: string, ms: number, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + ms;
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error(`${what} (waited ${String(ms / 1000)} s)`);
    await sleep(500);
  }
}

export async function runDesktopWork(
  rec: Recorder,
  dr: Driver,
  d: WorkDeps,
  taskTitle: string,
): Promise<void> {
  let taskId = '';

  await rec.step(
    {
      id: 'desktop-task-terminal',
      journey: JOURNEY,
      title: `The new task's page: the worker's terminal (Claude Code) for "${taskTitle}"`,
      expect: `The task page for "${taskTitle}": the task is listed in the sidebar, and the middle shows a terminal with a title line (task name · model · state …) and Claude Code's screen in it, working on the brief or finished with it. No "no agent yet" placeholder and no blank terminal.`,
    },
    ['desktop-new-task'],
    async (ctx) => {
      taskId = findId(JSON.parse(await d.capi(['task', 'tree', '--json'])), taskTitle) ?? '';
      if (taskId === '') throw new Error(`no task "${taskTitle}" in capi task tree --json`);
      ctx.note(`task id ${taskId}`);
      if (!(await dr.present('id:task-page'))) await dr.must(`click id:task-${taskId}`);
      await until('no task page (id:task-page)', 15_000, () => dr.present('id:task-page'));
      // The title line is there without an agent too; term-diag is part of the terminal itself.
      await until('the worker terminal never appeared (id:term-diag)', 120_000, () =>
        dr.present('id:term-diag'),
      );
      // term-diag (#586) records what the pane got from the daemon: kept for the blank-pane hunt (#583).
      const diag = async (when: string): Promise<void> => {
        const got = await dr.labels('id:term-diag');
        ctx.note(`term-diag ${when}: ${got.length > 0 ? got.join(' | ') : '(absent)'}`);
      };
      await diag('when the pane appeared');
      // Let Claude Code draw its first screen before the screenshot.
      await sleep(15_000);
      await diag('15 s later');
      ctx.note(
        `$ capi run list --task-id ${taskId}\n${await d.capi(['run', 'list', '--task-id', taskId])}`,
      );
    },
  );

  const question = 'Desktop smoke: which colour is the sky on a clear day?';
  let ask = '';
  // Two steps, so that the verifier sees the card as well as Home without it.
  await rec.step(
    {
      id: 'desktop-needs-you',
      journey: JOURNEY,
      title: 'A question for you (`capi ask create --route-to user`) shows as a card on Home',
      expect: `Home with a card in the Needs-you area that asks "${question}" and has a button to answer.`,
    },
    ['desktop-open'],
    async (ctx) => {
      const out = await d.capi(['ask', 'create', question, '--route-to', 'user', '--json']);
      const id = askId(out);
      if (id === undefined) throw new Error(`no ask id in: ${out}`);
      await dr.must('click id:home');
      await until(`no card ask-${id} on Home`, 20_000, () => dr.present(`id:ask-${id}`));
      ask = id;
      ctx.note(`card on Home: ${(await dr.labels(`id:ask-${id}`)).join(' | ')}`);
      await sleep(500);
    },
  );

  await rec.step(
    {
      id: 'desktop-answer',
      journey: JOURNEY,
      title: `Answer that card in the app: its answer box, type "blue", Enter`,
      expect: `Home without a card for "${question}". The evidence says the answer was typed into the card, the card went away, and Quoll has the ask as answered.`,
    },
    ['desktop-needs-you'],
    async (ctx) => {
      const id = ask;
      await until('no answer box', 5_000, () => dr.present(`id:ask-${id}-input`));
      await dr.must(`click id:ask-${id}-input`);
      await dr.must('type blue');
      await dr.must('key enter');
      ctx.note(`typed "blue" into the answer box of the card "${question}" and pressed Enter`);
      // Not the "sent" notice: it is gone after a few seconds, and does not always show.
      await until(
        'the card is still there 15 s after answering',
        15_000,
        async () => !(await dr.present(`id:ask-${id}`)),
      );
      ctx.note('the card is no longer on Home');
      // The card goes at once; the answer goes out when the 3 seconds for Undo are over.
      let state = '(not listed)';
      await until('the ask is not answered', 15_000, async () => {
        const asks = AskListSchema.parse(JSON.parse(await d.capi(['ask', 'list', '--json'])));
        state = asks.data.items.find((a) => a.id === id)?.state ?? '(not listed)';
        return state === 'answered';
      });
      ctx.note(`capi ask list: the ask "${question}" is ${state}`);
    },
  );

  const doneTitle = `${taskTitle || 'Desktop smoke'}: mark me done`;
  await rec.step(
    {
      id: 'desktop-task-done',
      journey: JOURNEY,
      title: `Right-click a task in the sidebar → Mark done`,
      expect: `The sidebar lists "${doneTitle}" with a done mark (✅ or similar), or no longer lists it as open. The evidence shows its displayState as done.`,
    },
    ['desktop-open'],
    async (ctx) => {
      // A task of its own: the one Quoll made may be running, or already done, by now.
      await d.capi(['task', 'new', doneTitle]);
      const id = findId(JSON.parse(await d.capi(['task', 'tree', '--json'])), doneTitle);
      if (id === undefined) throw new Error(`no task "${doneTitle}" in capi task tree --json`);
      await until('the new task never reached the sidebar', 15_000, () =>
        dr.present(`id:task-${id}`),
      );
      await dr.must(`click id:task-${id} right`);
      await until('no menu entry Mark done', 5_000, () => dr.present('label:Mark done'));
      await dr.must('click label:Mark done');
      let shown = '';
      await until('the task is not done', 30_000, async () => {
        const got = await d.capi(['task', 'get', id, '--json']);
        shown = /"displayState"\s*:\s*"([a-z_]+)"/.exec(got)?.[1] ?? '';
        return shown === 'done';
      });
      ctx.note(`task ${id} displayState: ${shown}`);
      await sleep(1_500);
    },
  );
}
