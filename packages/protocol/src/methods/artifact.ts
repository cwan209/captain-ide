import { z } from 'zod';
import { ArtifactKindSchema, ArtifactSchema, ArtifactStateSchema } from '../entities/wiki.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** Artifacts (§5.6, design §1 right column), since 1.22. */
export const artifactMethods = defineMethods('artifact', {
  add: method({
    summary: 'Record something a task produced: a PR, plan, report, wiki page or evidence.',
    params: z.object({
      taskId: IdRefSchema,
      kind: ArtifactKindSchema,
      /** A URL, a path, or a wiki page id. */
      ref: z.string().min(1).max(2000),
      title: z.string().min(1).max(200).optional(),
      state: ArtifactStateSchema.optional(),
    }),
    result: z.object({ artifact: ArtifactSchema }),
    mutates: true,
    perm: {
      user: 'any',
      captain: 'any',
      leader: 'subtree',
      worker: 'own_task',
      verifier: 'own_task',
    },
    cli: {
      positional: ['ref'],
      examples: [
        'capi artifact add docs/bench.md --task-id t_9c1d --kind report --title "Load test"',
      ],
    },
  }),

  list: method({
    summary: "A task's artifacts, or a whole tree's with --root-id, newest first.",
    params: z.object({
      taskId: IdRefSchema.optional(),
      /** Every task in this tree. */
      rootId: IdRefSchema.optional(),
      kind: ArtifactKindSchema.optional(),
    }),
    result: z.object({ items: z.array(ArtifactSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi artifact list --root-id t_9c1d --json'] },
  }),

  set: method({
    summary: "Change an artifact's state (draft → final) or title.",
    params: z.object({
      id: IdRefSchema,
      state: ArtifactStateSchema.optional(),
      title: z.string().min(1).max(200).optional(),
    }),
    result: z.object({ artifact: ArtifactSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any' },
    cli: { positional: ['id'], examples: ['capi artifact set af_3e2f --state final'] },
  }),
});
