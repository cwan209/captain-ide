import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { Readable } from 'node:stream';
import { newId } from '@captain/protocol';
import { afterEach, describe, expect, test, vi } from 'vitest';
import { buildPlist, labelFor, plistExtraEnv, repoDaemonEntry } from '../src/local/daemon.ts';
import { runHook } from '../src/local/hook.ts';

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('capi hook', () => {
  test('daemon unreachable: spools the signal, prints nothing, exits 0', async () => {
    const home = mkdtempSync('/tmp/cpt-hook-');
    const runId = newId('run');
    vi.stubEnv('CAPTAIN_HOME', home);
    vi.stubEnv('CAPTAIN_RUN_ID', runId);
    vi.stubEnv('CAPTAIN_RUN_TOKEN', 'token-token-token-token');
    vi.stubEnv('CAPTAIN_SOCK', join(home, 'nobody.sock'));
    const printed: string[] = [];
    const t0 = Date.now();
    const code = await runHook(['Stop'], {
      stdin: Readable.from([JSON.stringify({ last_assistant_message: 'done' })]),
      stdout: (s) => printed.push(s),
    });
    expect(code).toBe(0);
    expect(printed).toEqual([]);
    expect(Date.now() - t0).toBeLessThan(1500);
    const lines = readFileSync(join(home, 'spool', `${runId}.jsonl`), 'utf8')
      .trim()
      .split('\n');
    expect(lines).toHaveLength(1);
    expect(JSON.parse(lines[0] ?? '')).toMatchObject({
      runId,
      event: 'Stop',
      payload: { last_assistant_message: 'done' },
    });
    rmSync(home, { recursive: true });
  });

  test('outside a run (no CAPTAIN_RUN_ID): does nothing, exits 0', async () => {
    vi.stubEnv('CAPTAIN_RUN_ID', '');
    vi.stubEnv('CAPTAIN_RUN_TOKEN', '');
    expect(await runHook(['Stop'], { stdin: Readable.from(['{}']), stdout: () => undefined })).toBe(
      0,
    );
  });
});

describe('capi daemon', () => {
  test('plist: restart on crash only, throttled, interactive, escaped', () => {
    const xml = buildPlist({
      label: 'dev.captain.daemon',
      nodePath: '/Users/me/.captain/runtime/node-v22/bin/node',
      entry: '/Users/me/.captain/daemon/current/main.ts',
      home: '/Users/me/.captain',
      logsDir: '/Users/me/.captain/logs',
      path: '/opt/homebrew/bin:/usr/bin:/bin',
      extraEnv: { X: 'a&b<c>' },
    });
    expect(xml).toContain('<key>SuccessfulExit</key>\n      <false/>');
    expect(xml).toContain('<key>ThrottleInterval</key>\n    <integer>5</integer>');
    expect(xml).toContain('<string>Interactive</string>');
    expect(xml).toContain('<string>a&amp;b&lt;c&gt;</string>');
    expect(xml).toContain('<string>/Users/me/.captain/logs/captaind.err.log</string>');
  });

  test('daemon entry is found from the source tree and from the bundled capi CLI in dist/', () => {
    const daemonMain = resolve(import.meta.dirname, '../../daemon/src/main.ts');
    expect(repoDaemonEntry(resolve(import.meta.dirname, '../src/local'))).toBe(daemonMain);
    expect(repoDaemonEntry(resolve(import.meta.dirname, '../dist'))).toBe(daemonMain);
  });

  test('plist env from the installer: build hash, capi, workspace, daemon settings; no secrets', () => {
    expect(
      plistExtraEnv({
        CAPTAIN_BUILD_HASH: 'abc123',
        CAPTAIN_CAP_PATH: '/h/.captain/daemon/current/bin/capi',
        CAPTAIN_WORKSPACE: '/h/repo',
        CAPTAIN_WEB_PORT: '4891',
        CAPTAIN_CAPTAIN_MODEL: 'sonnet',
        CAPTAIN_GITHUB_WATCH: '0',
        CAPTAIN_RUN_TOKEN: 'never-in-a-plist',
        CAPTAIN_TEST: '1',
      }),
    ).toEqual({
      CAPTAIN_BUILD_HASH: 'abc123',
      CAPTAIN_CAP_PATH: '/h/.captain/daemon/current/bin/capi',
      CAPTAIN_WORKSPACE: '/h/repo',
      CAPTAIN_WEB_PORT: '4891',
      CAPTAIN_CAPTAIN_MODEL: 'sonnet',
      CAPTAIN_GITHUB_WATCH: '0',
    });
    expect(plistExtraEnv({ CAPTAIN_BUILD_HASH: 'dev', CAPTAIN_WORKSPACE: '' })).toEqual({});
  });

  test('dev home gets its own label', () => {
    expect(labelFor('/Users/me/.captain')).toBe('dev.captain.daemon');
    expect(labelFor('/Users/me/.captain-dev')).toBe('dev.captain.daemon.captain-dev');
  });
});
