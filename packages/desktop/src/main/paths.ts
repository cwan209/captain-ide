import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import type { Credential } from '@captain/protocol';

/**
 * Where captaind lives. `CAPTAIN_HOME` points a dev build at the dev daemon (~/.captain-dev, §7.8)
 * so it never touches real data.
 */
export function captainHome(env: NodeJS.ProcessEnv = process.env): string {
  const home = env['CAPTAIN_HOME'];
  return home !== undefined && home !== '' ? home : join(homedir(), '.captain');
}

export const socketPath = (home: string) => join(home, 'captaind.sock');

/** The person's identity (§20.3). Missing key → no credential → read-only `external`. */
export function userCredential(home: string): Credential | undefined {
  try {
    const key = readFileSync(join(home, 'user.key'), 'utf8').trim();
    return key.length >= 16 ? { kind: 'user', key } : undefined;
  } catch {
    return undefined;
  }
}
