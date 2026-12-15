import { chmodSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { ensureSpawnHelper, nodePtyDir } from '../src/domains/runs/spawnHelper.ts';

function fakePty(mode: number | null, where: 'prebuild' | 'build' = 'prebuild'): string {
  const dir = mkdtempSync(join(tmpdir(), 'pty-'));
  if (mode === null) return dir;
  const sub =
    where === 'prebuild' ? join(dir, 'prebuilds', 'darwin-arm64') : join(dir, 'build', 'Release');
  mkdirSync(sub, { recursive: true });
  const helper = join(sub, 'spawn-helper');
  writeFileSync(helper, '');
  chmodSync(helper, mode);
  return dir;
}

describe('ensureSpawnHelper', () => {
  it('restores the exec bit a mirror or ignore-scripts install left off', () => {
    const dir = fakePty(0o644);
    const r = ensureSpawnHelper(dir, 'darwin', 'arm64');
    expect(r.state).toBe('fixed');
    expect(statSync(join(dir, 'prebuilds', 'darwin-arm64', 'spawn-helper')).mode & 0o777).toBe(
      0o755,
    );
  });

  it('leaves an executable helper alone', () => {
    expect(ensureSpawnHelper(fakePty(0o755), 'darwin', 'arm64').state).toBe('ok');
  });

  it('falls back to a locally built helper', () => {
    expect(ensureSpawnHelper(fakePty(0o600, 'build'), 'darwin', 'arm64').state).toBe('fixed');
  });

  it('reports where it looked when there is no helper', () => {
    const r = ensureSpawnHelper(fakePty(null), 'darwin', 'x64');
    expect(r.state).toBe('missing');
    if (r.state === 'missing') expect(r.tried[0]).toContain('darwin-x64');
  });

  it('does nothing off macOS', () => {
    expect(ensureSpawnHelper(fakePty(0o644), 'linux', 'x64').state).toBe('not_needed');
  });

  it('finds the installed node-pty', () => {
    expect(nodePtyDir()).toMatch(/node-pty$/);
  });
});
