import { expect, test } from './fixtures.ts';

interface Status {
  run: { id: string } | null;
  mode: string;
}

/**
 * v2: Captain runs as interactive Claude in a pty (CAPTAIN_CAPTAIN_TERMINAL, on in production, forced
 * on here). The dock still sends through captain.send and reads captain.history.
 */
test.describe('Captain dock, Captain in a terminal', () => {
  test.use({
    worldOptions: { agents: { captain: 'captain' }, env: { CAPTAIN_CAPTAIN_TERMINAL: '1' } },
  });

  test('the dock stays a chat; Ctrl+` shows the same terminal and back, without a new session', async ({
    app,
    w,
  }) => {
    const dock = app.getByRole('region', { name: 'Captain chat' });
    const input = dock.getByRole('textbox', { name: 'Message Captain' });
    await input.fill('hello');
    await input.press('Enter');
    await expect(dock.getByText('Hello, I am Captain. Nothing is running yet.')).toBeVisible({
      timeout: 30_000,
    });
    await expect(dock.getByText('hello', { exact: true })).toBeVisible();
    await expect(dock).toContainText('in terminal');
    const first = await w.capJson<Status>`captain status`;
    expect(first.mode).toBe('terminal');

    // Still a chat once Captain is up: a second message goes in and its answer comes back.
    await input.fill('what is blocked?');
    await input.press('Enter');
    await expect(dock.getByText('Captain: what is blocked?')).toBeVisible({ timeout: 30_000 });

    await app.keyboard.press('Control+Backquote');
    // Captain's own pty, live; what is on screen depends on how far its long first prompt scrolled.
    const term = dock.getByTestId('terminal');
    await expect(term).toHaveAttribute('data-phase', 'live');
    await expect(dock.getByRole('textbox', { name: 'Message Captain' })).toHaveCount(0);
    await app.keyboard.press('Control+Backquote');
    await expect(input).toBeVisible();
    await expect(dock.getByText('Captain: what is blocked?')).toBeVisible();

    // The same session throughout: toggling the view never swaps Captain for a headless one.
    const after = await w.capJson<Status>`captain status`;
    expect(after.mode).toBe('terminal');
    expect(after.run?.id).toBe(first.run?.id);
  });
});
