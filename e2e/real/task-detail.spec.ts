import { join } from 'node:path';
import { expect, origin, test } from './fixtures.ts';

const ECHO = join(import.meta.dirname, 'scripts/echo-worker.yaml');
const COLOR = join(import.meta.dirname, 'scripts/color-worker.yaml');

interface Task {
  id: string;
}

test.describe('runs', () => {
  test.use({ worldOptions: { agents: { worker: ECHO } } });

  test('Run starts a live terminal; a message reaches the agent; Stop ends it and it replays', async ({
    app,
    w,
  }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Smoke run'} --brief ${'b'} --acceptance ${'a'}`;
    await app.goto(`${origin(app)}/#/task/${task.id}`);
    await expect(app.getByText('No runs yet.')).toBeVisible();

    await app.getByRole('button', { name: /^Run/ }).click();
    const terminal = app.getByTestId('terminal');
    await expect(terminal).toHaveAttribute('data-phase', 'live');
    await expect(terminal).toContainText('fake worker ready');
    await expect(app.locator('tr[data-run-id]')).toHaveCount(1);

    await app.getByLabel('Message to agent').fill('run the tests first');
    await app.getByRole('button', { name: 'Send' }).click();
    await expect(terminal).toContainText('echo: ');
    await expect(terminal).toContainText('run the tests first');

    // Destructive: the daemon asks on its second origin, which this page cannot click (§22.6).
    const [confirm] = await Promise.all([
      app.waitForEvent('popup'),
      app.getByRole('button', { name: 'Stop run' }).click(),
    ]);
    await expect(confirm.getByText('Stop this run?')).toBeVisible();
    await confirm.getByRole('button', { name: 'Confirm run.stop' }).click();
    await expect(app.locator('tr[data-run-id]')).toContainText(/exited|killed|stopped/);
    await expect(app.getByTestId('replay')).toHaveAttribute('data-phase', 'ready');
    await expect(app.getByTestId('replay')).toContainText('fake worker ready');
    await expect(app.getByRole('button', { name: /^Run/ })).toBeVisible();
  });

  test('take over sends keystrokes to the agent until handed back', async ({ app, w }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Take me'} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`run start ${task.id}`;
    await app.goto(`${origin(app)}/#/task/${task.id}`);
    const terminal = app.getByTestId('terminal');
    await expect(terminal).toHaveAttribute('data-phase', 'live');
    await expect(terminal).toContainText('fake worker ready');

    await app.getByRole('tab', { name: 'Take over terminal' }).click();
    await expect(app.getByText('Automatic messages are paused')).toBeVisible();
    await expect(app.locator('tr[data-run-id]').first()).toContainText('taken over');
    await terminal.click();
    await app.keyboard.type('typed by hand');
    await app.keyboard.press('Enter');
    await expect(terminal).toContainText('echo: typed by hand');

    await app.getByRole('button', { name: 'Hand back' }).click();
    await expect(app.getByLabel('Message to agent')).toBeVisible();
    await expect(app.locator('tr[data-run-id]').first()).not.toContainText('taken over');
  });
});

test.describe('colours', () => {
  test.use({ worldOptions: { agents: { worker: COLOR } } });

  // Claude Code paints in 24-bit colour; the fixture fails on the CSP errors the DOM renderer's
  // inline styles caused (~3/s on the Mac mini) once the page is done.
  test('a truecolor terminal renders without CSP errors', async ({ app, w }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Paint'} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`run start ${task.id}`;
    await app.goto(`${origin(app)}/#/task/${task.id}`);
    const terminal = app.getByTestId('terminal');
    await expect(terminal).toHaveAttribute('data-phase', 'live');
    await expect(terminal).toContainText('truecolor fg');
    // The colours really apply: blocked, both spans fell back to the theme's defaults.
    await expect(terminal.locator('span', { hasText: 'truecolor fg' })).toHaveCSS(
      'color',
      'rgb(215, 119, 87)',
    );
    await expect(terminal.locator('span', { hasText: 'truecolor bg' })).toHaveCSS(
      'background-color',
      'rgb(30, 60, 90)',
    );
  });
});

test('unknown task id shows an error, not a blank page', async ({ app }) => {
  await app.goto(`${origin(app)}/#/task/t_deadbeef`);
  await expect(app.getByRole('alert')).toContainText(/no task|not found/i);
  await expect(app.getByRole('link', { name: 'Back to tasks' })).toBeVisible();
});

test.describe('code', () => {
  test.use({ worldOptions: { agents: { worker: 'edit-readme' } } });

  test("a run's changes show as files, a patch and its commit", async ({ app, w }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Edit readme'} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`run start ${task.id}`;
    await app.goto(`${origin(app)}/#/task/${task.id}`);
    const changes = app.getByTestId('changes');
    await expect(changes.locator('.diff-files button').first()).toBeVisible({ timeout: 30_000 });
    await changes.locator('.diff-files button', { hasText: 'README.md' }).click();
    await expect(app.getByTestId('patch')).toContainText(task.id);
    // Commits are scanned after the run goes idle and the scan emits no event, so a page that is
    // already open does not hear of it (TS daemon too); a fresh read shows the commit.
    await expect(async () => {
      await app.reload();
      await expect(app.getByTestId('artifacts').locator('.commits li')).toHaveCount(1, {
        timeout: 1000,
      });
    }).toPass({ timeout: 20_000 });
  });
});

test.describe('verify', () => {
  test.use({ worldOptions: { agents: { verifier: 'verify-pass' } } });

  test('Verify runs the verifier; its PASS verdict shows and closes the task', async ({
    app,
    w,
  }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Check me'} --brief ${'b'} --acceptance ${'a'}`;
    await app.goto(`${origin(app)}/#/task/${task.id}`);
    await app.getByRole('button', { name: 'Verify', exact: true }).click();
    await expect(app.getByTestId('artifacts')).toContainText('Verdict PASS 2/2', {
      timeout: 30_000,
    });
    await expect(app.getByTestId('artifacts')).toContainText('all 2 criteria hold');
    await expect(app.getByRole('button', { name: 'Verify again' })).toBeVisible();
    await expect(app.getByRole('button', { name: 'Mark done' })).toHaveCount(0);
    await expect
      .poll(
        async () =>
          (await w.capJson<{ task: { intent: string } }>`task get ${task.id}`).task.intent,
      )
      .toBe('done');
  });
});

test('Mark done closes a task by hand', async ({ app, w }) => {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Close me'} --brief ${'b'} --acceptance ${'a'}`;
  await app.goto(`${origin(app)}/#/task/${task.id}`);
  await app.getByRole('button', { name: 'Mark done' }).click();
  await expect(app.getByRole('button', { name: 'Mark done' })).toHaveCount(0);
  await expect
    .poll(
      async () => (await w.capJson<{ task: { intent: string } }>`task get ${task.id}`).task.intent,
    )
    .toBe('done');
});
