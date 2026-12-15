import { randomBytes, timingSafeEqual } from 'node:crypto';

/** How long the person has to answer the confirm page. */
const ANSWER_MS = 2 * 60_000;
/** How long a "yes" waits for the call it allows. The page sends it right after polling. */
const GRANT_MS = 30_000;

export type ConfirmState = 'pending' | 'confirmed' | 'declined' | 'expired';

export interface ConfirmAsk {
  method: string;
  params: unknown;
  title: string;
  body: string;
  action: string;
}

interface Entry extends ConfirmAsk {
  id: string;
  /** Proves a POST came from the page the daemon rendered, not from a guessed URL. */
  token: string;
  paramsKey: string;
  createdAtMs: number;
  state: ConfirmState;
  decidedAtMs: number | null;
  used: boolean;
}

/** JSON with sorted keys: the same params always give the same key, whatever the field order. */
export function canonicalJson(value: unknown): string {
  if (value === undefined) return 'null';
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (value !== null && typeof value === 'object') {
    const entries = Object.entries(value)
      .filter(([, v]) => v !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    return `{${entries.map(([k, v]) => `${JSON.stringify(k)}:${canonicalJson(v)}`).join(',')}}`;
  }
  return JSON.stringify(value);
}

/**
 * Confirmations for destructive calls from the browser (§22.6). The page asks; the person answers on
 * a page the daemon renders on a second origin, which the app's page can neither script nor frame;
 * a "yes" becomes a one-shot grant for that method with exactly those params.
 */
export class WebConfirm {
  readonly #entries = new Map<string, Entry>();
  readonly #now: () => number;

  constructor(opts: { now?: () => number } = {}) {
    this.#now = opts.now ?? Date.now;
  }

  start(ask: ConfirmAsk): { id: string; expiresAtMs: number } {
    this.#prune();
    const id = randomBytes(16).toString('base64url');
    const createdAtMs = this.#now();
    this.#entries.set(id, {
      ...ask,
      id,
      token: randomBytes(24).toString('base64url'),
      paramsKey: canonicalJson(ask.params),
      createdAtMs,
      state: 'pending',
      decidedAtMs: null,
      used: false,
    });
    return { id, expiresAtMs: createdAtMs + ANSWER_MS };
  }

  /** What the confirm page shows; null for an unknown, answered or expired id. */
  pending(id: string): (ConfirmAsk & { token: string }) | null {
    const e = this.#entries.get(id);
    if (e === undefined || this.#state(e) !== 'pending') return null;
    return {
      method: e.method,
      params: e.params,
      title: e.title,
      body: e.body,
      action: e.action,
      token: e.token,
    };
  }

  status(id: string): ConfirmState {
    const e = this.#entries.get(id);
    return e === undefined ? 'expired' : this.#state(e);
  }

  /** The person's answer. False when the token is wrong or the question is no longer open. */
  decide(id: string, token: string, yes: boolean): boolean {
    const e = this.#entries.get(id);
    if (e === undefined || this.#state(e) !== 'pending') return false;
    const a = Buffer.from(token);
    const b = Buffer.from(e.token);
    if (a.length !== b.length || !timingSafeEqual(a, b)) return false;
    e.state = yes ? 'confirmed' : 'declined';
    e.decidedAtMs = this.#now();
    return true;
  }

  /** Spend a fresh "yes" for this exact call. Each yes allows one call. */
  consume(method: string, params: unknown): boolean {
    const key = canonicalJson(params);
    const now = this.#now();
    for (const e of this.#entries.values()) {
      if (
        e.state === 'confirmed' &&
        !e.used &&
        e.method === method &&
        e.paramsKey === key &&
        e.decidedAtMs !== null &&
        now - e.decidedAtMs <= GRANT_MS
      ) {
        e.used = true;
        return true;
      }
    }
    return false;
  }

  #state(e: Entry): ConfirmState {
    if (e.state === 'pending' && this.#now() - e.createdAtMs > ANSWER_MS) e.state = 'expired';
    return e.state;
  }

  #prune(): void {
    const cutoff = this.#now() - ANSWER_MS - GRANT_MS;
    for (const [id, e] of this.#entries) if (e.createdAtMs < cutoff) this.#entries.delete(id);
  }
}
