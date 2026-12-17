import { describe, expect, test } from 'vitest';
import { DANGEROUS_BASH, LEADER_POLICY, withRoleRules } from '../src/domains/runs/policy.ts';

describe('agent Bash: open inside the sandbox, dangerous commands denied (Luke 12/16)', () => {
  test('workers and verifiers run any Bash, keep the caller rules', () => {
    for (const role of ['worker', 'verifier'] as const) {
      const p = withRoleRules(role, { allowRules: ['mcp__x'], denyRules: ['X'] });
      expect(p.allowRules).toContain('Bash');
      expect(p.allowRules).toContain('mcp__x');
      expect(p.denyRules).toEqual(expect.arrayContaining([...DANGEROUS_BASH, 'X']));
      // A worker's retry outside the sandbox asks (PreToolUse hook); a verifier never leaves it.
      expect(p.sandboxEscape).toBe(role === 'worker');
    }
  });

  test('the deny list covers shared history, hooks, merges, the keychain and the daemon', () => {
    expect(DANGEROUS_BASH).toEqual(
      expect.arrayContaining([
        'Bash(*--no-verify*)',
        'Bash(git push *--force*)',
        'Bash(git push *--delete*)',
        'Bash(git push * main)',
        'Bash(gh pr merge*)',
        'Bash(sudo *)',
        'Bash(sh)',
        'Bash(security *)',
        'Bash(capi daemon *)',
      ]),
    );
  });

  test('refspec pushes are refused, and no rule uses the old trailing `:*` form (#147)', () => {
    // Claude Code's documented reading: `*` is any text; a trailing `:*` would be a prefix rule.
    expect(DANGEROUS_BASH.filter((r) => r.endsWith(':*)'))).toEqual([]);
    const hits = (cmd: string) =>
      DANGEROUS_BASH.some((r) => {
        const body = r.slice('Bash('.length, -1);
        const re = body.split('*').map((part) => part.replace(/[.+?^${}()|[\]\\]/g, '\\$&'));
        return new RegExp(`^${re.join('.*')}$`).test(cmd);
      });
    expect(hits('git push origin :feature')).toBe(true);
    expect(hits('git push origin HEAD:main')).toBe(true);
    expect(hits('git push origin HEAD:refs/heads/release')).toBe(true);
    expect(hits('git push origin captain/t_1')).toBe(false);
    expect(hits('git push -u origin captain/t_1')).toBe(false);
  });

  test('Captain keeps its own policy', () => {
    expect(withRoleRules('captain', { allowRules: ['Read'] })).toEqual({ allowRules: ['Read'] });
    // Their tests may start a local server; a leader never runs code (M4 acceptance, 12/17).
    expect(withRoleRules('worker', undefined).localBinding).toBe(true);
    expect(withRoleRules('verifier', undefined).localBinding).toBe(true);
    expect(withRoleRules('leader', undefined).localBinding).toBeUndefined();
  });

  test('a leader is locked: no edit tools, read-only worktree, nothing it may be asked into', () => {
    const p = withRoleRules('leader', {
      allowedTools: ['Bash', 'Edit', 'Write'],
      permissionMode: 'acceptEdits',
      sandboxEscape: true,
      denyRules: ['X'],
    });
    expect(p.allowedTools).toEqual(['Bash', 'Read', 'Grep', 'Glob']);
    expect(p.allowRules).toEqual(LEADER_POLICY.allowRules);
    expect(p.denyRules).toEqual(expect.arrayContaining([...DANGEROUS_BASH, 'X']));
    expect(p.permissionMode).toBe('dontAsk');
    expect(p.sandboxEscape).toBe(false);
    expect(p.readOnlyCwd).toBe(true);
    expect(p.denyRules).toEqual(
      expect.arrayContaining(['Bash(git commit*)', 'Bash(git checkout*)', 'Bash(git update-ref*)']),
    );
    // Workers keep committing.
    expect(withRoleRules('worker', undefined).denyRules).not.toContain('Bash(git commit*)');
  });
});
