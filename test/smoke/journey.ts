import { expect, type BrowserContext, type Page } from '@playwright/test';
import {
  AGENT_REPLY_MS,
  CAPTAIN_PLAN_MS,
  echoMessage,
  newScenario,
  pickChildren,
  planMessage,
} from './scenario.ts';
import type { Recorder } from './steps.ts';

/** What the journey needs from the installed Captain; run.ts provides it. */
export interface Installed {
  /** Run the installed `capi` (temp HOME, smoke CAPTAIN_HOME). Throws on a non-zero exit. */
  capi: (args: readonly string[]) => Promise<string>;
  context: BrowserContext;
  page: Page;
  workerModel: string;
}

/**
 * The critical user journeys that exist today (M2): open the app, create a task, have Captain plan
 * it into subtasks, work with those nodes, run one and talk to its agent in the terminal, stop it.
 * Each step drives the real browser UI the way a person would; the CLI is used only where the CLI
 * is the journey (`capi task tree`).
 */
export async function runJourney(rec: Recorder, app: Installed, loginUrl: string): Promise<void> {
  const { page } = app;
  const sc = newScenario();
  const { nonce, parentTitle, hello, echo } = sc;
  let parentId = '';
  let helloId = '';
  let otherId = '';

  await rec.step(
    {
      id: 'open-app',
      journey: 'Open Captain',
      title: 'Open the browser version with the one-time login link from `capi open --print`',
      expect:
        'The Captain home page: a task list (empty, since this is a fresh install), a field to create a new top-level task, and a Captain chat panel saying no conversation yet.',
    },
    ['install', 'daemon-up'],
    async () => {
      await page.goto(loginUrl);
      await expect(page.getByLabel('New task title')).toBeVisible({ timeout: 30_000 });
      // Screenshot only once the first load settled: the dock says "Loading…" until its history is in.
      await expect(
        page.getByRole('region', { name: 'Captain chat' }).getByText(/No conversation yet/),
      ).toBeVisible({ timeout: 15_000 });
    },
  );

  await rec.step(
    {
      id: 'create-task',
      journey: 'Create a main task',
      title: `Create the top-level task "${parentTitle}" from the home page`,
      expect: `The task list shows a row titled "${parentTitle}".`,
    },
    ['open-app'],
    async () => {
      await page.getByLabel('New task title').fill(parentTitle);
      await page.getByLabel('New task title').press('Enter');
      const row = page.locator('tr[data-task-id]', { hasText: parentTitle });
      await expect(row).toBeVisible({ timeout: 15_000 });
      parentId = (await row.getAttribute('data-task-id')) ?? '';
      if (parentId === '') throw new Error('task row has no data-task-id');
    },
  );

  await rec.step(
    {
      id: 'captain-plan',
      journey: 'Captain plans the task into a tree',
      title: 'Ask Captain in the chat panel to plan the task into three subtasks',
      expect: `The Captain chat shows the person's message, then Captain working (commands it ran) and a reply from Captain that contains PLAN-DONE-${nonce}. Captain answered; it is not stuck on "working".`,
    },
    ['create-task'],
    async (ctx) => {
      const dock = page.getByRole('region', { name: 'Captain chat' });
      const input = dock.getByRole('textbox', { name: 'Message Captain' });
      await input.fill(planMessage(sc, parentId, app.workerModel));
      await input.press('Enter');
      const reply = dock.locator('.dock-bubble.captain', { hasText: `PLAN-DONE-${nonce}` });
      try {
        await expect(reply.first()).toBeVisible({ timeout: CAPTAIN_PLAN_MS });
        // The reply can show before the dock's status catches up; a person would see "working".
        await expect(dock.locator('.dock-status')).toContainText('idle', { timeout: 30_000 });
      } finally {
        // On a timeout this is the diagnosis: what Captain said, and the state it is stuck in.
        ctx.note(`Captain chat:\n${await dock.innerText().catch(() => '(unreadable)')}`);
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
        'The evidence is `capi task tree` output: the parent task with exactly three child tasks under it, one of them titled "Say hello".',

      textOnly: true,
    },
    ['captain-plan'],
    async (ctx) => {
      ctx.note(await app.capi(['task', 'tree', parentId]));
      ({ helloId, otherId } = pickChildren(
        await app.capi(['task', 'tree', parentId, '--json']),
        parentId,
      ));
    },
  );

  await rec.step(
    {
      id: 'tree-ui',
      journey: 'Interact with the task tree',
      title: 'Open the parent task: its Subtasks section lists the three subtasks',
      expect:
        'The parent task page with a "Subtasks · 0/3 done" section listing three subtasks, one of them "Say hello".',
    },
    ['tree-cli'],
    async () => {
      await page.goto(`${new URL(page.url()).origin}/#/task/${parentId}`);
      await expect(page.getByRole('heading', { name: parentTitle })).toBeVisible();
      await expect(page.getByText(/Subtasks · 0\/3 done/)).toBeVisible({ timeout: 15_000 });
      await expect(page.locator('ul.subtasks li')).toHaveCount(3);
    },
  );

  await rec.step(
    {
      id: 'node-done',
      journey: 'Interact with the task tree',
      title: 'Open another subtask, mark it done, go back to the parent',
      expect: 'The parent task page now shows "Subtasks · 1/3 done", one subtask marked done.',
    },
    ['tree-ui'],
    async () => {
      await page.locator(`ul.subtasks a[href="#/task/${otherId}"]`).click();
      await page.getByRole('button', { name: 'Mark done' }).click();
      await expect(page.getByRole('button', { name: 'Mark done' })).toHaveCount(0);
      await page.goto(`${new URL(page.url()).origin}/#/task/${parentId}`);
      await expect(page.getByText(/Subtasks · 1\/3 done/)).toBeVisible({ timeout: 15_000 });
    },
  );

  await rec.step(
    {
      id: 'run-node',
      journey: 'Run a task node and talk to its agent',
      title: 'Open "Say hello" and press Run: a real Claude Code starts in the terminal',
      expect: `The "Say hello" task page with a LIVE terminal running Claude Code; the agent has answered ${hello.toUpperCase()} (the word ${hello} in capitals).`,
    },
    ['tree-cli', 'tree-ui'],
    async () => {
      await page.locator(`ul.subtasks a[href="#/task/${helloId}"]`).click();
      await page.getByRole('button', { name: /^Run/ }).click();
      const terminal = page.getByTestId('terminal');
      await expect(terminal).toHaveAttribute('data-phase', 'live', { timeout: 60_000 });
      await expect(terminal).toContainText(hello.toUpperCase(), { timeout: AGENT_REPLY_MS });
    },
  );

  await rec.step(
    {
      id: 'message-agent',
      journey: 'Run a task node and talk to its agent',
      title: `Send the agent a message from the terminal pane: "Reply with only this word in capital letters: ${echo}"`,
      expect: `The terminal shows the message and the agent's answer ${echo.toUpperCase()}.`,
    },
    ['run-node'],
    async () => {
      await page.getByLabel('Message to agent').fill(echoMessage(sc));
      await page.getByRole('button', { name: 'Send' }).click();
      await expect(page.getByTestId('terminal')).toContainText(echo.toUpperCase(), {
        timeout: AGENT_REPLY_MS,
      });
    },
  );

  await rec.step(
    {
      id: 'stop-confirm',
      journey: 'Run a task node and talk to its agent',
      title: 'Press "Stop run": the daemon opens its confirm page in a new tab',
      expect:
        'A page titled "Captain asks you to confirm" for run.stop, with Confirm and Cancel buttons.',
    },
    ['run-node'],
    async () => {
      const popup = app.context.waitForEvent('page');
      await page.getByRole('button', { name: 'Stop run' }).click();
      const confirm = await popup;
      await expect(confirm.getByText('Captain asks you to confirm')).toBeVisible({
        timeout: 15_000,
      });
      rec.attachPage(confirm);
    },
  );

  await rec.step(
    {
      id: 'stop-run',
      journey: 'Run a task node and talk to its agent',
      title: 'Confirm: the run ends and its terminal turns into a read-only replay',
      expect:
        'Back on the "Say hello" task: the run is ended (no LIVE badge, an exited run in the runs table) and the Run button is offered again.',
    },
    ['stop-confirm'],
    async () => {
      const confirm = app.context.pages().at(-1);
      rec.attachPage(page);
      if (confirm === undefined || confirm === page) throw new Error('confirm tab is gone');
      await confirm.getByRole('button', { name: /^Confirm/ }).click();
      await page.bringToFront();
      await expect(page.getByRole('button', { name: /^Run/ })).toBeVisible({ timeout: 60_000 });
      await expect(page.getByTestId('replay')).toBeVisible({ timeout: 15_000 });
    },
  );
  rec.attachPage(page);
}
