import { z } from 'zod';
import { PageParamsSchema, pageOf } from '../common.ts';
import { AskSchema, RouteToSchema } from '../entities/ask.ts';
import { AskStateSchema } from '../enums.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const askMethods = defineMethods('ask', {
  create: method({
    summary: "Ask a question. A worker's question goes to its leader unless routed elsewhere.",
    params: z.object({
      body: z.string().min(1),
      taskId: IdRefSchema.optional(),
      routeTo: RouteToSchema.optional(),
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
      examples: ['cap ask create "Postgres or SQLite for the cache?" --route-to user'],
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
    cli: { examples: ['cap ask list --state open --json'] },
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
      examples: ['cap ask answer a_13ef --text "Use Postgres"'],
    },
  }),

  dismiss: method({
    summary: 'Close an ask without answering.',
    params: z.object({ id: IdRefSchema, reason: z.string().optional() }),
    result: z.object({ ask: AskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'routed_to_me', leader: 'routed_to_me' },
    cli: { positional: ['id'], examples: ['cap ask dismiss a_13ef --reason "no longer relevant"'] },
  }),
});
