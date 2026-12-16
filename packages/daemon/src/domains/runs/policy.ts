import type { RunPolicy } from '@captain/adapters';
import type { Role } from '@captain/protocol';

/**
 * Git a worker may run without asking (Luke 12/16: commits and pushes need no approval). Only in
 * the forms that stay on its own branch `captain/<task>`, which is checked out in its worktree:
 * staging, committing, and pushing that one branch to origin. Anything else (another branch, a
 * force push, deleting a remote branch, `git -c …`) still asks, and skipping hooks is refused
 * (§10.3: CI would catch it, but a skipped hook is never the agent's call).
 */
export function workerGitPolicy(branch: string): Pick<RunPolicy, 'allowRules' | 'denyRules'> {
  return {
    allowRules: [
      'Bash(git add *)',
      'Bash(git commit *)',
      `Bash(git push origin ${branch})`,
      `Bash(git push -u origin ${branch})`,
      `Bash(git push --set-upstream origin ${branch})`,
    ],
    denyRules: [
      'Bash(git commit *--no-verify*)',
      'Bash(git commit -n *)',
      'Bash(git commit * -n *)',
      'Bash(git commit * -n)',
      'Bash(git push *--no-verify*)',
    ],
  };
}

/**
 * A leader plans, answers and checks; it never writes code (Luke 12/16: "lock it"). Only read tools
 * exist, Bash runs only for `capi`, read-only git and reading or opening PRs, being sandboxed
 * approves nothing by itself, and dontAsk refuses everything else instead of asking, so no
 * approval can turn it into a worker.
 */
export const LEADER_POLICY = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  allowRules: [
    'Read',
    'Grep',
    'Glob',
    'Bash(capi *)',
    'Bash(git status *)',
    'Bash(git log *)',
    'Bash(git diff *)',
    'Bash(git show *)',
    'Bash(ls *)',
    'Bash(gh pr view *)',
    'Bash(gh pr list *)',
    'Bash(gh pr diff *)',
    'Bash(gh pr checks *)',
    'Bash(gh pr create *)',
  ],
  permissionMode: 'dontAsk',
  // Without these, any command that runs in the sandbox is approved for being sandboxed, so the
  // allow list above locked nothing (Mac mini 12/16: `capi … | python3 -c …` ran).
  sandboxAutoAllow: false,
  sandboxEscape: false,
} as const satisfies RunPolicy;

/**
 * The role's own rules merged under the run's: a caller's policy adds to a worker's, never drops
 * them. A leader's lock wins over whatever the caller passed.
 */
export function withRoleRules(
  role: Role,
  branch: string | null,
  policy: RunPolicy | undefined,
): RunPolicy {
  const base = policy ?? {};
  if (role === 'leader') {
    return {
      ...base,
      allowedTools: LEADER_POLICY.allowedTools,
      allowRules: LEADER_POLICY.allowRules,
      permissionMode: LEADER_POLICY.permissionMode,
      sandboxAutoAllow: LEADER_POLICY.sandboxAutoAllow,
      sandboxEscape: LEADER_POLICY.sandboxEscape,
    };
  }
  if (role !== 'worker' || branch === null) return base;
  const git = workerGitPolicy(branch);
  return {
    ...base,
    allowRules: [...(base.allowRules ?? []), ...(git.allowRules ?? [])],
    denyRules: [...(base.denyRules ?? []), ...(git.denyRules ?? [])],
  };
}
