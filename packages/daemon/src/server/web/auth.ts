import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import { readFileSync, renameSync, writeFileSync } from 'node:fs';
import { z } from 'zod';
import type { WebSession } from '@captain/protocol';

/**
 * Browser sign-in (§22.6): `capi open` (user only) mints a 256-bit one-time code, valid 60 s, used
 * once; redeeming it gives a session token in an HttpOnly cookie. Only hashes are kept, in a 0600
 * file, so sessions survive a daemon restart and a leaked file signs no one in.
 */
const CODE_TTL_MS = 60_000;
const SESSION_TTL_MS = 30 * 24 * 3600_000;
/** lastSeenAt is written at most this often: every WebSocket would otherwise rewrite the file. */
const TOUCH_EVERY_MS = 3600_000;

const StoredSchema = z.object({
  sessions: z.array(
    z.object({
      hash: z.string(),
      createdAt: z.number(),
      lastSeenAt: z.number(),
      expiresAt: z.number(),
    }),
  ),
});
type Stored = z.infer<typeof StoredSchema>['sessions'][number];

const sha256 = (s: string) => createHash('sha256').update(s).digest('hex');
const token = () => randomBytes(32).toString('base64url');

function sameHash(a: string, b: string): boolean {
  const x = Buffer.from(a, 'hex');
  const y = Buffer.from(b, 'hex');
  return x.length === y.length && timingSafeEqual(x, y);
}

export interface WebAuthOptions {
  /** web-sessions.json in the Captain home. */
  path: string;
  nowMs?: () => number;
}

export class WebAuth {
  private readonly codes = new Map<string, number>();
  private sessions: Stored[];
  private readonly listeners = new Set<() => void>();
  private readonly now: () => number;
  private readonly path: string;

  constructor(opts: WebAuthOptions) {
    this.path = opts.path;
    this.now = opts.nowMs ?? Date.now;
    this.sessions = this.load();
  }

  /** A fresh one-time code. Older unused codes stay valid until they expire. */
  mintCode(): { code: string; expiresAtMs: number } {
    this.prune();
    const code = token();
    const expiresAtMs = this.now() + CODE_TTL_MS;
    this.codes.set(sha256(code), expiresAtMs);
    return { code, expiresAtMs };
  }

  /** Code → session token, or null. A code works once, even if the first try loses the race. */
  redeem(code: string): string | null {
    const h = sha256(code);
    const exp = this.codes.get(h);
    this.codes.delete(h);
    if (exp === undefined || exp < this.now()) return null;
    const session = token();
    const now = this.now();
    this.sessions.push({
      hash: sha256(session),
      createdAt: now,
      lastSeenAt: now,
      expiresAt: now + SESSION_TTL_MS,
    });
    this.save();
    return session;
  }

  /** Is this cookie value a live session? */
  verify(session: string | undefined): boolean {
    if (session === undefined || session === '') return false;
    const h = sha256(session);
    const now = this.now();
    const s = this.sessions.find((x) => sameHash(x.hash, h));
    if (s === undefined || s.expiresAt < now) return false;
    if (now - s.lastSeenAt > TOUCH_EVERY_MS) {
      s.lastSeenAt = now;
      this.save();
    }
    return true;
  }

  list(): WebSession[] {
    this.prune();
    const iso = (ms: number) => new Date(ms).toISOString();
    return this.sessions.map((s) => ({
      id: s.hash.slice(0, 8),
      createdAt: iso(s.createdAt),
      lastSeenAt: iso(s.lastSeenAt),
      expiresAt: iso(s.expiresAt),
    }));
  }

  /** Sign everyone out; open WebSockets are closed by the listeners. */
  revokeAll(): number {
    const n = this.sessions.length;
    this.sessions = [];
    this.codes.clear();
    this.save();
    for (const l of this.listeners) l();
    return n;
  }

  onRevoke(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private prune(): void {
    const now = this.now();
    for (const [h, exp] of this.codes) if (exp < now) this.codes.delete(h);
    const before = this.sessions.length;
    this.sessions = this.sessions.filter((s) => s.expiresAt >= now);
    if (this.sessions.length !== before) this.save();
  }

  private load(): Stored[] {
    try {
      const parsed = StoredSchema.safeParse(JSON.parse(readFileSync(this.path, 'utf8')));
      return parsed.success ? parsed.data.sessions : [];
    } catch {
      return [];
    }
  }

  private save(): void {
    const tmp = `${this.path}.tmp`;
    writeFileSync(tmp, `${JSON.stringify({ sessions: this.sessions })}\n`, { mode: 0o600 });
    renameSync(tmp, this.path);
  }
}
