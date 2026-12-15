import { expect, test } from './fixtures.ts';

test('dock: person turns are bubbles, agent turns fold, captain say stands out', async ({
  app,
}) => {
  const dock = app.getByRole('region', { name: 'Captain chat' });
  await expect(dock.getByText('Hold the side panel until adapters is done.')).toBeVisible();
  const fold = dock.getByRole('button', { name: /agent.*ended: exited/ });
  await expect(fold).toHaveAttribute('aria-expanded', 'false');
  await expect(dock.getByText('codex-spawn is in verify; started the verifier.')).toHaveCount(0);
  await expect(dock.getByText(/codex-spawn finished and is being verified/)).toBeVisible();
  await fold.click();
  await expect(dock.getByText('codex-spawn is in verify; started the verifier.')).toBeVisible();
  await dock.getByRole('button', { name: /Ran 2 commands · 1 failed/ }).click();
  await expect(dock.locator('.dock-rows li.tone-bad')).toHaveText(/--intent blocked$/);
});

test('dock: send a message, run a slash command, Ctrl+` to the terminal and back', async ({
  app,
}) => {
  const dock = app.getByRole('region', { name: 'Captain chat' });
  const input = dock.getByRole('textbox', { name: 'Message Captain' });
  await input.fill('What is blocked?');
  await input.press('Enter');
  await expect(dock.getByText('What is blocked?', { exact: true })).toBeVisible();
  await expect(dock.getByText(/Noted: "What is blocked\?"/)).toBeVisible();

  await input.fill('/ta');
  await expect(dock.getByRole('option', { name: /\/tasks/ })).toBeVisible();
  await input.press('Enter');
  await expect(dock.getByText(/Model-agnostic agent adapters/)).toBeVisible();

  await app.keyboard.press('Control+Backquote');
  await expect(dock.locator('.xterm')).toBeVisible();
  await expect(dock.getByRole('textbox', { name: 'Message Captain' })).toHaveCount(0);
  await app.keyboard.press('Control+Backquote');
  await expect(dock.getByRole('textbox', { name: 'Message Captain' })).toBeVisible();
});
