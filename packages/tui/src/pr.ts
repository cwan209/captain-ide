import { z } from 'zod';

/**
 * A PR's state for its Links row, read from a github-pr source's snapshot. The snapshot is untrusted
 * (people outside Captain write PRs, §14.6): only enum-like fields are read, never title or bodies.
 */
export interface PrStatus {
  /** The source that follows this PR; `u` polls it. */
  source: string;
  state: 'OPEN' | 'MERGED' | 'CLOSED';
  draft: boolean;
  checks: string | null;
  review: string | null;
  mergeable: string;
}

const SnapshotSchema = z.object({
  state: z.enum(['OPEN', 'MERGED', 'CLOSED']).catch('OPEN'),
  draft: z.boolean().catch(false),
  checks: z.string().nullable().catch(null),
  reviewDecision: z.string().nullable().catch(null),
  mergeable: z.string().catch('UNKNOWN'),
});

export function parsePr(source: string, snapshot: unknown): PrStatus | null {
  const r = SnapshotSchema.safeParse(snapshot);
  if (!r.success) return null;
  const s = r.data;
  return {
    source,
    state: s.state,
    draft: s.draft,
    checks: s.checks,
    review: s.reviewDecision,
    mergeable: s.mergeable,
  };
}

/** `https://github.com/o/r/pull/12` → `o/r#12`, the github-pr source's item key. */
export function prKey(url: string): string | null {
  const m = /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)/.exec(url);
  return m ? `${m[1] ?? ''}#${m[2] ?? ''}` : null;
}

/** One short status for the row's right edge: the thing to act on first. */
export function prStatusText(s: PrStatus | null | undefined): string {
  if (s === undefined) return '…';
  if (s === null) return '没在跟';
  if (s.state === 'MERGED') return '已合并';
  if (s.state === 'CLOSED') return '已关闭';
  const parts: string[] = [];
  if (s.checks === 'FAILURE' || s.checks === 'ERROR') parts.push('❌ CI');
  else if (s.checks === 'PENDING' || s.checks === 'EXPECTED') parts.push('⏳ CI');
  if (s.mergeable === 'CONFLICTING') parts.push('冲突');
  if (s.review === 'CHANGES_REQUESTED') parts.push('要改');
  if (parts.length > 0) return parts.join(' ');
  if (s.draft) return '草稿';
  if (s.review === 'APPROVED') return s.checks === 'SUCCESS' ? '✅ 可合并' : '已批准';
  if (s.checks === 'SUCCESS') return '✅ CI';
  return '待 review';
}
