import { expect, origin, test } from './fixtures.ts';

interface Connector {
  name: string;
  roles: string[];
  autoApprove: string[];
}

const list = async (w: { capJson: <T>(s: TemplateStringsArray, ...v: unknown[]) => Promise<T> }) =>
  (await w.capJson<{ items: Connector[] }>`connector list`).items;

test('connectors: add, choose roles and tools, remove after confirming on the second origin', async ({
  app,
  w,
}) => {
  await app.goto(`${origin(app)}/#/connectors`);
  await expect(app.getByText('No connectors yet.')).toBeVisible();
  await app.getByLabel('Connector name').fill('atl');
  await app.getByLabel('MCP server URL').fill('https://mcp.example.com/mcp');
  await app.getByRole('button', { name: 'Add' }).click();
  const row = app.locator('li.connector').filter({ hasText: 'atl' });
  await expect(row).toContainText('not signed in');
  expect((await list(w)).map((c) => c.name)).toEqual(['atl']);

  await row.getByRole('checkbox', { name: 'leader' }).click();
  await expect.poll(async () => (await list(w))[0]?.roles).toContain('leader');
  await row.getByRole('textbox').fill('search, getIssue');
  await row.getByRole('button', { name: 'Save' }).click();
  await expect.poll(async () => (await list(w))[0]?.autoApprove).toEqual(['search', 'getIssue']);

  const [confirm] = await Promise.all([
    app.waitForEvent('popup'),
    row.getByRole('button', { name: 'Remove' }).click(),
  ]);
  await expect(confirm.getByText('Remove connector atl?')).toBeVisible();
  await confirm.getByRole('button', { name: 'Confirm connector.remove' }).click();
  await expect(app.getByText('No connectors yet.')).toBeVisible();
  expect(await list(w)).toEqual([]);
});
