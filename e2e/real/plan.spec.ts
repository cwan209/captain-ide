import { expect, origin, test } from './fixtures.ts';

interface Task {
  id: string;
  phase: string;
}

test('a draft tree reads as PLAN.md with its open comment; Approve approves it', async ({
  app,
  w,
}) => {
  const { task: root } = await w.capJson<{
    task: Task;
  }>`task new ${'Ship login'} --phase draft --brief ${'Login for the app'} --acceptance ${'people sign in'}`;
  const { task: api } = await w.capJson<{
    task: Task;
  }>`task new API --parent ${root.id} --phase draft --brief ${'Add /login'} --acceptance ${'200 on good creds'}`;
  await w.capJson`task new UI --parent ${root.id} --phase draft --brief ${'Build the form'} --acceptance ${'the form posts'}`;
  await w.capJson`comment add ${api.id} --field brief --quote ${'/login'} --body ${'and /logout?'}`;

  await app.goto(`${origin(app)}/#/task/${root.id}`);
  const plan = app.getByRole('region', { name: 'Plan' });
  await expect(plan.getByText('2 subtasks in draft')).toBeVisible();
  await expect(plan.getByText('1 open comment')).toBeVisible();
  await expect(plan.getByRole('heading', { name: '1 API' })).toBeVisible();
  await expect(plan.getByText('Add /login')).toBeVisible();
  // A draft is approved, not run by hand; the plan is read-only here.
  await expect(app.getByRole('button', { name: /^Run/ })).toHaveCount(0);
  await expect(plan.getByRole('textbox')).toHaveCount(0);

  await plan.getByRole('button', { name: 'Approve with 1 open' }).click();
  await expect(plan.getByText('approved', { exact: true })).toBeVisible();
  await expect(plan.getByRole('button', { name: /^Approve/ })).toHaveCount(0);
  const after = await w.capJson<{ task: Task }>`task get ${api.id}`;
  expect(after.task.phase).toBe('approved');
});

test('Approve on an incomplete plan lists what each leaf lacks', async ({ app, w }) => {
  const { task: root } = await w.capJson<{
    task: Task;
  }>`task new ${'Half planned'} --phase draft --brief ${'b'} --acceptance ${'a'}`;
  await w.capJson`task new ${'No acceptance'} --parent ${root.id} --phase draft --brief ${'do it'}`;
  await app.goto(`${origin(app)}/#/task/${root.id}`);
  const plan = app.getByRole('region', { name: 'Plan' });
  await plan.getByRole('button', { name: 'Approve plan' }).click();
  await expect(plan.getByRole('alert')).toContainText(/acceptance/i);
  const after = await w.capJson<{ task: Task }>`task get ${root.id}`;
  expect(after.task.phase).toBe('draft');
});
