import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const WebSessionSchema = z.object({
  /** First characters of the session's hash: enough to tell sessions apart, useless to an attacker. */
  id: z.string(),
  createdAt: TimestampSchema,
  lastSeenAt: TimestampSchema,
  expiresAt: TimestampSchema,
});
export type WebSession = z.infer<typeof WebSessionSchema>;

/**
 * The browser version (§9.4, §22.6), removed 12/24. v1 is frozen, so its methods stay in the snapshot;
 * the daemon answers each with not_found.
 */
export const webMethods = defineMethods('web', {
  login: method({
    summary: 'Removed with the browser version; always answers not_found.',
    params: z.object({}),
    result: z.object({ url: z.string(), expiresAt: TimestampSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: { hidden: true, examples: ['capi web login --json'] },
  }),

  sessions: method({
    summary: 'Removed with the browser version; always answers not_found.',
    params: z.object({}),
    result: z.object({ items: z.array(WebSessionSchema) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { hidden: true, examples: ['capi web sessions'] },
  }),

  confirmStart: method({
    summary: 'Removed with the browser version; always answers not_found.',
    params: z.object({
      method: z.string().max(80),
      /** The exact params the call will send; the grant covers only these. */
      params: z.unknown(),
      title: z.string().max(200),
      body: z.string().max(4000),
      action: z.string().max(80),
      /** The host the page was opened on: the session cookie is sent only to the same host name. */
      host: z.enum(['127.0.0.1', 'localhost']).default('127.0.0.1'),
    }),
    result: z.object({ id: z.string(), url: z.string(), expiresAt: TimestampSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: { hidden: true, path: ['web', 'confirm-start'], examples: ['capi web confirm-start'] },
  }),

  confirmStatus: method({
    summary: 'Removed with the browser version; always answers not_found.',
    params: z.object({ id: z.string().max(100) }),
    result: z.object({ state: z.enum(['pending', 'confirmed', 'declined', 'expired']) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { hidden: true, path: ['web', 'confirm-status'], examples: ['capi web confirm-status'] },
  }),

  logout: method({
    summary: 'Removed with the browser version; always answers not_found.',
    params: z.object({}),
    result: z.object({ revoked: z.int().nonnegative() }),
    mutates: true,
    perm: USER_ONLY,
    cli: { hidden: true, examples: ['capi web logout'] },
  }),
});
