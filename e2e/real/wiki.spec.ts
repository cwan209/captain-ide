import { expect, origin, test } from './fixtures.ts';

interface Page {
  id: string;
}

test('wiki: list, search in Chinese, a superseded page points at its replacement', async ({
  app,
  w,
}) => {
  const { task } = await w.capJson<{ task: { id: string } }>`task new ${'缓存层'}`;
  const { page: old } = await w.capJson<{
    page: Page;
  }>`wiki create ${'缓存方案'} --kind design --body ${'## 为什么\n\n我们决定用数据库做缓存。'} --task-id ${task.id}`;
  const { page: v2 } = await w.capJson<{
    page: Page;
  }>`wiki create ${'缓存方案 v2'} --kind design --body ${'改用 Postgres。'}`;
  await w.capJson`wiki supersede ${old.id} --by ${v2.id} --reason ${'压测后换 Postgres'}`;

  await app.goto(`${origin(app)}/#/wiki`);
  const rows = app.locator('ul.wiki-list li');
  await expect(rows).toHaveCount(2);
  await expect(rows.filter({ hasText: '缓存方案' }).first()).toHaveClass(/superseded/);

  await app.getByRole('searchbox').fill('数据库');
  await app.getByRole('button', { name: 'Search' }).click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText('[数据库]');

  await rows.first().getByRole('link').click();
  await expect(app.getByRole('heading', { name: '缓存方案' })).toBeVisible();
  await expect(app.getByRole('heading', { name: '为什么' })).toBeVisible();
  await expect(app.getByRole('status')).toContainText('压测后换 Postgres');
  await expect(app.getByRole('link', { name: '缓存层' })).toHaveAttribute(
    'href',
    `#/task/${task.id}`,
  );
  await app.getByRole('status').getByRole('link').click();
  await expect(app.getByRole('heading', { name: '缓存方案 v2' })).toBeVisible();

  // The task page lists the page among its artifacts.
  await app.goto(`${origin(app)}/#/task/${task.id}`);
  const arts = app.locator('section.artifacts');
  await expect(arts).toContainText('Wiki');
  await expect(arts.getByRole('link', { name: '缓存方案' })).toHaveAttribute(
    'href',
    `#/wiki/${old.id}`,
  );
});
