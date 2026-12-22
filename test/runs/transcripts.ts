// Claude Code keeps every session's transcript in ~/.claude/projects, in a directory named after the
// session's working directory, and the Claude desktop app lists the recent ones in its sidebar.
// A run that uses the person's own Claude config (launchd smoke runs, runs without a token) leaves
// its sessions there, as "Untitled" projects among the person's own.
import { existsSync, readdirSync, realpathSync, rmSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join } from 'node:path';

/** How Claude Code names that directory: every character but letters and digits becomes `-`. */
function projectDirName(cwd: string): string {
  return cwd.replaceAll(/[^A-Za-z0-9]/g, '-');
}

/**
 * Remove the transcripts of sessions that worked in a run's `home` or in its `<home>.x` side
 * directory. The name in `~/.claude/projects` is lossy, so only a path that ends in a run id is
 * accepted: that id is random, and nothing of the person's own can share the prefix.
 */
export function forgetTranscripts(
  home: string,
  projects = join(homedir(), '.claude', 'projects'),
): string {
  const id = basename(home);
  if (!/^[0-9a-z]{6}$/.test(id)) throw new Error(`${home} is not a run's home`);
  if (!existsSync(projects)) return 'no ~/.claude/projects';
  const root = dirname(home);
  // Claude records the resolved path (/private/tmp for /tmp); the run's own directory is gone by now.
  const roots = existsSync(root) ? [root, realpathSync(root)] : [root];
  const prefixes = roots.map((r) => projectDirName(join(r, id)));
  const gone = readdirSync(projects).filter((name) =>
    prefixes.some((p) => name === p || name.startsWith(`${p}-`)),
  );
  for (const name of gone) rmSync(join(projects, name), { recursive: true, force: true });
  return `removed ${String(gone.length)} transcript directories of run ${id} from ~/.claude/projects`;
}
