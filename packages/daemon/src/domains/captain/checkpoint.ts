import { createHash } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { basename, join } from 'node:path';
import type { Core } from '@captain/core';
import { shortId, type Ask, type Checkpoint, type TaskNode } from '@captain/protocol';

/** Decisions older than this are in earlier checkpoints already. */
const DECISION_WINDOW_MS = 48 * 3600_000;
const MAX_LINES = 40;

const firstLine = (s: string, max = 160) => {
  const line = s.split('\n', 1)[0] ?? '';
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
};

function treeLines(nodes: readonly TaskNode[]): string[] {
  const top = nodes.filter((n) => n.parentId === null);
  if (top.length === 0) return ['(no tasks)'];
  return top.slice(0, MAX_LINES).map((n) => {
    const b = n.badges;
    const extra = [
      b.total > 0 ? `${b.done}/${b.total} done` : '',
      b.running > 0 ? `${b.running} running` : '',
      b.failed > 0 ? `${b.failed} failed` : '',
      b.asksForUser > 0 ? `${b.asksForUser} asks for the person` : '',
    ].filter((x) => x !== '');
    return `- ${shortId(n.id)} [${n.displayState}] ${firstLine(n.title)}${extra.length > 0 ? ` (${extra.join(', ')})` : ''}`;
  });
}

const askLine = (a: Ask) =>
  `- ${shortId(a.id)} ${a.kind} → ${a.routeTo}${a.taskId === null ? '' : ` on ${shortId(a.taskId)}`}: ${firstLine(a.body)}`;

/**
 * The daemon's half of a checkpoint (§11): what is true in the database, so Captain's note only has
 * to carry what the database can't (intentions, promises, half-made plans). Deterministic: same
 * state, same digest. Decisions = questions the person (or a leader) answered, the "store only"
 * step towards decisions in the wiki (#27).
 */
export function buildDigest(core: Core, note: string, nowIso: string): string {
  const tree = core.query.tasks.tree({ depth: 1 });
  const open = core.query.asks.list({ state: 'open', limit: 200 }).items;
  const since = Date.parse(nowIso) - DECISION_WINDOW_MS;
  const decided = core.query.asks
    .list({ state: 'answered', limit: 200 })
    .items.filter(
      (a) =>
        a.kind !== 'permission' &&
        a.answeredAt !== null &&
        Date.parse(a.answeredAt) >= since &&
        a.answer !== null,
    );
  return [
    `# Captain checkpoint ${nowIso}`,
    '',
    "## Captain's note",
    note.trim(),
    '',
    '## Top-level tasks',
    ...treeLines(tree.nodes),
    '',
    `## Open asks (${open.length})`,
    ...(open.length === 0 ? ['(none)'] : open.slice(0, MAX_LINES).map(askLine)),
    '',
    '## Decisions in the last 48 h',
    ...(decided.length === 0
      ? ['(none)']
      : decided
          .slice(0, MAX_LINES)
          .map((a) => `- ${firstLine(a.body)} → ${firstLine(a.answer ?? '')}`)),
    '',
  ].join('\n');
}

/** What a fresh Captain session is told first (`capi captain prime`). Empty with no checkpoint. */
export function primeText(
  checkpoint: Checkpoint | null,
  lastFromPerson: string | null = null,
): string {
  if (checkpoint === null) return '';
  return [
    `[system] You are continuing from Captain checkpoint ${shortId(checkpoint.id)} (${checkpoint.createdAt}).`,
    'An earlier Captain session wrote it before ending; the task tree and asks below were true then.',
    'Check `capi task tree --json` and `capi ask list --state open --json` for what changed since.',
    // Without a date the note reads as current however old it is: a question from days ago came
    // back in every fresh session.
    `The person last wrote to you ${lastFromPerson === null ? 'never' : `at ${lastFromPerson}`}.`,
    'Do not ask again what an open ask already asks. Drop note items the person has not engaged with.',
    '',
    checkpoint.digest,
  ].join('\n');
}

/**
 * Files a checkpoint leaves outside the repo (§5.7, §22.9): the digest, for people and the future
 * wiki, and `tasks.json`, the whole tree in a stable order so snapshots diff well.
 */
export async function writeCheckpointFiles(
  core: Core,
  home: string,
  workspace: string,
  checkpoint: Checkpoint,
): Promise<string[]> {
  const ws = `${basename(workspace)}-${createHash('sha256').update(workspace).digest('hex').slice(0, 8)}`;
  const dir = join(home, 'snapshots', ws);
  const cps = join(dir, 'checkpoints');
  await mkdir(cps, { recursive: true, mode: 0o700 });
  const digestPath = join(cps, `${checkpoint.createdAt.replaceAll(':', '-')}.md`);
  await writeFile(digestPath, checkpoint.digest, { mode: 0o600 });
  const tree = core.query.tasks.tree({ depth: 32, includeArchived: true });
  const nodes = [...tree.nodes].sort((a, b) => a.id.localeCompare(b.id));
  const tasksPath = join(dir, 'tasks.json');
  await writeFile(tasksPath, `${JSON.stringify({ nodes, deps: tree.deps }, null, 2)}\n`, {
    mode: 0o600,
  });
  return [digestPath, tasksPath];
}
