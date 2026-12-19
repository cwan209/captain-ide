import { expect, origin, test } from './fixtures.ts';

interface Task {
  id: string;
  title: string;
  intent: string;
  archivedAt: string | null;
}

// The TUI's task menu as buttons on the task page (Luke 12/19: the web follows the TUI's buttons).
test('add a subtask, cancel and reopen, archive on a second click, delete through the daemon', async ({
  app,
  w,
}) => {
  const { task } = await w.capJson<{ task: Task }>`task new ${'Buttons'}`;
  await app.goto(`${origin(app)}/#/task/${task.id}`);

  await app.getByRole('button', { name: 'Add subtask' }).click();
  await app.getByLabel('New subtask title').fill('Clicked child');
  await app.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(app.getByLabel('New subtask title')).toBeHidden();
  const tree = await w.capJson<{ nodes: Task[] }>`task tree --depth 2`;
  expect(tree.nodes.map((n) => n.title)).toContain('Clicked child');

  await app.getByRole('button', { name: 'Cancel task' }).click();
  await expect(app.getByRole('button', { name: 'Reopen' })).toBeVisible();
  expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('cancelled');
  await app.getByRole('button', { name: 'Reopen' }).click();
  await expect(app.getByRole('button', { name: 'Cancel task' })).toBeVisible();

  // Archive asks on the page first: one click only arms it.
  await app.getByRole('button', { name: 'Archive' }).click();
  await expect(app.getByRole('button', { name: /Click again to archive/ })).toBeVisible();
  expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.archivedAt).toBeNull();
  await app.getByRole('button', { name: /Click again to archive/ }).click();
  await expect(app).toHaveURL(/#\/$/);
  expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.archivedAt).not.toBeNull();

  // Delete is destructive: the daemon asks on its own origin.
  const { task: doomed } = await w.capJson<{ task: Task }>`task new ${'Doomed'}`;
  await app.goto(`${origin(app)}/#/task/${doomed.id}`);
  const [confirm] = await Promise.all([
    app.waitForEvent('popup'),
    app.getByRole('button', { name: 'Delete' }).click(),
  ]);
  await expect(confirm.getByText('Delete this task for good?')).toBeVisible();
  await confirm.getByRole('button', { name: 'Confirm task.delete' }).click();
  await expect(app).toHaveURL(/#\/$/);
  const left = await w.capJson<{ nodes: Task[] }>`task tree --depth 2 --include-archived true`;
  expect(left.nodes.map((n) => n.id)).not.toContain(doomed.id);
});
