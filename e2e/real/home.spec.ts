import { expect, test } from './fixtures.ts';

interface Task {
  id: string;
  title: string;
  version: number;
}

test('home lists top-level tasks with subtask rollups; c creates a task the daemon stores', async ({
  app,
  w,
}) => {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship login'}`;
  await w.capJson`task new API --parent ${root.id} --brief ${'Add /login'} --acceptance ${'200'}`;
  const rows = app.locator('tbody tr');
  // Created after the page loaded: the list follows task.created events.
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText('Ship login');
  await expect(rows.first()).toContainText('0/1');
  await expect(app.getByText('API', { exact: true })).toHaveCount(0);

  await app.keyboard.press('c');
  await expect(app.getByLabel('New task title')).toBeFocused();
  await app.keyboard.type('Made in the browser');
  await app.keyboard.press('Enter');
  await expect(rows.filter({ hasText: 'Made in the browser' })).toBeVisible();
  const { nodes } = await w.capJson<{ nodes: Task[] }>`task tree --depth 1`;
  expect(nodes.map((t) => t.title)).toContain('Made in the browser');

  await rows.filter({ hasText: 'Ship login' }).getByRole('link').click();
  await expect(
    app.getByRole('heading', { level: 1, name: 'Ship login', exact: true }),
  ).toBeVisible();
});

test.describe('Needs you', () => {
  test.use({ worldOptions: { agents: { worker: 'ask-then-finish' } } });

  test('a question from a run is answered from Needs you and reaches the agent', async ({
    app,
    w,
  }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Pick a cache'} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`run start ${task.id}`;
    const panel = app.getByRole('region', { name: 'Needs you' });
    const card = panel.locator('article').filter({ hasText: 'Postgres or SQLite for the cache?' });
    await expect(card).toBeVisible();
    await card.getByLabel('Answer').fill('SQLite');
    await card.getByRole('button', { name: 'Answer' }).click();
    await expect(card).toHaveCount(0);
    // The agent got it and moved on: it hands the task to verification only after the answer.
    await expect
      .poll(
        async () =>
          (await w.capJson<{ task: { intent?: string } }>`task get ${task.id}`).task.intent,
        {
          timeout: 30_000,
        },
      )
      .toBe('verify');
  });
});

test.describe('Needs you permissions', () => {
  test.use({ worldOptions: { agents: { worker: 'ask-permission' } } });

  test('a permission is allowed, then the next one denied, from Needs you', async ({ app, w }) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Touch a file'} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`run start ${task.id}`;
    const panel = app.getByRole('region', { name: 'Needs you' });
    const card = panel.locator('article[data-kind="permission"]');
    await expect(card).toHaveCount(1);
    await expect(card.getByText('touch approved.txt')).toBeVisible();
    await card
      .getByRole('button', { name: /^Allow/ })
      .first()
      .click();
    await expect(card.getByText('/etc/hosts')).toBeVisible();
    await card.getByRole('button', { name: 'Deny…' }).click();
    await card.getByLabel('Why deny (told to the agent)').fill('not that file');
    await card.getByRole('button', { name: 'Deny' }).click();
    await expect(card).toHaveCount(0);
  });
});
