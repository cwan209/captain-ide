import { homedir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, test } from 'vitest';
import { captainHome, socketPath } from '../src/env.ts';
import { daemonPaths } from '../src/local/daemon.ts';

describe('which daemon the capi CLI talks to', () => {
  test('CAPTAIN_DEV=1 means ~/.captain-dev, as for the daemon; CAPTAIN_HOME wins over both', () => {
    expect(captainHome({})).toBe(join(homedir(), '.captain'));
    expect(captainHome({ CAPTAIN_DEV: '1' })).toBe(join(homedir(), '.captain-dev'));
    expect(socketPath({ CAPTAIN_DEV: '1' })).toBe(join(homedir(), '.captain-dev', 'captaind.sock'));
    expect(captainHome({ CAPTAIN_DEV: '1', CAPTAIN_HOME: '/x' })).toBe('/x');
    expect(daemonPaths({ CAPTAIN_DEV: '1' }).socketPath).toBe(socketPath({ CAPTAIN_DEV: '1' }));
  });
});
