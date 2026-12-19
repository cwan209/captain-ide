import { expect, test } from './fixtures.ts';

test('a live run shows its terminal; messages go to the agent', async ({ app }) => {
  await app.getByRole('link', { name: 'Model-agnostic agent adapters' }).click();
  await app.getByRole('link', { name: 'Codex adapter' }).click();
  // The page title, exactly: the parent's PLAN.md also has a "Codex adapter" heading (#169), and
  // its leader's terminal is live too, so a looser check passed before the page changed and the
  // message went into the parent's box, which then unmounted (CI hang, #179).
  await expect(
    app.getByRole('heading', { level: 1, name: 'Codex adapter', exact: true }),
  ).toBeVisible();

  const terminal = app.getByTestId('terminal');
  await expect(terminal).toHaveAttribute('data-phase', 'live');
  await expect(terminal).toContainText('Claude Code');

  await app.getByLabel('Message to agent').fill('run the tests before changing anything');
  await app.getByRole('button', { name: 'Send' }).click();
  await expect(app.getByText(/Queued|Delivered/)).toBeVisible();
});

test('Run starts a run whose terminal streams, then Stop ends it', async ({ app }) => {
  // A Plan first task is a draft, which has no Run button; the mock has no scheduler, so a Run now
  // task waits for the button.
  await app.getByRole('radio', { name: 'Run now' }).click();
  await app.getByLabel('Brief').fill('Run the tests');
  await app.getByLabel('Acceptance criteria').fill('Two tests pass');
  await app.getByLabel('New task title').fill('Smoke run');
  await app.keyboard.press('Enter');
  await app.getByRole('link', { name: 'Smoke run' }).click();
  await expect(app.getByText('No runs yet.')).toBeVisible();

  await app.getByRole('button', { name: /^Run/ }).click();
  const terminal = app.getByTestId('terminal');
  await expect(terminal).toContainText('Two tests pass');
  await expect(app.locator('tr[data-run-id]')).toHaveCount(1);
  await expect(app.locator('tr[data-run-id]')).toContainText('idle, at prompt');

  await app.getByRole('button', { name: 'Stop run' }).click();
  await expect(app.locator('tr[data-run-id]')).toContainText('exited');
  await expect(app.getByTestId('replay')).toHaveAttribute('data-phase', 'ready');
  await expect(app.getByRole('button', { name: /^Run/ })).toBeVisible();
});

test('take over sends keystrokes to the terminal until handed back', async ({ app }) => {
  await app.getByRole('link', { name: 'Wiki ↔ task backlinks + superseded' }).click();
  await app.getByRole('link', { name: 'FTS over wiki pages' }).click();
  await expect(
    app.getByRole('heading', { level: 1, name: 'FTS over wiki pages', exact: true }),
  ).toBeVisible();
  const terminal = app.getByTestId('terminal');
  await expect(terminal).toHaveAttribute('data-phase', 'live');

  await app.getByRole('tab', { name: 'Take over terminal' }).click();
  await expect(app.getByText('Automatic messages are paused')).toBeVisible();
  await expect(app.locator('tr[data-run-id]').first()).toContainText('taken over');
  await terminal.click();
  await app.keyboard.type('echo hi');
  await app.keyboard.press('Enter');
  await expect(terminal).toContainText('(you typed) echo hi');

  await app.getByRole('button', { name: 'Hand back' }).click();
  await expect(app.getByLabel('Message to agent')).toBeVisible();
  await terminal.click();
  await app.keyboard.type('nope');
  await expect(terminal).not.toContainText('nope');
});

test('a finished run replays read-only from its log; back returns home', async ({ app }) => {
  await app.getByRole('link', { name: 'Model-agnostic agent adapters' }).click();
  await app.getByRole('link', { name: 'Claude Code adapter' }).click();
  await expect(app.locator('tr[data-run-id]')).toContainText('exited');
  await expect(app.getByTestId('terminal')).toHaveCount(0);
  const replay = app.getByTestId('replay');
  await expect(replay).toHaveAttribute('data-phase', 'ready');
  await expect(replay).toContainText('Claude Code');
  await expect(app.getByLabel('Message to agent')).toHaveCount(0);
  // Scrubbing to the start clears the screen; the end brings the output back.
  const scrub = app.getByLabel('Replay position');
  await scrub.fill('0');
  await expect(replay.locator('.xterm-rows')).not.toContainText('Claude Code');
  const max = await scrub.getAttribute('max');
  await scrub.fill(max ?? '0');
  await expect(replay).toContainText('Claude Code');
  await expect(app.getByRole('button', { name: /^Run/ })).toBeVisible();
  await app.goBack();
  await app.goBack();
  await expect(app.locator('tbody tr')).toHaveCount(5);
});

test('unknown task id shows an error, not a blank page', async ({ app }) => {
  await app.goto('/?latency=5#/task/t_deadbeef');
  await expect(app.getByRole('alert')).toContainText('no task');
  await expect(app.getByRole('link', { name: 'Back to tasks' })).toBeVisible();
});

test('a parent shows its run-time tree; a node shows its changed files and a patch (#107)', async ({
  app,
}) => {
  await app.getByRole('link', { name: 'Model-agnostic agent adapters' }).click();
  const tree = app.getByTestId('run-tree');
  await expect(tree).toContainText('Codex adapter');
  await tree.getByRole('button', { name: 'Codex adapter' }).click();
  const changes = app.getByTestId('changes');
  await expect(changes).toContainText('Codex adapter · live worktree');
  await changes.locator('.diff-files button').first().click();
  await expect(app.getByTestId('patch')).toContainText('+new line');
  // Another node: the open patch belonged to the old one, so it closes.
  await tree.getByRole('button', { name: 'Claude Code adapter' }).click();
  await expect(app.getByTestId('patch')).toHaveCount(0);
  await expect(app.getByTestId('artifacts')).toContainText('No verdicts or commits yet.');
});

test('a plan check run reads as a transcript, not raw stream-json', async ({ app }) => {
  await app.getByRole('link', { name: 'Side panel UI' }).click();
  await app.getByRole('link', { name: 'Panel layout plan' }).click();
  const row = app.locator('tr[data-run-id]');
  await expect(row).toHaveCount(1);
  await expect(row).toContainText('plan check');
  const transcript = app.getByTestId('transcript');
  await expect(transcript).toHaveAttribute('data-phase', 'ready');
  await expect(transcript).toContainText('One finding: the tree needs the shell first.');
  await expect(transcript).toContainText('capi plan show --json');
  await expect(transcript).toContainText('Bash failed: unknown flag');
  await expect(transcript).toContainText('Turn done');
  await expect(transcript).not.toContainText('"type"');
  await expect(transcript).not.toContainText('hook_started');
  await expect(app.getByTestId('replay')).toHaveCount(0);
});
