import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { _electron, expect, test, type ElectronApplication, type Page } from '@playwright/test';

/**
 * The real Electron shell against the mock daemon over the real socket protocol: handshake, calls,
 * subscriptions and terminal frames all go through main and the sandboxed preload. Needs
 * `pnpm --filter @captain/desktop build` first (the e2e script does it).
 */
const desktop = join(import.meta.dirname, '..', 'packages', 'desktop');
const electronPath = createRequire(join(desktop, 'package.json'))('electron') as string;

// One app for the whole file: the shell is single-instance by design.
test.describe.configure({ mode: 'serial' });

let daemon: ChildProcess;
let app: ElectronApplication;
let win: Page;
const problems: string[] = [];

test.beforeAll(async () => {
  const home = mkdtempSync(join(tmpdir(), 'cap-e2e-'));
  daemon = spawn(process.execPath, [join(desktop, 'dist', 'mockDaemon.cjs')], {
    env: { ...process.env, CAPTAIN_HOME: home },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  await new Promise<void>((resolve) =>
    daemon.stdout?.once('data', () => {
      resolve();
    }),
  );
  app = await _electron.launch({
    executablePath: electronPath,
    // Linux CI has no setuid chrome-sandbox; the renderer's own sandbox flag is still checked below.
    args: [...(process.platform === 'linux' ? ['--no-sandbox'] : []), desktop],
    env: { ...process.env, CAPTAIN_HOME: home },
  });
  win = await app.firstWindow();
  win.on('console', (m) => {
    if (m.type() === 'error') problems.push(m.text());
  });
  win.on('pageerror', (e) => problems.push(e.message));
});

test.afterAll(async () => {
  await app.close();
  daemon.kill();
  expect(problems, 'console errors or CSP violations').toEqual([]);
});

test('window is hardened and the page has no Node', async () => {
  const prefs = await app.evaluate(({ BrowserWindow }) => {
    const w = BrowserWindow.getAllWindows()[0];
    // Not in Electron's typings but present at runtime; the page-side check below backs it up.
    const wc = w?.webContents as
      | (Electron.WebContents & { getLastWebPreferences?: () => Electron.WebPreferences | null })
      | undefined;
    const p = wc?.getLastWebPreferences?.();
    return {
      contextIsolation: p?.contextIsolation,
      nodeIntegration: p?.nodeIntegration,
      sandbox: p?.sandbox,
      url: wc?.getURL(),
    };
  });
  expect(prefs).toEqual({
    contextIsolation: true,
    nodeIntegration: false,
    sandbox: true,
    url: 'app://captain/',
  });
  const globals = await win.evaluate(() => [typeof globalThis.require, typeof globalThis.process]);
  expect(globals).toEqual(['undefined', 'undefined']);
});

test('home loads from the daemon over the socket', async () => {
  await expect(win.locator('tbody tr')).toHaveCount(5);
  await expect(win.locator('.status-pill')).toContainText('daemon · epoch 1');
});

test('task detail streams a live terminal through the MessagePort bridge', async () => {
  await win.getByRole('link', { name: 'Model-agnostic agent adapters' }).click();
  await win.getByRole('link', { name: 'Codex adapter' }).click();
  const terminal = win.getByTestId('terminal');
  await expect(terminal).toHaveAttribute('data-phase', 'live');
  await expect(terminal).toContainText('Claude Code');

  await win.getByRole('tab', { name: 'Take over terminal' }).click();
  // Keystrokes before the take over lands are dropped, as the daemon would drop them.
  await expect(win.getByText('Automatic messages are paused')).toBeVisible();
  await terminal.click();
  await win.keyboard.type('pwd');
  await win.keyboard.press('Enter');
  await expect(terminal).toContainText('(you typed) pwd');
  await win.getByRole('button', { name: 'Hand back' }).click();
});

test('navigation away from the app and window.open are blocked', async () => {
  await win.evaluate(() => {
    window.open('https://example.com');
    window.location.href = 'https://example.com';
  });
  await win.waitForTimeout(300);
  expect(app.windows()).toHaveLength(1);
  expect(win.url()).toMatch(/^app:\/\/captain\//);
});
