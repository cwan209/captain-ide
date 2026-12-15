import { homedir } from 'node:os';
import { join } from 'node:path';
import { CaptainError, type Credential, CredentialSchema } from '@captain/protocol';

export type Env = Readonly<Record<string, string | undefined>>;

/**
 * Data directory: $CAPTAIN_HOME, else ~/.captain (§9.1), or ~/.captain-dev with CAPTAIN_DEV=1,
 * exactly as the daemon picks it (daemon/src/config.ts), so `capi` finds the dev daemon.
 */
export function captainHome(env: Env): string {
  return (
    env['CAPTAIN_HOME'] ?? join(homedir(), env['CAPTAIN_DEV'] === '1' ? '.captain-dev' : '.captain')
  );
}

export function socketPath(env: Env): string {
  return join(captainHome(env), 'captaind.sock');
}

/** Same build as the daemon (§7.7); a dev build is `dev`. */
export function buildHash(env: Env): string {
  return env['CAPTAIN_BUILD_HASH'] ?? 'dev';
}

/**
 * Who this process is (§10.4). A run's token wins: an agent must never fall back to another
 * identity. No run token and no user key → no credential → `external`, read-only.
 */
export function credential(env: Env, readFile: (path: string) => string): Credential | undefined {
  const runId = env['CAPTAIN_RUN_ID'];
  const token = env['CAPTAIN_RUN_TOKEN'];
  if (runId !== undefined || token !== undefined) {
    const parsed = CredentialSchema.safeParse({ kind: 'run', runId, token });
    if (parsed.success) return parsed.data;
    throw new CaptainError(
      'forbidden',
      'CAPTAIN_RUN_ID / CAPTAIN_RUN_TOKEN are set but incomplete or malformed',
      'this process was not started by captaind as a run; unset both to act as external (read-only)',
    );
  }
  try {
    const key = readFile(join(captainHome(env), 'user.key')).trim();
    if (key.length > 0) return { kind: 'user', key };
  } catch {
    // No key file: this caller is external.
  }
  return undefined;
}
