import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { buildBytes, buildIn, makeRoom } from './kept-build.ts';

describe('the kept build', () => {
  let dir = '';
  let build = '';
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'kept-build-'));
    build = buildIn(dir);
    mkdirSync(build, { recursive: true });
    writeFileSync(join(build, 'lib'), Buffer.alloc(200_000));
    mkdirSync(join(dir, 'slots'));
  });
  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  const room = (free: number) => makeRoom(23e9, { checkout: dir, root: dir, free });

  it('goes only when room is short', () => {
    expect(buildBytes(dir)).toBeGreaterThanOrEqual(200_000);
    expect(room(23e9)).toBe(false);
    expect(existsSync(build)).toBe(true);
    expect(room(22e9)).toBe(true);
    expect(existsSync(build)).toBe(false);
    expect(buildBytes(dir)).toBe(0);
    expect(room(22e9)).toBe(false);
  });

  it('stays while a check uses it', () => {
    const lock = { pid: process.pid, id: 'abc123', kind: 'mac-check', startedAt: 'now' };
    writeFileSync(join(dir, 'slots', 'mac-check.lock'), JSON.stringify(lock));
    expect(room(1e9)).toBe(false);
    expect(existsSync(build)).toBe(true);
  });
});
