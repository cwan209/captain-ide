import { describe, expect, test } from 'vitest';
import { LEADER_POLICY, withRoleRules, workerGitPolicy } from '../src/domains/runs/policy.ts';

describe('worker git policy (Luke 12/16: commit and push need no approval)', () => {
  test('commits and pushes of its own branch only; skipping hooks is refused', () => {
    const p = workerGitPolicy('captain/t_1');
    expect(p.allowRules).toEqual(
      expect.arrayContaining([
        'Bash(git add *)',
        'Bash(git commit *)',
        'Bash(git push origin captain/t_1)',
        'Bash(git push -u origin captain/t_1)',
      ]),
    );
    // No wildcard push: another branch, --force and --delete all still ask.
    expect(p.allowRules?.filter((r) => r.startsWith('Bash(git push') && r.includes('*'))).toEqual(
      [],
    );
    expect(p.denyRules).toEqual(
      expect.arrayContaining(['Bash(git commit *--no-verify*)', 'Bash(git push *--no-verify*)']),
    );
  });

  test('only workers get it, on top of the caller policy', () => {
    expect(withRoleRules('verifier', 'captain/t_1', { allowRules: ['Read'] })).toEqual({
      allowRules: ['Read'],
    });
    const w = withRoleRules('worker', 'captain/t_1', { allowRules: ['Read'], denyRules: ['X'] });
    expect(w.allowRules?.[0]).toBe('Read');
    expect(w.allowRules).toContain('Bash(git commit *)');
    expect(w.denyRules?.[0]).toBe('X');
    expect(withRoleRules('worker', null, undefined)).toEqual({});
  });

  test('a leader is locked: read tools only, no edits, and nothing it may be asked into', () => {
    const p = withRoleRules('leader', 'captain/t_1', {
      allowedTools: ['Bash', 'Edit', 'Write'],
      allowRules: ['Bash(*)'],
      permissionMode: 'acceptEdits',
    });
    expect(p.allowedTools).toEqual(['Bash', 'Read', 'Grep', 'Glob']);
    expect(p.allowRules).toEqual(LEADER_POLICY.allowRules);
    expect(p.permissionMode).toBe('dontAsk');
    // Being sandboxed approves nothing for a leader: only its allow list does.
    expect(p.sandboxAutoAllow).toBe(false);
    expect(p.sandboxEscape).toBe(false);
    expect(p.allowRules).not.toContain('Bash(git commit *)');
    expect(p.allowRules?.every((r) => !r.startsWith('Bash(git push'))).toBe(true);
  });
});
