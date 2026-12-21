import { existsSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { chromium } from '@playwright/test';
import { expect, origin, test } from './fixtures.ts';

/**
 * The Chrome the daemon drives, found as the black-box browser case finds it. On GitHub's Ubuntu
 * runners Playwright's Chrome for Testing cannot start its sandbox (no AppArmor profile for it), while
 * the preinstalled Google Chrome can, so that one comes before Playwright's.
 */
const CHROME =
  [
    process.env['CAPTAIN_BLACKBOX_CHROME'],
    process.env['PW_CHROMIUM_PATH'],
    '/usr/bin/google-chrome',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ].find((p) => p !== undefined && p !== '' && existsSync(p)) ?? chromium.executablePath();

interface Tab {
  id: string;
}

/**
 * A dev server on 127.0.0.1 whose form retitles the page, so the panel's label shows it worked. The
 * input fills the page: a click anywhere on the screencast lands in it.
 */
async function devServer(): Promise<{ server: Server; url: string }> {
  const server = createServer((_req, res) => {
    res.setHeader('content-type', 'text/html');
    res.end(`<title>Test Login</title><h1>Sign in</h1>
      <form onsubmit="event.preventDefault();document.title='Hello '+document.getElementById('email').value">
      <input id="email" type="text" style="position:fixed;inset:0;width:100%;height:100%"><button type="submit">Go</button></form>`);
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { server, url: `http://127.0.0.1:${String((server.address() as AddressInfo).port)}/` };
}

test.describe('browser panel (M4.5)', () => {
  test.use({ worldOptions: { env: { CAPTAIN_CHROME: CHROME, CAPTAIN_BROWSER_HEADED: '0' } } });

  test('open a page from the task, type into it, hand back and take over again', async ({
    app,
    w,
  }) => {
    const { server, url } = await devServer();
    try {
      const { task } = await w.capJson<{
        task: Tab;
      }>`task new ${'Web app'} --brief ${'b'} --acceptance ${'a'}`;
      await app.goto(`${origin(app)}/#/task/${task.id}`);
      const pane = app.getByRole('region', { name: 'Browser' });
      await pane.getByLabel('Address').fill(url);
      await pane.getByRole('button', { name: 'Open' }).click();
      // The screencast arrives: the canvas is labelled with the page's own title.
      await expect(pane.getByLabel('Page: Test Login')).toBeVisible({ timeout: 30_000 });
      await expect(pane.getByRole('tab')).toHaveCount(1);
      // Opening it was the person acting, so the person drives until handing back (§20.1).
      await expect(pane.getByText('You are driving: agents wait')).toBeVisible();
      await pane.locator('canvas').click();
      await app.keyboard.type('luke');
      await app.keyboard.press('Enter');
      // The keys reached the page: read it back as the agents would.
      await expect
        .poll(async () => {
          const { session } = await w.capJson<{
            session: { tabs: Tab[] };
          }>`browser list --task-id ${task.id}`;
          const tab = session.tabs[0];
          if (tab === undefined) return '';
          return (await w.capJson<{ title: string }>`browser snapshot ${tab.id}`).title;
        })
        .toBe('Hello luke');

      await pane.getByRole('button', { name: 'Hand back to agents' }).click();
      await expect(pane.getByText('agents may act', { exact: true })).toBeVisible();
      await pane.getByRole('button', { name: 'Take over' }).click();
      await expect(pane.getByText('You are driving: agents wait')).toBeVisible();
    } finally {
      server.close();
    }
  });
});
