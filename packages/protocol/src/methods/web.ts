import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { defineMethods, method } from './define.ts';

/** Only the person: a browser session is the person's full power (§22.6). */
const USER_ONLY = { user: 'any' } as const;

export const WebSessionSchema = z.object({
  /** First characters of the session's hash: enough to tell sessions apart, useless to an attacker. */
  id: z.string(),
  createdAt: TimestampSchema,
  lastSeenAt: TimestampSchema,
  expiresAt: TimestampSchema,
});
export type WebSession = z.infer<typeof WebSessionSchema>;

/** The browser shell (§9.4, §22.6): one-time login links and the sessions they became. */
export const webMethods = defineMethods('web', {
  login: method({
    summary:
      'A one-time login link for the browser version: valid 60 s, usable once. `capi open` opens it.',
    params: z.object({}),
    result: z.object({ url: z.string(), expiresAt: TimestampSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: { examples: ['capi web login --json'] },
  }),

  sessions: method({
    summary: 'Browser sessions that are signed in.',
    params: z.object({}),
    result: z.object({ items: z.array(WebSessionSchema) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { examples: ['capi web sessions'] },
  }),

  confirmStart: method({
    summary:
      'Browser only: put a destructive call in front of the person on the confirm page, a second origin the page cannot script (§22.6).',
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
    summary: 'Browser only: the answer on a confirm page so far. Pending ones expire after 2 min.',
    params: z.object({ id: z.string().max(100) }),
    result: z.object({ state: z.enum(['pending', 'confirmed', 'declined', 'expired']) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { hidden: true, path: ['web', 'confirm-status'], examples: ['capi web confirm-status'] },
  }),

  logout: method({
    summary: 'Sign every browser session out. Open tabs are disconnected at once.',
    params: z.object({}),
    result: z.object({ revoked: z.int().nonnegative() }),
    mutates: true,
    perm: USER_ONLY,
    cli: { examples: ['capi web logout'] },
  }),
});
