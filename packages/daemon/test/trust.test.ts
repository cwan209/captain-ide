import {
  lstatSync,
  rmSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import { describe, expect, test } from 'vitest';
import {
  claudeTrust,
  grantClaudeTrust,
  isCaptainOwned,
  revokeClaudeTrust,
} from '../src/domains/runs/trust.ts';
import { quietLog } from './helpers.ts';

function setup(config?: unknown) {
  const home = mkdtempSync('/tmp/cpt-home-');
  const backupDir = join(home, '.captain', 'backups');
  const wt = join(home, '.captain', 'worktrees', 'w1');
  mkdirSync(wt, { recursive: true });
  if (config !== undefined) {
    writeFileSync(join(home, '.claude.json'), JSON.stringify(config), { mode: 0o600 });
  }
  return { home, backupDir, wt, opts: { home, backupDir, log: quietLog } };
}
const read = (home: string): Record<string, unknown> =>
  JSON.parse(readFileSync(join(home, '.claude.json'), 'utf8')) as Record<string, unknown>;

describe('Claude workspace trust', () => {
  test('grant records the worktree, keeps every other key, and backs up first', async () => {
    const original = {
      numStartups: 7,
      oauthAccount: { emailAddress: 'x' },
      projects: { '/other': { hasTrustDialogAccepted: true, allowedTools: ['Bash'] } },
    };
    const { home, wt, opts, backupDir } = setup(original);
    expect(await claudeTrust(wt, home)).toBe('untrusted');

    const r = await grantClaudeTrust(wt, opts);
    expect(r).toMatchObject({ granted: true });
    expect(await claudeTrust(wt, home)).toBe('trusted');
    const after = read(home);
    expect(after['numStartups']).toBe(7);
    expect(after['oauthAccount']).toEqual({ emailAddress: 'x' });
    expect((after['projects'] as Record<string, unknown>)['/other']).toEqual(
      original.projects['/other'],
    );
    expect(lstatSync(join(home, '.claude.json')).mode & 0o777).toBe(0o600);
    const backups = readdirSync(backupDir);
    expect(backups).toHaveLength(1);
    expect(JSON.parse(readFileSync(join(backupDir, backups[0] ?? ''), 'utf8'))).toEqual(original);
    // No temp file left next to the config.
    expect(readdirSync(home).filter((n) => n.includes('.tmp'))).toEqual([]);

    // Already trusted: nothing written, no new backup.
    expect(await grantClaudeTrust(wt, opts)).toEqual({ granted: true, backup: null });
    expect(readdirSync(backupDir)).toHaveLength(1);
  });

  test('revoke drops only the removed worktree entry, even after the directory is gone', async () => {
    const { home, wt, opts } = setup({ projects: { '/other': { hasTrustDialogAccepted: true } } });
    await grantClaudeTrust(wt, opts);
    rmSync(wt, { recursive: true });
    expect(await revokeClaudeTrust(wt, opts)).toMatchObject({ granted: true });
    expect(read(home)['projects']).toEqual({ '/other': { hasTrustDialogAccepted: true } });
    // Nothing left to remove: no write.
    expect(await revokeClaudeTrust(wt, opts)).toEqual({ granted: true, backup: null });
  });

  test('refuses to create the file, write through a symlink, or rewrite non-JSON', async () => {
    const missing = setup();
    expect(await grantClaudeTrust(missing.wt, missing.opts)).toMatchObject({ granted: false });
    expect(readdirSync(missing.home)).not.toContain('.claude.json');

    const linked = setup();
    const real = join(linked.home, 'real.json');
    writeFileSync(real, '{}');
    symlinkSync(real, join(linked.home, '.claude.json'));
    expect(await grantClaudeTrust(linked.wt, linked.opts)).toMatchObject({ granted: false });
    expect(readFileSync(real, 'utf8')).toBe('{}');

    const garbled = setup();
    writeFileSync(join(garbled.home, '.claude.json'), '{not json');
    expect(await grantClaudeTrust(garbled.wt, garbled.opts)).toMatchObject({ granted: false });
    expect(readFileSync(join(garbled.home, '.claude.json'), 'utf8')).toBe('{not json');
  });

  test('a trusted directory above counts, as in Claude (#149); false does not', async () => {
    const { home, wt } = setup({});
    const root = join(home, '.captain', 'worktrees');
    writeFileSync(
      join(home, '.claude.json'),
      JSON.stringify({ projects: { [home]: { hasTrustDialogAccepted: false } } }),
    );
    expect(await claudeTrust(wt, home)).toBe('untrusted');
    writeFileSync(
      join(home, '.claude.json'),
      JSON.stringify({ projects: { [root]: { hasTrustDialogAccepted: true } } }),
    );
    expect(await claudeTrust(wt, home)).toBe('trusted');
    expect(await claudeTrust(join(home, 'elsewhere'), home)).toBe('untrusted');
  });

  test('only directories under Captain worktrees count as Captain-owned', () => {
    const root = '/Users/x/.captain/worktrees';
    expect(isCaptainOwned(`${root}/t_1/r_2`, root)).toBe(true);
    expect(isCaptainOwned(root, root)).toBe(false);
    expect(isCaptainOwned('/Users/x/repos/app', root)).toBe(false);
    expect(isCaptainOwned(`${root}/../../repos/app`, root)).toBe(false);
  });
});
