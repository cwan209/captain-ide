import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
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

test.describe('new task: run now or plan first', () => {
  test.use({ worldOptions: { agents: { worker: 'idle' }, env: { CAPTAIN_SCHEDULER: '1' } } });

  test('Plan first makes a draft; Run now needs brief and acceptance, then a worker starts', async ({
    app,
    w,
  }) => {
    const form = app.locator('form.new-task');
    const create = form.getByRole('button', { name: 'Create' });
    await expect(form.getByRole('radio', { name: 'Plan first' })).toHaveAttribute(
      'aria-checked',
      'true',
    );
    await app.getByLabel('New task title').fill('Planned in the browser');
    await create.click();
    const rows = app.locator('tbody tr');
    await expect(rows.filter({ hasText: 'Planned in the browser' })).toBeVisible();
    // The form clears itself once the call returns; typing before that would be wiped.
    await expect(app.getByLabel('New task title')).toHaveValue('');

    await app.getByLabel('New task title').fill('Run from the browser');
    await form.getByRole('radio', { name: 'Run now' }).click();
    // Approving needs both, so the button waits for them.
    await expect(create).toBeDisabled();
    await form.getByLabel('Brief').fill('Write a script');
    await form.getByLabel('Acceptance criteria').fill('The script runs');
    await create.click();
    await expect(rows.filter({ hasText: 'Run from the browser' })).toBeVisible();

    const { nodes } = await w.capJson<{
      nodes: (Task & { phase: string })[];
    }>`task tree --depth 1`;
    const phase = (t: string) => nodes.find((n) => n.title === t)?.phase;
    expect(phase('Planned in the browser')).toBe('draft');
    const ran = nodes.find((n) => n.title === 'Run from the browser');
    if (ran === undefined) throw new Error('Run from the browser was not created');
    await expect
      .poll(
        async () => (await w.capJson<{ task: { phase: string } }>`task get ${ran.id}`).task.phase,
      )
      .toBe('approved');
    await expect
      .poll(
        async () =>
          (await w.capJson<{ items: { role: string }[] }>`run list --task-id ${ran.id}`).items.map(
            (r) => r.role,
          ),
        { timeout: 30_000 },
      )
      .toEqual(['worker']);
  });
});

/** A workspace that is a folder of repositories (Luke's ~/repos): alpha and beta. */
function repoFolder(): string {
  const ws = realpathSync(mkdtempSync('/tmp/cpt-e2e-repos-'));
  // A git hook's GIT_DIR must not send these commits to the real repository.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  );
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], {
      cwd,
      env,
      stdio: 'pipe',
    });
  for (const name of ['alpha', 'beta']) {
    const dir = join(ws, name);
    execFileSync('mkdir', [dir]);
    git(dir, 'init', '-q', '-b', 'main');
    writeFileSync(join(dir, 'README.md'), `# ${name}\n`);
    git(dir, 'add', '-A');
    git(dir, 'commit', '-q', '-m', 'initial');
  }
  return ws;
}

test.describe('new task in a folder of repositories (#353)', () => {
  test.use({ worldOptions: { env: { CAPTAIN_WORKSPACE: repoFolder() } } });

  test('the form asks which repository, or none, and the task gets it', async ({ app, w }) => {
    const form = app.locator('form.new-task');
    const create = form.getByRole('button', { name: 'Create' });
    const repo = form.getByLabel('Repository');
    await expect(repo.locator('option')).toHaveText([
      'Repository…',
      'alpha',
      'beta',
      'No repository (files in Artifacts/)',
    ]);
    await app.getByLabel('New task title').fill('In beta');
    // Nowhere to run yet: the button waits for a choice.
    await expect(create).toBeDisabled();
    await repo.selectOption('beta');
    await create.click();
    const rows = app.locator('tbody tr');
    await expect(rows.filter({ hasText: 'In beta' })).toBeVisible();
    await expect(app.getByLabel('New task title')).toHaveValue('');
    await app.getByLabel('New task title').fill('No code');
    await repo.selectOption({ label: 'No repository (files in Artifacts/)' });
    await create.click();
    await expect(rows.filter({ hasText: 'No code' })).toBeVisible();
    await expect(form.locator('.error-line')).toHaveCount(0);

    const { nodes } = await w.capJson<{ nodes: Task[] }>`task tree --depth 1`;
    const get = async (title: string) => {
      const id = nodes.find((n) => n.title === title)?.id ?? '';
      return (await w.capJson<{ task: { repo: string | null; noRepo: boolean } }>`task get ${id}`)
        .task;
    };
    expect(await get('In beta')).toMatchObject({ repo: 'beta', noRepo: false });
    expect(await get('No code')).toMatchObject({ noRepo: true });
  });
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
