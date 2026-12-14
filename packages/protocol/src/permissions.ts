import { z } from 'zod';

/**
 * Declarative permission rules (§10.4). Each method lists which callers may use it and on what
 * scope; the daemon evaluates them (server/permissions.ts) with core queries. A caller kind that is
 * not listed is denied. `system` is the daemon itself and never arrives over the socket.
 *
 * Until the agent sandbox ships (M2) these stop mistakes, not malice.
 */
export const ScopeSchema = z.enum([
  /** Any resource. */
  'any',
  /** Resources in the caller's parent task subtree (leader). */
  'subtree',
  /** The caller's own task. */
  'own_task',
  /** The caller's own run. */
  'own_run',
  /** Asks whose route_to is the caller. */
  'routed_to_me',
  /** Whatever the external token was issued for. */
  'token',
]);
export type Scope = z.infer<typeof ScopeSchema>;

export type CallerKind = 'user' | 'captain' | 'leader' | 'worker' | 'verifier' | 'external';
export const CALLER_KINDS: readonly CallerKind[] = [
  'user',
  'captain',
  'leader',
  'worker',
  'verifier',
  'external',
];

export type PermRule = Readonly<Partial<Record<CallerKind, Scope>>>;

/** Everyone can read everything (§10.4 first row). */
export const READ_ANY: PermRule = {
  user: 'any',
  captain: 'any',
  leader: 'any',
  worker: 'any',
  verifier: 'any',
  external: 'any',
};

export const USER_ONLY: PermRule = { user: 'any' };
