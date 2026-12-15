import { expect, test } from 'vitest';
import {
  DaemonStarter,
  kickstartDaemon,
  kickstartHint,
  launchdLabel,
  type Launchctl,
} from '../src/main/kickstart.ts';

function fakeLaunchctl(answers: Record<string, boolean>) {
  const calls: string[][] = [];
  const run: Launchctl = (args) => {
    calls.push([...args]);
    return Promise.resolve({ ok: answers[args[0] ?? ''] ?? false, out: 'Could not find service' });
  };
  return { run, calls };
}

const base = {
  home: '/Users/me/.captain',
  platform: 'darwin' as const,
  uid: 501,
  launchAgentsDir: '/LA',
};

test('labels match the CLI: the real home and the dev home side by side', () => {
  expect(launchdLabel('/Users/me/.captain')).toBe('dev.captain.daemon');
  expect(launchdLabel('/Users/me/.captain-dev')).toBe('dev.captain.daemon.captain-dev');
});

test('a loaded LaunchAgent is kickstarted', async () => {
  const l = fakeLaunchctl({ kickstart: true });
  const r = await kickstartDaemon({ ...base, launchctl: l.run, exists: () => true });
  expect(r).toEqual({ kind: 'started' });
  expect(l.calls).toEqual([['kickstart', 'gui/501/dev.captain.daemon']]);
});

test('an installed but unloaded LaunchAgent is bootstrapped', async () => {
  const l = fakeLaunchctl({ bootstrap: true });
  const r = await kickstartDaemon({ ...base, launchctl: l.run, exists: () => true });
  expect(r.kind).toBe('started');
  expect(l.calls[1]).toEqual(['bootstrap', 'gui/501', '/LA/dev.captain.daemon.plist']);
});

test('without a LaunchAgent nothing runs and the hint names the install command', async () => {
  const l = fakeLaunchctl({});
  const r = await kickstartDaemon({ ...base, launchctl: l.run, exists: () => false });
  expect(r.kind).toBe('not_installed');
  expect(l.calls).toEqual([]);
  expect(kickstartHint(r, base.home)).toContain('capi daemon install');
});

test('a failure points at the log', async () => {
  const r = await kickstartDaemon({
    ...base,
    launchctl: fakeLaunchctl({}).run,
    exists: () => true,
  });
  expect(r.kind).toBe('failed');
  expect(kickstartHint(r, base.home)).toContain('/Users/me/.captain/logs/captaind.err.log');
});

test('off macOS there is no launchd to ask', async () => {
  const r = await kickstartDaemon({ ...base, platform: 'linux' });
  expect(r).toEqual({ kind: 'unsupported' });
  expect(kickstartHint(r, base.home)).toBeNull();
});

test('the starter asks at most once per interval', async () => {
  let t = 0;
  let starts = 0;
  const s = new DaemonStarter(
    () => {
      starts += 1;
      return Promise.resolve({ kind: 'started' });
    },
    30_000,
    () => t,
  );
  expect(await s.maybeStart()).toEqual({ kind: 'started' });
  expect(await s.maybeStart()).toBeNull();
  t = 30_000;
  await s.maybeStart();
  expect(starts).toBe(2);
});
