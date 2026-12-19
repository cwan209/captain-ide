import { existsSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { chromium } from '@playwright/test';
import { expect, origin, test } from './fixtures.ts';

// The shared browser (§20) needs a Chrome for the daemon to start: Playwright's own Chromium.
const CHROME = process.env['PW_CHROMIUM_PATH'] ?? chromium.executablePath();
const RUST = process.env['CAPTAIN_BLACKBOX_IMPL'] === 'rust';

interface Session {
  session: { control: string; tabs: { id: string }[] };
}

/** A page with a focused input that echoes what was typed, so keys from the panel can be checked. */
async function devServer(): Promise<{ server: Server; url: string }> {
  const server = createServer((_req, res) => {
    res.setHeader('content-type', 'text/html');
    res.end(
      `<title>Panel test</title><input id="name" autofocus>` +
        `<p id="out"></p><script>document.getElementById('name').addEventListener('input',` +
        `(e)=>{document.getElementById('out').textContent='Hello '+e.target.value})</script>`,
    );
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { server, url: `http://127.0.0.1:${String((server.address() as AddressInfo).port)}/` };
}

test.describe('browser panel', () => {
  test.skip(!RUST, 'only the Rust daemon has the shared browser');
  test.skip(!existsSync(CHROME), `no Chrome at ${CHROME}`);
  // Like Playwright's own launch: GitHub's Ubuntu 24.04 runners refuse Chrome's sandbox (AppArmor).
  test.use({ worldOptions: { env: { CAPTAIN_CHROME: CHROME, CAPTAIN_BROWSER_SANDBOX: '0' } } });

  test('shows the live tab; take over sends keys to the page until handed back', async ({
    app,
    w,
  }) => {
    const { server, url } = await devServer();
    try {
      const { task } = await w.capJson<{
        task: { id: string };
      }>`task new ${'Browse'} --brief ${'b'} --acceptance ${'a'}`;
      const { tab } = await w.capJson<{
        tab: { id: string };
      }>`browser open ${url} --task-id ${task.id}`;

      await app.goto(`${origin(app)}/#/task/${task.id}`);
      const pane = app.getByRole('region', { name: 'Browser' });
      await expect(pane.getByRole('tab', { name: /Panel test/ })).toBeVisible();
      const page = pane.getByLabel('Page: Panel test');
      await expect(page).toBeVisible();
      // Opening a tab is the person's own action, so they drive until they hand back.
      await expect(pane.getByText('You are driving: agents wait')).toBeVisible();
      await pane.getByRole('button', { name: 'Hand back to agents' }).click();
      await expect(pane.getByText('agents may act', { exact: true })).toBeVisible();

      await pane.getByRole('button', { name: 'Take over' }).click();
      await expect(pane.getByText('You are driving: agents wait')).toBeVisible();
      await expect
        .poll(
          async () => (await w.capJson<Session>`browser list --task-id ${task.id}`).session.control,
        )
        .toBe('user');

      // Keys on the focused canvas reach the page's focused input.
      await page.focus();
      await app.keyboard.type('from panel');
      await expect
        .poll(async () => (await w.capJson<{ text: string }>`browser snapshot ${tab.id}`).text)
        .toContain('Hello from panel');

      await pane.getByRole('button', { name: 'Hand back to agents' }).click();
      await expect(pane.getByRole('button', { name: 'Take over' })).toBeVisible();
      await expect
        .poll(
          async () => (await w.capJson<Session>`browser list --task-id ${task.id}`).session.control,
        )
        .toBe('agent');
    } finally {
      // The world's close stops the daemon, and the daemon its Chrome.
      server.close();
    }
  });
});
