// The desktop journey's second half (journey-desktop.ts opens the app and creates the task): the
// worker in the task page's terminal (line P/T), a Needs-you card answered on Home (line H), and the
// task marked done from its right-click menu (line P). Element ids are the ones those lines publish.
import type { Driver } from './driver.ts';
import type { Recorder } from './steps.ts';

const JOURNEY = 'Desktop app';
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
      title: `The new task's page: its tree and the worker's terminal (Claude Code) for "${taskTitle}"`,
      expect: `The task page for "${taskTitle}": a task tree on the left, and a terminal with a title bar (task name · model · state …) showing Claude Code working on the brief, with an input box under it. No "no agent yet" placeholder.`,
    },
    ['desktop-new-task'],
    async (ctx) => {
      taskId = findId(JSON.parse(await d.capi(['task', 'tree', '--json'])), taskTitle) ?? '';
      if (taskId === '') throw new Error(`no task "${taskTitle}" in capi task tree --json`);
      ctx.note(`task id ${taskId}`);
      if (!(await dr.present('id:task-page'))) await dr.must(`click id:task-${taskId}`);
      await until('no task page (id:task-page)', 15_000, () => dr.present('id:task-page'));
      await until('the worker terminal never appeared (id:term-title)', 120_000, () =>
        dr.present('id:term-title'),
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
  await rec.step(
    {
      id: 'desktop-needs-you',
      journey: JOURNEY,
      title:
        'A question for you (`capi ask create --route-to user`) shows on Home; answer it in the card',
      expect: `Home with the Needs-you area: a notice that the answer was sent (回答：已发出 or similar), and the question "${question}" is no longer waiting there. The evidence shows the ask answered.`,
    },
    ['desktop-open'],
    async (ctx) => {
      const out = await d.capi(['ask', 'create', question, '--route-to', 'user', '--json']);
      const id = askId(out);
      if (id === undefined) throw new Error(`no ask id in: ${out}`);
      ctx.note(`ask ${id}`);
      await dr.must('click id:home');
      await until(`no card ask-${id} on Home`, 20_000, () => dr.present(`id:ask-${id}`));
      await dr.must(`click id:ask-${id}-0`);
      await until('no answer box', 5_000, () => dr.present(`id:ask-${id}-input`));
      await dr.must(`click id:ask-${id}-input`);
      await dr.must('type blue');
      await dr.must('key enter');
      await until('no asks-notice after answering', 15_000, () => dr.present('id:asks-notice'));
      await until(
        'the card is still there 15 s after answering',
        15_000,
        async () => !(await dr.present(`id:ask-${id}`)),
      );
      ctx.note(`$ capi ask list\n${await d.capi(['ask', 'list'])}`);
    },
  );

  await rec.step(
    {
      id: 'desktop-task-done',
      journey: JOURNEY,
      title: `Right-click the task in its tree → 标为完成 (confirm if a run is live)`,
      expect: `The task page for "${taskTitle}" with the task shown as done (a done mark / 完成), and a notice about it. The evidence shows the task as done (phase or displayState).`,
    },
    ['desktop-task-terminal'],
    async (ctx) => {
      await dr.must(`click id:task-${taskId}`);
      await until('no task page', 15_000, () => dr.present('id:task-page'));
      await dr.must(`click id:task-row-${taskId} right`);
      await dr.must('click label:标为完成');
      // A live run asks first; the confirm button carries the item's label (标为完成 / 取消).
      await sleep(800);
      if (await dr.present('label:标为完成')) await dr.must('click label:标为完成');
      let phase = '';
      await until('the task is not done', 30_000, async () => {
        const got = await d.capi(['task', 'get', taskId, '--json']);
        phase = /"phase"\s*:\s*"([a-z_]+)"/.exec(got)?.[1] ?? '';
        // 标为完成 sets the intent; displayState turns done while phase stays where the work left it.
        const shown = /"displayState"\s*:\s*"([a-z_]+)"/.exec(got)?.[1] ?? '';
        if (shown === 'done' && phase !== 'done') phase = `${phase} (displayState done)`;
        return phase === 'done' || shown === 'done';
      });
      ctx.note(`task ${taskId} phase: ${phase}`);
      await sleep(1_500);
    },
  );
}
