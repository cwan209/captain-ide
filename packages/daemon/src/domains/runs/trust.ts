import { readFile, realpath } from 'node:fs/promises';
import { join } from 'node:path';

export type TrustState = 'trusted' | 'untrusted' | 'unknown';

/**
 * Has the person accepted Claude's workspace trust dialog for `dir`? Read-only: Captain does not
 * write ~/.claude.json (Luke has not approved that), it only avoids spawning into a dialog whose
 * default choice exits (spike §8). The file is undocumented, so anything unexpected is `unknown`
 * and the screen probe is the safety net.
 */
export async function claudeTrust(dir: string, home: string): Promise<TrustState> {
  let config: unknown;
  try {
    config = JSON.parse(await readFile(join(home, '.claude.json'), 'utf8'));
  } catch {
    return 'unknown';
  }
  if (typeof config !== 'object' || config === null) return 'unknown';
  const projects = (config as Record<string, unknown>)['projects'];
  if (typeof projects !== 'object' || projects === null) return 'unknown';
  const candidates = new Set([dir]);
  try {
    candidates.add(await realpath(dir));
  } catch {
    /* the worktree may not exist yet in tests */
  }
  for (const path of candidates) {
    const entry = (projects as Record<string, unknown>)[path];
    if (
      typeof entry === 'object' &&
      entry !== null &&
      (entry as Record<string, unknown>)['hasTrustDialogAccepted'] === true
    ) {
      return 'trusted';
    }
  }
  return 'untrusted';
}
