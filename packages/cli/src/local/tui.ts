import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { CaptainError } from '@captain/protocol';
import type { LocalIo } from './io.ts';

export const TUI_USAGE =
  'capi tui   (full-screen; ^b ? lists keys, ^b d leaves; agents keep running)';

/**
 * Where the TUI bundle is: next to capi.mjs in a release tarball, or the workspace's
 * packages/tui/dist in a dev checkout. CAPTAIN_TUI_ENTRY overrides both (tests).
 */
export function tuiEntry(env: LocalIo['env'], here: string): string | null {
  const override = env['CAPTAIN_TUI_ENTRY'];
  if (override !== undefined) return override;
  const candidates = [
    join(here, 'capi-tui.mjs'),
    // packages/cli/dist/capi.mjs, the bundle.
    join(here, '..', '..', 'tui', 'dist', 'capi-tui.mjs'),
    // packages/cli/src/local/tui.ts, capi run from source (the Mac mini install did this).
    join(here, '..', '..', '..', 'tui', 'dist', 'capi-tui.mjs'),
  ];
  return candidates.find((p) => existsSync(p)) ?? null;
}

interface TuiModule {
  runTui(env: LocalIo['env']): Promise<number>;
}

function isTuiModule(m: unknown): m is TuiModule {
  return typeof m === 'object' && m !== null && 'runTui' in m && typeof m.runTui === 'function';
}

/**
 * `capi tui`: loads the TUI only now, so plain `capi` calls keep their cold start (§9.3) and the
 * CLI package never depends on the TUI one.
 */
export async function runTuiCommand(io: LocalIo): Promise<number> {
  const entry = tuiEntry(io.env, dirname(fileURLToPath(import.meta.url)));
  if (entry === null) {
    throw new CaptainError(
      'not_found',
      'the TUI is not part of this build',
      'in a dev checkout run `pnpm --filter @captain/tui build`',
    );
  }
  const mod: unknown = await import(pathToFileURL(entry).href);
  if (!isTuiModule(mod)) throw new CaptainError('internal', `${entry} is not a capi tui bundle`);
  return mod.runTui(io.env);
}
