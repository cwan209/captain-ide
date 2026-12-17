import { accessSync, constants, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { buildSettings } from '@captain/adapters';
import { newId } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { capPathFrom, keyframeEveryMsFrom, loadConfig } from '../src/config.ts';
import { removalTarget } from '../src/domains/runs/cleanup.ts';
import { stateAfter } from '../src/domains/runs/reduce.ts';
import { replaySpool } from '../src/domains/runs/spool.ts';
import { quietLog } from './helpers.ts';

describe('keyframe interval', () => {
  test('environment wins, then config.json, then 5 minutes', () => {
    expect(loadConfig({}).terminal.keyframeEveryMs).toBeNull();
    expect(loadConfig({ CAPTAIN_KEYFRAME_EVERY_MIN: 'off' }).terminal.keyframeEveryMs).toBe(0);
    expect(loadConfig({ CAPTAIN_KEYFRAME_EVERY_MIN: '0.5' }).terminal.keyframeEveryMs).toBe(30_000);
    expect(keyframeEveryMsFrom(30_000, 2)).toBe(30_000);
    expect(keyframeEveryMsFrom(null, 2)).toBe(120_000);
    expect(keyframeEveryMsFrom(null, 0)).toBe(0);
    expect(keyframeEveryMsFrom(null, undefined)).toBe(300_000);
  });
});

describe('loadConfig', () => {
  test('a permission waits hours in Captain, and Captain gives up before the hook does', () => {
    // Claude's dialog is up the whole time, so a short wait only made y fail ("no longer waiting").
    const hookS = buildSettings('/x').hooks['PermissionRequest']?.[0]?.hooks[0]?.timeout ?? 0;
    const waitMs = loadConfig({}).approvalWaitMs;
    expect(waitMs).toBeGreaterThanOrEqual(8 * 3_600_000);
    expect(waitMs).toBeLessThan(hookS * 1000);
    expect(loadConfig({ CAPTAIN_APPROVAL_WAIT_S: '1' }).approvalWaitMs).toBe(1000);
  });

  test('a LaunchAgent from before the cap → capi rename still finds the CLI', () => {
    const has =
      (...paths: string[]) =>
      (p: string) =>
        paths.includes(p);
    expect(capPathFrom('/i/bin/cap', '/repo', has('/i/bin/capi'))).toBe('/i/bin/capi');
    // Somebody's own `cap` that exists is left alone, and so is a path with no capi beside it.
    expect(capPathFrom('/i/bin/cap', '/repo', has('/i/bin/cap', '/i/bin/capi'))).toBe('/i/bin/cap');
    expect(capPathFrom('/i/bin/cap', '/repo', has())).toBe('/i/bin/cap');
    expect(capPathFrom(undefined, '/repo')).toBe('/repo');
  });

  test('the default capi CLI path exists and is executable, so agents run from a checkout find it', () => {
    const { capPath } = loadConfig({ CAPTAIN_HOME: '/tmp/cpt-config' });
    expect(capPath).toMatch(/packages\/cli\/bin\/capi$/);
    expect(() => {
      accessSync(capPath, constants.X_OK);
    }).not.toThrow();
  });

  test('the agent sandbox is on by default, off only with CAPTAIN_SANDBOX=0; extra hosts appended', () => {
    const on = loadConfig({ CAPTAIN_HOME: '/tmp/cpt-config', HOME: '/Users/me' });
    expect(on.sandbox?.userHome).toBe('/Users/me');
    expect(on.sandbox?.allowedDomains).toContain('github.com');
    const more = loadConfig({ CAPTAIN_HOME: '/tmp/c', CAPTAIN_SANDBOX_DOMAINS: ' a.dev, ,b.io' });
    expect(more.sandbox?.allowedDomains.slice(-2)).toEqual(['a.dev', 'b.io']);
    expect(loadConfig({ CAPTAIN_HOME: '/tmp/c', CAPTAIN_SANDBOX: '0' }).sandbox).toBeUndefined();
  });
});

describe('githubWatch (#182)', () => {
  test("only the default home watches the gh login's PRs unless asked", () => {
    const real = join(homedir(), '.captain');
    expect(loadConfig({}).githubWatch).toBe(true);
    expect(loadConfig({ CAPTAIN_HOME: real }).githubWatch).toBe(true);
    expect(loadConfig({ CAPTAIN_HOME: '/tmp/cpt-accept/home' }).githubWatch).toBe(false);
    expect(
      loadConfig({ CAPTAIN_HOME: '/tmp/cpt-accept/home', CAPTAIN_GITHUB_WATCH: '1' }).githubWatch,
    ).toBe(true);
    expect(loadConfig({ CAPTAIN_GITHUB_WATCH: '0' }).githubWatch).toBe(false);
    expect(loadConfig({ CAPTAIN_TEST: '1', CAPTAIN_GITHUB_WATCH: '1' }).githubWatch).toBe(false);
  });
});

describe('stateAfter', () => {
  test('hooks drive §6.1; illegal or no-op moves give null', () => {
    expect(
      stateAfter('starting', { t: 'session_started', sessionRef: 's', source: 'startup' }),
    ).toBeNull();
    expect(stateAfter('starting', { t: 'user_input', text: 'brief', midTurn: false })).toBe(
      'working',
    );
    expect(stateAfter('idle', { t: 'user_input', text: 'x', midTurn: false })).toBe('working');
    expect(
      stateAfter('working', { t: 'needs_approval', requestId: 'r', tool: 'Bash', detail: '' }),
    ).toBe('waiting_permission');
    expect(stateAfter('waiting_permission', { t: 'tool_call', name: 'Bash', summary: '' })).toBe(
      'working',
    );
    expect(stateAfter('working', { t: 'turn_ended', backgroundWork: true })).toBe('idle');
    expect(stateAfter('starting', { t: 'blocked', kind: 'workspace_trust' })).toBe('stuck');
    expect(stateAfter('stuck', { t: 'turn_ended', backgroundWork: false })).toBe('idle');
    // A late hook after the run ended changes nothing.
    expect(stateAfter('exited', { t: 'turn_ended', backgroundWork: false })).toBeNull();
    expect(stateAfter('idle', { t: 'usage', source: 'statusline', estimate: true })).toBeNull();
    expect(stateAfter('idle', { t: 'turn_ended', backgroundWork: false })).toBeNull();
  });
});

describe('replaySpool', () => {
  test('replays in time order across files, skips torn lines, deletes files', async () => {
    const dir = mkdtempSync('/tmp/cpt-spool-');
    const a = newId('run');
    const b = newId('run');
    const line = (runId: string, event: string, at: string) =>
      JSON.stringify({ runId, event, payload: {}, at });
    writeFileSync(
      join(dir, `${a}.jsonl`),
      `${line(a, 'Stop', '2026-12-14T10:00:03.000Z')}\n${line(a, 'SessionStart', '2026-12-14T10:00:01.000Z')}\n{"torn`,
    );
    writeFileSync(
      join(dir, `${b}.jsonl`),
      `${line(b, 'UserPromptSubmit', '2026-12-14T10:00:02.000Z')}\n`,
    );
    const seen: string[] = [];
    const n = await replaySpool(
      dir,
      (runId, event) => seen.push(`${runId === a ? 'a' : 'b'}:${event}`),
      quietLog,
    );
    expect(n).toBe(3);
    expect(seen).toEqual(['a:SessionStart', 'b:UserPromptSubmit', 'a:Stop']);
    expect(readdirSync(dir)).toEqual([]);
    rmSync(dir, { recursive: true });
  });
});

describe('removalTarget', () => {
  test('a log in its own run directory takes the directory; anything else only the file', () => {
    expect(removalTarget('/h/runs/r_1/output.log', '/h/runs')).toEqual({
      path: '/h/runs/r_1',
      dir: true,
    });
    expect(removalTarget('/h/runs/output.log', '/h/runs')).toEqual({
      path: '/h/runs/output.log',
      dir: false,
      keyframes: '/h/runs/output.kf',
    });
    expect(removalTarget('/h/runs/a/b/output.log', '/h/runs')).toEqual({
      path: '/h/runs/a/b/output.log',
      dir: false,
      keyframes: '/h/runs/a/b/output.kf',
    });
    expect(removalTarget('/etc/output.log', '/h/runs')).toEqual({
      path: '/etc/output.log',
      dir: false,
    });
    expect(removalTarget('output.log', '/h/runs')).toEqual({ path: 'output.log', dir: false });
  });
});
