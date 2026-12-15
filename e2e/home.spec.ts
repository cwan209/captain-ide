import { expect, test } from './fixtures.ts';

test('home lists top-level tasks only, with child rollups as badges', async ({ app }) => {
  const rows = app.locator('tbody tr');
  await expect(rows).toHaveCount(5);
  await expect(app.getByText('Codex adapter')).toHaveCount(0);

  const adapters = rows.filter({ hasText: 'Model-agnostic agent adapters' });
  await expect(adapters.getByText('3 asks you')).toBeVisible();
  await expect(adapters.getByText('2/4')).toBeVisible();
  await expect(adapters.getByText('in progress')).toBeVisible();
  await expect(rows.filter({ hasText: 'Wiki' }).getByText('1 FAIL')).toBeVisible();
});

test('filters narrow the list', async ({ app }) => {
  await app.getByRole('tab', { name: /Hide done/ }).click();
  await expect(app.locator('tbody tr')).toHaveCount(4);
  await expect(app.getByText('Digest + checkpoint every 2h')).toHaveCount(0);
  await app.getByRole('tab', { name: /Active/ }).click();
  await expect(app.locator('tbody tr')).toHaveCount(2);
});

test('create a task with the keyboard', async ({ app }) => {
  await expect(app.locator('tbody tr')).toHaveCount(5);
  await app.keyboard.press('c');
  await expect(app.getByLabel('New task title')).toBeFocused();
  await app.keyboard.type('Try the mock daemon');
  await app.keyboard.press('Enter');
  await expect(app.locator('tbody tr').filter({ hasText: 'Try the mock daemon' })).toBeVisible();
  await expect(app.getByLabel('New task title')).toHaveValue('');
});

test('j/k move the selection and Enter opens the task', async ({ app }) => {
  await expect(app.locator('tbody tr')).toHaveCount(5);
  await expect(app.locator('tbody tr').first()).toHaveAttribute('aria-selected', 'true');
  await app.keyboard.press('j');
  await expect(app.locator('tbody tr').nth(1)).toHaveAttribute('aria-selected', 'true');
  await app.keyboard.press('Enter');
  await expect(app.getByRole('heading', { name: 'Split task definition from runs' })).toBeVisible();
});

test('answering a question removes it from Needs you', async ({ app }) => {
  const panel = app.getByRole('region', { name: 'Needs you' });
  const card = panel.locator('article').filter({ hasText: 'statusLine totals' });
  await card.getByLabel('Answer').fill('Use statusLine totals.');
  await card.getByRole('button', { name: 'Answer' }).click();
  await expect(card).toHaveCount(0);
  await expect(panel.locator('article')).toHaveCount(3);
});

test('a permission is allowed or denied from Needs you, and the badge follows', async ({ app }) => {
  const panel = app.getByRole('region', { name: 'Needs you' });
  const card = panel.locator('article[data-kind="permission"]');
  await expect(card).toHaveCount(1);
  await expect(card.getByText('pnpm add -D @vitest/coverage-v8')).toBeVisible();
  await expect(card.getByText(/from run /)).toBeVisible();
  await card.getByRole('button', { name: 'Deny…' }).click();
  await card.getByLabel('Why deny (told to the agent)').fill('no new dev deps this week');
  await card.getByRole('button', { name: 'Deny' }).click();
  await expect(card).toHaveCount(0);
  const adapters = app.locator('tbody tr').filter({ hasText: 'Model-agnostic agent adapters' });
  await expect(adapters.getByText('2 asks you')).toBeVisible();
});
