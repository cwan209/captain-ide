import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { REPO_ROOT } from './harness.ts';

/** Black-box tests run the shipped artefacts: build the capi and capi tui bundles once per run. */
export function setup(): void {
  for (const pkg of ['cli', 'tui'])
    execFileSync(process.execPath, [join(REPO_ROOT, `packages/${pkg}/build.ts`)], {
      stdio: 'inherit',
    });
}
