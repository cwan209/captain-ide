import { z } from 'zod';
import { ActorSchema } from '../common.ts';
import { ActorKindSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const IdentitySchema = z.object({
  actor: ActorSchema,
  kind: ActorKindSchema,
  runId: RunIdSchema.nullable(),
  taskId: TaskIdSchema.nullable(),
  /** Root of the subtree a leader may change. */
  scopeRootId: TaskIdSchema.nullable(),
  /** Method names this caller may call (scope still applies per resource). */
  allowedMethods: z.array(z.string()),
  limits: z.object({
    spawnsPerMinute: z.int().nonnegative(),
    maxTreeDepth: z.int().positive(),
    maxChildrenPerAgent: z.int().nonnegative(),
  }),
});
export type Identity = z.infer<typeof IdentitySchema>;

/**
 * `starting`: only system.status and run.signal are served while hooks are replayed and runs
 * reconciled (§7.2). `safe_mode`: crash loop, nothing is resumed or scheduled (§7.5).
 */
export const DaemonPhaseSchema = z.enum(['starting', 'ready', 'draining', 'safe_mode']);
export type DaemonPhase = z.infer<typeof DaemonPhaseSchema>;

export const DaemonStatusSchema = z.object({
  protocol: z.string(),
  buildHash: z.string(),
  daemonEpoch: z.int().nonnegative(),
  phase: DaemonPhaseSchema,
  pid: z.int().positive(),
  startedAt: z.iso.datetime({ offset: false }),
  liveRuns: z.int().nonnegative(),
  /** 1.28.0: the model a run gets when neither its task nor the request names one. */
  defaultModel: z.string().optional(),
});
export type DaemonStatus = z.infer<typeof DaemonStatusSchema>;

export const systemMethods = defineMethods('system', {
  whoami: method({
    summary:
      'Who am I: actor, role, task, permissions and limits. An agent should call this first.',
    params: z.object({}),
    result: IdentitySchema,
    mutates: false,
    perm: READ_ANY,
    cli: { path: ['whoami'], examples: ['capi whoami --json'] },
  }),

  status: method({
    summary: 'Daemon status: build, epoch, startup phase and live runs. Served during startup too.',
    params: z.object({}),
    result: DaemonStatusSchema,
    mutates: false,
    perm: READ_ANY,
    cli: { path: ['status'], examples: ['capi status --json'] },
  }),

  clockAdvance: method({
    summary:
      'Test builds only (CAPTAIN_TEST=1): move the daemon clock forward, then run its timers (reaper).',
    params: z.object({
      by: z.string().regex(/^\d+(\.\d+)?(ms|s|m|h)$/, 'a duration such as 90s, 5m or 1h'),
    }),
    result: z.object({ now: z.iso.datetime({ offset: false }) }),
    mutates: false,
    perm: { user: 'any' },
    cli: { hidden: true, examples: ['capi system clockAdvance --by 20m'] },
  }),

  repos: method({
    summary:
      'The workspace and the repositories in it (§15.1): what a top-level task can pick with --repo, or --no-repo for work without one.',
    params: z.object({}),
    result: z.object({
      workspace: z.string(),
      /** The workspace is itself a repository: a task without repo or noRepo works in it. */
      workspaceIsRepo: z.boolean(),
      /** Directory names under the workspace that hold a repository (bare ones too), sorted. */
      repos: z.array(z.string()),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { path: ['repos'], examples: ['capi repos --json'] },
  }),

  orphans: method({
    summary:
      'Files no task or run accounts for: run directories and worktrees (§5.9). Listed, never removed on their own.',
    params: z.object({}),
    result: z.object({ runDirs: z.array(z.string()), worktrees: z.array(z.string()) }),
    mutates: false,
    perm: READ_ANY,
    cli: { path: ['orphans', 'list'], examples: ['capi orphans list --json'] },
  }),

  removeOrphans: method({
    summary:
      'Remove orphans the person confirmed. Each path is checked again; anything no longer an orphan is skipped.',
    params: z.object({ paths: z.array(z.string()).min(1) }),
    result: z.object({ removed: z.array(z.string()), skipped: z.array(z.string()) }),
    mutates: true,
    destructive: true,
    perm: { user: 'any' },
    cli: {
      path: ['orphans', 'remove'],
      examples: [
        `capi orphans remove --params '{"paths":["/Users/me/.captain/runs/r_1234"]}' --yes`,
      ],
    },
  }),
});
