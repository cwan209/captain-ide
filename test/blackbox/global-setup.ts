import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { REPO_ROOT } from './harness.ts';

/** Black-box tests run the shipped artefacts: build the capi bundle once per run. */
export function setup(): void {
  execFileSync(process.execPath, [join(REPO_ROOT, 'packages/cli/build.ts')], { stdio: 'inherit' });
}
