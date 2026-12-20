import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { IdRefSchema, TaskIdSchema, TokenIdSchema } from '../ids.ts';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** An external token as listed: never its secret, which only `token.create` returns, once. */
export const ExternalTokenSchema = z.object({
  id: TokenIdSchema,
  label: z.string(),
  /** Writes are allowed in this task's subtree; null with `writes` = every task. */
  scope: TaskIdSchema.nullable(),
  writes: z.boolean(),
  createdAt: TimestampSchema,
  expiresAt: TimestampSchema,
  lastUsedAt: TimestampSchema.nullable(),
});
export type ExternalToken = z.infer<typeof ExternalTokenSchema>;

/**
 * External tokens (§22.3), since 1.25: an outside AI client (the MCP server, a script) is
 * `external` and read-only; a token the person issues identifies it and, with `writes`, lets it
 * change tasks and runs in one subtree until it expires. No token ever approves plans, answers the
 * person's asks or records verdicts: those methods do not list `external` at all.
 */
export const tokenMethods = defineMethods('token', {
  create: method({
    summary:
      'Issue a token for an outside client such as the MCP server: read-only, or with --writes allowed to change tasks and runs under --scope (a task) until it expires. The secret is shown once.',
    params: z.object({
      label: z.string().min(1).max(80),
      writes: z.boolean().optional(),
      /** The subtree writes are limited to. Required with `writes` unless `allTasks`. */
      scope: IdRefSchema.optional(),
      /** Writes anywhere, top-level tasks included. */
      allTasks: z.boolean().optional(),
      /** Lifetime in hours, default 24, at most 90 days. */
      ttlHours: z.int().min(1).max(2160).optional(),
    }),
    result: z.object({
      token: ExternalTokenSchema,
      /** `<id>.<secret>`: the HTTP Bearer value and `CAPTAIN_TOKEN` for `capi mcp`. */
      bearer: z.string(),
    }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['label'],
      examples: [
        'capi token create "claude desktop"',
        'capi token create "outside claude" --writes --scope t_7f3a --ttl-hours 8',
      ],
    },
  }),

  list: method({
    summary:
      'External tokens that have not expired or been revoked. Secrets are never shown again.',
    params: z.object({}),
    result: z.object({ items: z.array(ExternalTokenSchema) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { examples: ['capi token list'] },
  }),

  revoke: method({
    summary: 'Revoke an external token at once; clients using it are refused from the next call.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ revoked: z.boolean() }),
    mutates: true,
    perm: USER_ONLY,
    cli: { positional: ['id'], examples: ['capi token revoke tk_1a2b'] },
  }),
});
