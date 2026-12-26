// The fake GitHub's state file: what the test says GitHub currently shows.
import { mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { z } from 'zod';

/** A comment on a line of the code, as part of a review. */
const InlineSchema = z.object({
  path: z.string(),
  line: z.number().nullable().default(null),
  body: z.string(),
  reply: z.boolean().default(false),
  id: z.number().optional(),
  /** The comment that its thread began with, for a reply. */
  thread: z.number().optional(),
});
export const CommentSchema = z.object({
  id: z.number(),
  author: z.string(),
  association: z.string().default('NONE'),
  body: z.string(),
  review: z.string().optional(),
  /** Whether its author can push; left out, their association decides. */
  canPush: z.boolean().optional(),
  /** When it was written (ISO); left out, the answer has no date. */
  at: z.string().optional(),
  inline: z.array(InlineSchema).default([]),
});
export const FakePrSchema = z.object({
  repo: z.string(),
  number: z.number(),
  author: z.string().optional(),
  state: z.enum(['OPEN', 'MERGED', 'CLOSED']).default('OPEN'),
  headSha: z.string().default('0000000aaaa'),
  /** When its newest commit was made. */
  headAt: z.string().default('2026-01-01T00:00:00Z'),
  /** When that was pushed; left out, GitHub does not tell. */
  pushedAt: z.string().optional(),
  /** What its newest commit was made on; two for a merge. */
  parents: z.array(z.string()).default([]),
  /** Commits it was at before, and when each was made and pushed. */
  earlier: z
    .array(z.object({ sha: z.string(), at: z.string(), parents: z.array(z.string()).default([]) }))
    .default([]),
  /** What merging it made on the base. */
  mergeSha: z.string().nullable().default(null),
  headRef: z.string().default('feature'),
  baseRef: z.string().default('main'),
  draft: z.boolean().default(false),
  title: z.string().optional(),
  text: z.string().default(''),
  /** What `gh pr diff` prints. */
  diff: z.string().default(''),
  checks: z.string().nullable().default(null),
  mergeable: z.string().default('MERGEABLE'),
  reviewDecision: z.string().nullable().default(null),
  comments: z.array(CommentSchema).default([]),
});
export type FakePr = z.input<typeof FakePrSchema>;
export const StateSchema = z.object({
  viewer: z.string(),
  prs: z.array(FakePrSchema),
  /** Repositories the login cannot see: deleted, or no access any more. */
  gone: z.array(z.string()).default([]),
  /** What the repository of `FAKE_GH_REPO` is called now: its old name is still understood. */
  renamed: z.string().optional(),
});

/** All of it at once: a `gh` of the daemon reads the file while the test or another `gh` writes it. */
export function writeState(file: string, state: unknown): void {
  const next = `${file}.${String(process.pid)}`;
  writeFileSync(next, JSON.stringify(state));
  renameSync(next, file);
}

/** A `gh` that was killed leaves its lock behind. */
const LEFT_BEHIND_MS = 3000;

/** Reads and writes the state with nobody in between: GitHub loses no change of two made at once. */
export function locked<T>(file: string, change: () => T): T {
  const lock = `${file}.lock`;
  const end = Date.now() + LEFT_BEHIND_MS;
  for (;;) {
    try {
      mkdirSync(lock);
      break;
    } catch (e) {
      if (!(e instanceof Error && 'code' in e && e.code === 'EEXIST')) throw e;
      if (Date.now() > end) break;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5);
    }
  }
  try {
    return change();
  } finally {
    rmSync(lock, { recursive: true, force: true });
  }
}
