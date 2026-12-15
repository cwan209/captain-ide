import type { Core } from '@captain/core';
import type { Logger } from '../../log.ts';
import { Worktrees, type WorktreeDeps } from './worktrees.ts';

export { runGh, type GhOptions, type GhResult } from './gh.ts';
export { Worktrees, branchOf, type EnsuredWorktree, type SubtreeWorktrees } from './worktrees.ts';

export interface GitDomainOptions {
  core: Core;
  workspace: string;
  worktreesDir: string;
  log: Logger;
  gitEnv?: WorktreeDeps['gitEnv'];
  onWorktreeRemoved?: (path: string) => Promise<void>;
}

/** The git domain (§4.4): a leaf. Other domains get what they need injected at startup. */
export interface GitDomain {
  worktrees: Worktrees;
}

export function createGitDomain(opts: GitDomainOptions): GitDomain {
  return {
    worktrees: new Worktrees({
      core: opts.core,
      workspace: opts.workspace,
      worktreesDir: opts.worktreesDir,
      log: opts.log.child({ domain: 'git' }),
      ...(opts.gitEnv === undefined ? {} : { gitEnv: opts.gitEnv }),
      ...(opts.onWorktreeRemoved === undefined ? {} : { onRemoved: opts.onWorktreeRemoved }),
    }),
  };
}
