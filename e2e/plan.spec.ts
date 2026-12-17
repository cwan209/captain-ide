import { expect, test } from './fixtures.ts';

test('a draft plan reads as PLAN.md and Approve approves it', async ({ app }) => {
  await app.getByRole('link', { name: 'Side panel UI' }).click();
  await app.getByRole('link', { name: 'Panel layout plan' }).click();
  const plan = app.getByRole('region', { name: 'Plan' });
  await expect(plan.getByRole('heading', { name: '1 Panel shell' })).toBeVisible();
  await expect(plan.getByText('size M · draft · after: Panel shell')).toBeVisible();
  await expect(plan.getByText('2 subtasks in draft')).toBeVisible();
  // A draft is approved, not run by hand.
  await expect(app.getByRole('button', { name: /^Run/ })).toHaveCount(0);
  // Read-only: nothing to type into.
  await expect(plan.getByRole('textbox')).toHaveCount(0);

  // An open comment is shown, and approving says it goes over it.
  await expect(plan.getByText('1 open comment')).toBeVisible();
  await expect(app.getByText('No runs yet. A draft runs once its plan is approved.')).toBeVisible();
  await plan.getByRole('button', { name: 'Approve with 1 open' }).click();
  await expect(plan.getByText('approved', { exact: true })).toBeVisible();
  await expect(plan.getByRole('button', { name: /^Approve/ })).toHaveCount(0);
  await expect(plan.getByText('size M · after: Panel shell')).toBeVisible();
});
