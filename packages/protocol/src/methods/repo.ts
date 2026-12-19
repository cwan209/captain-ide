import { z } from 'zod';
import { AskIdSchema } from '../ids.ts';
import { defineMethods, method } from './define.ts';

/**
 * A directory name under the workspace: letters, digits, `.`, `_` and `-`, not starting with a
 * dot, so it can also be a GitHub repository name.
 */
export const RepoNameSchema = z
  .string()
  .min(1)
  .max(100)
  .regex(
    /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/,
    'letters, digits, ".", "_" and "-", not starting with "."',
  );

/** What happened to the GitHub copy of a new repository. */
export const RepoRemoteStateSchema = z.enum([
  /** None was asked for. */
  'none',
  /** Made on GitHub and pushed; `url` says where. */
  'created',
  /** An agent asked for one: it waits in Needs you (`askId`) and is made on Allow. */
  'asked',
  /** gh failed; `error` says why. The local repository is there either way. */
  'failed',
]);

/** New repositories (§15.1), since 1.24. */
export const repoMethods = defineMethods('repo', {
  create: method({
    summary:
      'Make a new git repository under the workspace (main branch, one first commit), for a task whose work needs a repository that does not exist yet. --github also makes a private GitHub copy (an agent asks the person first).',
    params: z.object({
      name: RepoNameSchema,
      /** One line for the first README.md. */
      description: z.string().max(300).optional(),
      /** Also make it on GitHub with gh, private unless `public`, and push main to it as origin. */
      github: z.boolean().optional(),
      public: z.boolean().optional(),
    }),
    result: z.object({
      /** The name to give a task: `--repo <repo>`. */
      repo: z.string(),
      path: z.string(),
      remote: z.object({
        state: RepoRemoteStateSchema,
        url: z.string().nullable(),
        askId: AskIdSchema.nullable(),
        error: z.string().nullable(),
      }),
    }),
    mutates: true,
    perm: { user: 'any', captain: 'any' },
    cli: {
      positional: ['name'],
      examples: [
        'capi repo create budget-sheet --description "Monthly budget scripts"',
        'capi repo create budget-sheet --github',
      ],
    },
  }),
});
