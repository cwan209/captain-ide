import { z } from 'zod';
import { PageParamsSchema, pageOf } from '../common.ts';
import { AskSchema, AskTreeSchema, RouteToSchema } from '../entities/ask.ts';
import { AskStateSchema } from '../enums.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY, USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const askMethods = defineMethods('ask', {
  create: method({
    summary: "Ask a question. A worker's question goes to its leader unless routed elsewhere.",
    params: z.object({
      body: z.string().min(1),
      taskId: IdRefSchema.optional(),
      routeTo: RouteToSchema.optional(),
      /** 1.29.0: two to four short answers the person can pick with one click. */
      options: z.array(z.string().trim().min(1).max(80)).min(2).max(4).optional(),
      /** 1.71.0: the option you go on with without waiting; word for word one of `options`. */
      goesOnWith: z.string().trim().min(1).max(80).optional(),
    }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    perm: {
      user: 'any',
      captain: 'any',
      leader: 'subtree',
      worker: 'own_task',
      verifier: 'own_task',
      external: 'token',
    },
    cli: {
      positional: ['body'],
      fileArgs: ['body'],
      examples: [
        'capi ask create "Postgres or SQLite for the cache?" --route-to user',
        'capi ask create "Which database for the cache?" --options Postgres --options SQLite',
        'capi ask create "Keep the 550 lines in one PR?" --options "One PR" --options "Two PRs" --goes-on-with "One PR"',
      ],
    },
  }),

  list: method({
    summary: 'Asks, newest first.',
    params: PageParamsSchema.extend({
      state: AskStateSchema.optional(),
      routeTo: RouteToSchema.optional(),
      taskId: IdRefSchema.optional(),
    }),
    result: pageOf(AskSchema),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi ask list --state open --json'] },
  }),

  trees: method({
    summary:
      "Open asks grouped by top-level task tree, to review one tree at a time: trees in task order, each tree's asks in tree order.",
    params: z.object({ routeTo: RouteToSchema.optional() }),
    result: z.object({
      trees: z.array(AskTreeSchema),
      /** Asks about no task (Captain's own, connectors). */
      loose: z.array(AskSchema),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi ask trees', 'capi ask trees --route-to captain --json'] },
  }),

  answer: method({
    summary: 'Answer an ask. Answering a question also records a decision in the wiki.',
    params: z.object({ id: IdRefSchema, text: z.string().min(1) }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    // Asks routed to the user can only be answered by the user (§10.4).
    perm: { user: 'any', captain: 'routed_to_me', leader: 'routed_to_me' },
    cli: {
      positional: ['id'],
      fileArgs: ['text'],
      examples: ['capi ask answer a_13ef --text "Use Postgres"'],
    },
  }),

  decide: method({
    summary:
      'Allow or deny a permission ask. The waiting agent gets the decision; only the user decides.',
    params: z.object({
      id: IdRefSchema,
      decision: z.enum(['allow', 'deny']),
      /** Told to the agent with a denial. */
      message: z.string().max(2000).optional(),
      /**
       * With allow (1.39.0): `task` also allows this exact command, in the same directory, for the
       * rest of the task. Only for a command that asks to leave the sandbox. Default `once`.
       */
      scope: z.enum(['once', 'task']).optional(),
    }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    // An agent must never approve another agent's tool call (§22.7).
    perm: USER_ONLY,
    cli: {
      positional: ['id'],
      examples: [
        'capi ask decide a_13ef --decision allow',
        'capi ask decide a_13ef --decision allow --scope task',
        'capi ask decide a_13ef --decision deny --message "use the test database"',
      ],
    },
  }),

  route: method({
    summary:
      "Hand an ask to someone else: a leader that can't answer escalates it to the user (§5.4).",
    params: z.object({ id: IdRefSchema, routeTo: RouteToSchema }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'routed_to_me', leader: 'routed_to_me' },
    cli: { positional: ['id'], examples: ['capi ask route a_13ef --route-to user'] },
  }),

  dismiss: method({
    summary: 'Close an ask without answering.',
    params: z.object({ id: IdRefSchema, reason: z.string().optional() }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'routed_to_me', leader: 'routed_to_me' },
    cli: {
      positional: ['id'],
      examples: ['capi ask dismiss a_13ef --reason "no longer relevant"'],
    },
  }),
});
