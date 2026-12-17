import type { Core } from '@captain/core';
import type { Logger } from '../../log.ts';
import { Worktrees, type IntegrationMode, type WorktreeDeps } from './worktrees.ts';

export { git, gitOk, type GitOptions } from './git.ts';
export { runGh, type GhOptions, type GhResult } from './gh.ts';
export {
  Worktrees,
  branchOf,
  branchTarget,
  type EnsuredWorktree,
  type IntegrationMode,
  type MergeProblem,
  type SubtreeWorktrees,
} from './worktrees.ts';
export { Integration } from './integration.ts';
export { ShipTrees, type ShipMode } from './ship.ts';
export { git } from './git.ts';

export interface GitDomainOptions {
  core: Core;
  workspace: string;
  worktreesDir: string;
  log: Logger;
  gitEnv?: WorktreeDeps['gitEnv'];
  onWorktreeRemoved?: (path: string) => Promise<void>;
  integration?: () => IntegrationMode;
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
      ...(opts.integration === undefined ? {} : { integration: opts.integration }),
    }),
  };
}
