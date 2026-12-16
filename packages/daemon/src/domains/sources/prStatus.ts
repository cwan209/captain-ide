import type { PrStatus, ResultOf, Source } from '@captain/protocol';
import { z } from 'zod';

/**
 * `source.pr`: a PR's state from the github-pr snapshots the daemon already polls. Agents read it
 * here because their sandbox has no network: a `gh pr view` of their own fails, and a model that
 * then guesses reports a merged PR as a draft.
 */

/** `owner/repo#12`, `https://github.com/owner/repo/pull/12[/files…]` → `owner/repo#12`. */
export function prKeyOf(input: string): string | null {
  const s = input.trim();
  const ref = /^([\w.-]+\/[\w.-]+)#(\d+)$/.exec(s);
  if (ref) return `${ref[1] ?? ''}#${ref[2] ?? ''}`;
  const url = /^https?:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)(?:[/?#].*)?$/.exec(s);
  return url ? `${url[1] ?? ''}#${url[2] ?? ''}` : null;
}

// The snapshot is the github-pr kind's PrItem; read only enum-like fields (it also holds untrusted
// title and comment text, which must not leak into a result agents read unfenced).
const SnapshotSchema = z.object({
  state: z.enum(['OPEN', 'MERGED', 'CLOSED']),
  draft: z.boolean().catch(false),
  checks: z.string().nullable().catch(null),
  reviewDecision: z.string().nullable().catch(null),
  mergeable: z.string().catch('UNKNOWN'),
  headSha: z.string().catch(''),
});

export function prStatusOf(snapshot: unknown): PrStatus | null {
  const r = SnapshotSchema.safeParse(snapshot);
  if (!r.success) return null;
  const s = r.data;
  return {
    state: s.state,
    draft: s.draft,
    checks: s.checks,
    review: s.reviewDecision,
    mergeable: s.mergeable,
    headSha: s.headSha,
  };
}

export interface PrSighting {
  source: Source;
  polledAt: string;
  snapshot: unknown;
}

/** Picks the freshest sighting and words it so a small model can't misread it. */
export function prResult(
  key: string,
  seen: readonly PrSighting[],
  now: string,
): ResultOf<'source.pr'> {
  const best = [...seen].sort((a, b) => b.polledAt.localeCompare(a.polledAt))[0];
  const status = best === undefined ? null : prStatusOf(best.snapshot);
  if (best === undefined || status === null) {
    return {
      key,
      found: false,
      source: null,
      polledAt: null,
      sourceState: null,
      sourceError: null,
      status: null,
      summary:
        `No github-pr source follows ${key}, so Captain has no data on it. ` +
        'Say you do not know its state; do not guess. A source can follow it: ' +
        `capi source add <name> --kind github-pr --config '{"mine":false,"prs":["${key}"]}', then capi source poll <name>.`,
    };
  }
  const age = ageText(best.polledAt, now);
  const failing = best.source.state !== 'ok';
  const summary = [
    `${key} is ${describe(status)} as of ${best.polledAt} (${age} ago, source ${best.source.name}).`,
    failing
      ? `The source's recent polls failed (${best.source.lastError ?? best.source.state}), so this may be out of date; say so.`
      : `For a fresher answer: capi source poll ${best.source.name}, then ask again.`,
  ].join(' ');
  return {
    key,
    found: true,
    source: best.source.name,
    polledAt: best.polledAt,
    sourceState: best.source.state,
    sourceError: best.source.lastError,
    status,
    summary,
  };
}

function describe(s: PrStatus): string {
  if (s.state === 'MERGED') return 'merged';
  if (s.state === 'CLOSED') return 'closed without merging';
  const parts = [s.draft ? 'open, draft' : 'open, ready for review'];
  if (s.checks !== null) parts.push(`CI ${s.checks}`);
  if (s.review !== null) parts.push(`review ${s.review}`);
  if (s.mergeable === 'CONFLICTING') parts.push('has merge conflicts');
  return parts.join(', ');
}

function ageText(at: string, now: string): string {
  const sec = Math.max(0, Math.round((Date.parse(now) - Date.parse(at)) / 1000));
  if (!Number.isFinite(sec)) return 'unknown time';
  if (sec < 90) return `${sec} s`;
  if (sec < 90 * 60) return `${Math.round(sec / 60)} min`;
  return `${Math.round(sec / 3600)} h`;
}
