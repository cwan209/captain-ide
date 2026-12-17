import type { RunPolicy } from '@captain/adapters';
import type { Role } from '@captain/protocol';

/**
 * Bash an agent may never run, whatever else it is allowed (Luke 12/16: allow by default inside the
 * sandbox, deny only what is dangerous). The sandbox is the real boundary for files and network;
 * this list covers what the sandbox does not: rewriting or deleting shared history, merging,
 * skipping hooks, the keychain (Seatbelt leaves it open, §22.8), and taking the daemon down.
 * Claude Code checks each part of a compound command, so `curl … | sh` is stopped at `sh`.
 */
export const DANGEROUS_BASH: readonly string[] = [
  'Bash(*--no-verify*)',
  'Bash(git commit -n *)',
  'Bash(git commit * -n *)',
  'Bash(git commit * -n)',
  'Bash(git push *--force*)',
  'Bash(git push -f*)',
  'Bash(git push * -f*)',
  'Bash(git push *+*)',
  'Bash(git push *--delete*)',
  'Bash(git push * -d *)',
  'Bash(git push *--mirror*)',
  'Bash(git push *--all*)',
  // Any refspec (`:branch` deletes it, `HEAD:main` writes main). Not `*:*`: Claude Code reads a
  // trailing `:*` as its old prefix form and the rule never matched (#147). `**` is two wildcards.
  'Bash(git push *:**)',
  'Bash(git push * main)',
  'Bash(git push * master)',
  'Bash(gh pr merge*)',
  'Bash(gh repo delete*)',
  'Bash(gh repo edit*)',
  'Bash(gh release delete*)',
  'Bash(gh secret *)',
  'Bash(gh auth *)',
  'Bash(gh api *DELETE*)',
  'Bash(sudo *)',
  'Bash(su *)',
  'Bash(sh)',
  'Bash(bash)',
  'Bash(zsh)',
  'Bash(sh -s*)',
  'Bash(bash -s*)',
  'Bash(rm -rf /)',
  'Bash(rm -rf /*)',
  'Bash(rm -rf ~*)',
  'Bash(rm -rf $HOME*)',
  'Bash(security *)',
  'Bash(launchctl *)',
  'Bash(crontab *)',
  'Bash(osascript *)',
  'Bash(capi daemon *)',
  'Bash(capi uninstall*)',
  'Bash(capi self-update*)',
];

/**
 * Every agent role but Captain: Bash runs without asking, except DANGEROUS_BASH. A broad `Bash`
 * allow rule would also approve a retry outside the sandbox; for a worker, Captain's PreToolUse
 * hook turns such a retry into a question in Needs you (Luke 12/16: "don't just fail, ask me").
 * Leaders and verifiers never leave their sandbox: nothing they do should wait on a person.
 */
const OPEN_BASH = {
  allowRules: ['Bash', 'Read', 'Grep', 'Glob'],
  denyRules: DANGEROUS_BASH,
} as const satisfies RunPolicy;

/**
 * Git that changes refs, the index or files. A leader's sandbox already closes its worktree and git
 * directory; these are refused as well, so a gap in the sandbox (Mac mini 12/16: Claude opened the
 * git directory on its own) still leaves a leader unable to commit.
 */
export const GIT_WRITES: readonly string[] = [
  'add',
  'am',
  'apply',
  'branch',
  'checkout',
  'cherry-pick',
  'clean',
  'commit',
  'merge',
  'mv',
  'pull',
  'push',
  'rebase',
  'reset',
  'restore',
  'revert',
  'rm',
  'stash',
  'switch',
  'tag',
  'update-ref',
  'worktree',
].map((c) => `Bash(git ${c}*)`);

/**
 * A leader plans, answers and checks; it never writes code (Luke 12/16: "lock it"). It has no
 * Edit or Write tool, and its sandbox makes its worktree and git directory read-only, so even an
 * open Bash cannot change code. dontAsk: nothing it runs ever waits for a person.
 */
export const LEADER_POLICY = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  allowRules: OPEN_BASH.allowRules,
  denyRules: [...OPEN_BASH.denyRules, ...GIT_WRITES],
  permissionMode: 'dontAsk',
  sandboxEscape: false,
  readOnlyCwd: true,
} as const satisfies RunPolicy;

/**
 * A worker's worktree and branch are the task's: the daemon merges and attaches by that branch.
 * Luke's global CLAUDE.md (read by agents, Luke 12/17) says to start a worktree for any change, and
 * a worker that followed it committed on a branch of its own, out of the task's sight (Mac mini,
 * PR 120 round 2). So a worker or verifier may not make worktrees or move to another branch.
 */
export const STAY_ON_TASK_BRANCH: readonly string[] = [
  'Bash(git worktree *)',
  'Bash(git switch *)',
  'Bash(git checkout -b*)',
  'Bash(git checkout -B*)',
  'Bash(git checkout --orphan*)',
];

/**
 * The role's own rules merged with the run's: a caller's policy adds to a worker's or verifier's,
 * never drops the deny list. A leader's lock wins over whatever the caller passed.
 */
export function withRoleRules(role: Role, policy: RunPolicy | undefined): RunPolicy {
  const base = policy ?? {};
  if (role === 'leader') {
    return {
      ...base,
      allowedTools: LEADER_POLICY.allowedTools,
      allowRules: LEADER_POLICY.allowRules,
      denyRules: [...LEADER_POLICY.denyRules, ...(base.denyRules ?? [])],
      permissionMode: LEADER_POLICY.permissionMode,
      sandboxEscape: LEADER_POLICY.sandboxEscape,
      readOnlyCwd: LEADER_POLICY.readOnlyCwd,
    };
  }
  if (role !== 'worker' && role !== 'verifier') return base;
  return {
    ...base,
    allowRules: [...OPEN_BASH.allowRules, ...(base.allowRules ?? [])],
    denyRules: [...OPEN_BASH.denyRules, ...STAY_ON_TASK_BRANCH, ...(base.denyRules ?? [])],
    sandboxEscape: role === 'worker',
    // Tests that start a local server (node --test, a dev server) run inside the sandbox; a
    // verifier could otherwise only read code (M4 acceptance, 12/17).
    localBinding: true,
  };
}
