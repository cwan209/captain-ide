import type { Match, MatchTest } from '@captain/protocol';

/** Dotted path into an event: `kind`, `data.repo`, `data.number`. */
export function valueAt(obj: unknown, path: string): unknown {
  let cur: unknown = obj;
  for (const part of path.split('.')) {
    if (typeof cur !== 'object' || cur === null) return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return cur;
}

/** `*` matches any run of characters, `?` one; everything else is literal. */
export function globMatch(pattern: string, value: string): boolean {
  const re = pattern
    .replaceAll(/[.+^${}()|[\]\\]/g, '\\$&')
    .replaceAll('*', '.*')
    .replaceAll('?', '.');
  return new RegExp(`^${re}$`, 's').test(value);
}

function test(t: MatchTest, v: unknown): boolean {
  if ('eq' in t) return v === t.eq;
  if ('in' in t) return t.in.some((x) => x === v);
  if ('glob' in t) return typeof v === 'string' && globMatch(t.glob, v);
  return (v !== undefined && v !== null) === t.exists;
}

/** Pure predicate evaluation (§14.4): every key must hold; `all`/`any` nest. */
export function matches(m: Match, event: unknown): boolean {
  for (const [key, spec] of Object.entries(m)) {
    if (spec === undefined) continue;
    if (key === 'all' && Array.isArray(spec)) {
      if (!spec.every((sub) => matches(sub, event))) return false;
    } else if (key === 'any' && Array.isArray(spec)) {
      if (!spec.some((sub) => matches(sub, event))) return false;
    } else if (!Array.isArray(spec)) {
      if (!test(spec, valueAt(event, key))) return false;
    }
  }
  return true;
}
