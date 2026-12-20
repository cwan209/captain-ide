import { z } from 'zod';
import { ActorSchema } from '../common.ts';
import { ErrorBodySchema } from '../errors.ts';
import { EventSchema, TopicSchema } from '../events.ts';
import { RunIdSchema, TokenIdSchema } from '../ids.ts';

/**
 * Control-connection messages (§9.1). Each is one length-prefixed JSON frame (codec.ts). The same
 * frames run over the Unix socket and over WebSocket for the browser shell: one API, two carriers.
 * Nothing here depends on Unix-socket features (no fd passing, no peer pid).
 */

export const ClientInfoSchema = z.object({
  kind: z.enum(['cli', 'desktop', 'browser', 'hook']),
  version: z.string(),
});

/** How the caller proves who it is (§10.4). No credential → `external`, read-only. */
export const CredentialSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('run'), runId: RunIdSchema, token: z.string().min(16) }),
  z.object({ kind: z.literal('user'), key: z.string().min(16) }),
  z.object({ kind: z.literal('token'), id: TokenIdSchema, secret: z.string().min(16) }),
]);
export type Credential = z.infer<typeof CredentialSchema>;

// --- client → daemon -------------------------------------------------------------------------

/** First frame on every connection (§7.7). */
export const HelloSchema = z.object({
  t: z.literal('hello'),
  protocol: z.string(),
  buildHash: z.string(),
  client: ClientInfoSchema,
  credential: CredentialSchema.optional(),
  /** `terminal` switches the connection to binary terminal frames after `attach`. */
  mode: z.enum(['control', 'terminal']),
});

export const CallOptionsSchema = z.object({
  dryRun: z.boolean().optional(),
  idempotencyKey: z.string().min(1).max(200).optional(),
  /** The caller confirmed a destructive call (CLI --yes, or a UI confirmation). */
  confirmed: z.boolean().optional(),
});
export type CallOptions = z.infer<typeof CallOptionsSchema>;

export const ReqSchema = z.object({
  t: z.literal('req'),
  id: z.int().nonnegative(),
  method: z.string(),
  /** Validated against METHODS[method].params by the daemon. */
  params: z.unknown(),
  opts: CallOptionsSchema.optional(),
});

export const SubSchema = z.object({
  t: z.literal('sub'),
  id: z.int().nonnegative(),
  topics: z.array(TopicSchema).min(1),
  /** Replay events after this seq first, then stream live ones. */
  sinceSeq: z.int().nonnegative().optional(),
});

export const UnsubSchema = z.object({ t: z.literal('unsub'), id: z.int().nonnegative() });

/** Terminal connections only: the frame after hello, then binary terminal frames. */
export const AttachSchema = z.object({
  t: z.literal('attach'),
  runId: RunIdSchema,
  cols: z.int().min(1).max(1000),
  rows: z.int().min(1).max(1000),
  /**
   * Since 1.26.0. Bytes of output the daemon may send before the client grants more (`credit`
   * frames). A client that runs out gets no backlog: when it grants again it gets a fresh
   * `snapshot`. Without it the connection is unmetered (and a slow client is `lagged` off).
   */
  credit: z
    .int()
    .min(1)
    .max(64 * 1024 * 1024)
    .optional(),
});

export const ClientFrameSchema = z.discriminatedUnion('t', [
  HelloSchema,
  ReqSchema,
  SubSchema,
  UnsubSchema,
  AttachSchema,
]);
export type ClientFrame = z.infer<typeof ClientFrameSchema>;

// --- daemon → client -------------------------------------------------------------------------

export const WelcomeSchema = z.object({
  t: z.literal('welcome'),
  protocol: z.string(),
  buildHash: z.string(),
  actor: ActorSchema,
  daemonEpoch: z.int().nonnegative(),
});

/** Sent instead of welcome when the handshake fails (version mismatch, bad credential). */
export const RejectSchema = z.object({ t: z.literal('reject'), error: ErrorBodySchema });

export const ResSchema = z.discriminatedUnion('ok', [
  z.object({
    t: z.literal('res'),
    id: z.int().nonnegative(),
    ok: z.literal(true),
    result: z.unknown(),
  }),
  z.object({
    t: z.literal('res'),
    id: z.int().nonnegative(),
    ok: z.literal(false),
    error: ErrorBodySchema,
  }),
]);

export const EvtSchema = z.object({
  t: z.literal('evt'),
  /** The sub id this event belongs to. */
  sub: z.int().nonnegative(),
  event: EventSchema,
});

/**
 * The daemon dropped events for a slow subscriber. Resubscribe with sinceSeq = lastSeq to catch up
 * from the events table.
 */
export const LaggedSchema = z.object({
  t: z.literal('lagged'),
  sub: z.int().nonnegative(),
  lastSeq: z.int().nonnegative(),
});

export const ServerFrameSchema = z.union([
  WelcomeSchema,
  RejectSchema,
  ResSchema,
  EvtSchema,
  LaggedSchema,
]);
export type ServerFrame = z.infer<typeof ServerFrameSchema>;
