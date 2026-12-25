// Which CI runs' artifacts the release key may sign.
//
// Only main's own "Release build", from the exact commit being released. A pull_request run builds
// whatever the PR's branch says (its build script, its BUILD_HASH, even its tarball names), so
// signing its artifacts would put the release key on code nobody merged.

/**
 * What requests name. The repository is called `quoll` since 12/25 and GitHub redirects this one; it
 * stays because the cloud sessions that merge PRs are let through to the old name only.
 */
export const RELEASE_REPO = 'cwan209/captain-ide';
/** The names GitHub may give this repository; its answers carry the new one. */
export const OUR_NAMES: readonly string[] = [RELEASE_REPO, 'cwan209/quoll'];
export const RELEASE_WORKFLOW = '.github/workflows/release-build.yml';

function field(obj: unknown, key: string): unknown {
  return typeof obj === 'object' && obj !== null
    ? (obj as Record<string, unknown>)[key]
    : undefined;
}

/**
 * Why the run `run` (GitHub's `GET /repos/{repo}/actions/runs/{id}`, unparsed) must not be
 * signed for commit `head` (a full sha); empty when it may.
 */
export function releaseRunProblems(run: unknown, head: string): string[] {
  const s = (key: string) => String(field(run, key));
  const repo = String(field(field(run, 'head_repository'), 'full_name'));
  return [
    s('path') === RELEASE_WORKFLOW ? '' : `workflow is ${s('path')}, not ${RELEASE_WORKFLOW}`,
    s('event') === 'push' || s('event') === 'workflow_dispatch'
      ? ''
      : `event is ${s('event')}, not push or workflow_dispatch`,
    s('head_branch') === 'main' ? '' : `branch is ${s('head_branch')}, not main`,
    OUR_NAMES.includes(repo) ? '' : `built in ${repo}, not ${RELEASE_REPO}`,
    /^[0-9a-f]{40}$/.test(head) && s('head_sha') === head
      ? ''
      : `built ${s('head_sha')}, but HEAD is ${head}`,
    s('status') === 'completed' && s('conclusion') === 'success'
      ? ''
      : `run is ${s('status')}/${s('conclusion')}`,
  ].filter((p) => p !== '');
}
