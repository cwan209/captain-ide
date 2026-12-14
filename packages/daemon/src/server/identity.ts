import { randomBytes, timingSafeEqual } from 'node:crypto';
import { chmod, readFile, writeFile } from 'node:fs/promises';
import {
  CaptainError,
  type Actor,
  type CallerKind,
  type Credential,
  type Run,
} from '@captain/protocol';

/** Who is on the other end of a connection, fixed at hello (§10.4). */
export interface Caller {
  actor: Actor;
  kind: CallerKind;
  /** The caller's own run, for agent callers. */
  run: Run | null;
}

export interface IdentityDeps {
  userKey: Buffer;
  verifyRunToken(runId: Run['id'], token: string): Run | null;
}

/** ~/.captain/user.key: whoever can read it is the user (§20.3). Created on first start, 0600. */
export async function loadOrCreateUserKey(path: string): Promise<Buffer> {
  try {
    const key = (await readFile(path, 'utf8')).trim();
    if (key.length >= 32) {
      await chmod(path, 0o600);
      return Buffer.from(key);
    }
  } catch {
    /* create below */
  }
  const key = randomBytes(32).toString('hex');
  await writeFile(path, `${key}\n`, { mode: 0o600, flag: 'w' });
  return Buffer.from(key);
}

function same(a: Buffer, b: string): boolean {
  const given = Buffer.from(b);
  return given.length === a.length && timingSafeEqual(given, a);
}

export function identify(cred: Credential | undefined, deps: IdentityDeps): Caller {
  if (cred === undefined) return { actor: 'external', kind: 'external', run: null };
  switch (cred.kind) {
    case 'user':
      if (!same(deps.userKey, cred.key))
        throw new CaptainError('forbidden', 'user key does not match');
      return { actor: 'user', kind: 'user', run: null };
    case 'run': {
      const run = deps.verifyRunToken(cred.runId, cred.token);
      if (run === null)
        throw new CaptainError('forbidden', 'run token is not valid for a live run');
      return { actor: run.role === 'captain' ? 'captain' : `run:${run.id}`, kind: run.role, run };
    }
    case 'token':
      throw new CaptainError('forbidden', 'external tokens are not supported yet');
  }
}
