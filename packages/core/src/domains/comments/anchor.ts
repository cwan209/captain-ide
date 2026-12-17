import type { CommentAnchor } from '@captain/protocol';

/** How much text either side of a quote is kept to tell repeats apart. */
export const CONTEXT_CHARS = 32;

/**
 * Find a quote in a field's current text (§5.5). Exact occurrences first, the one whose
 * surroundings best match prefix/suffix; then the same with whitespace runs collapsed, so
 * re-wrapping a paragraph does not orphan its comments. Null when the quote is gone.
 */
export function locate(
  text: string,
  quote: string,
  prefix: string,
  suffix: string,
): CommentAnchor | null {
  if (quote === '') return null;
  const exact = occurrences(text, quote).map((start) => ({ start, end: start + quote.length }));
  const pick = best(text, exact, prefix, suffix);
  if (pick !== null) return pick;

  const norm = collapse(text);
  const q = collapse(quote).text.trim();
  if (q === '') return null;
  const loose = occurrences(norm.text, q).map((s) => ({
    start: norm.map[s] ?? 0,
    end: (norm.map[s + q.length - 1] ?? 0) + 1,
  }));
  return best(text, loose, prefix, suffix);
}

/** Context to store with a new quote at `start`, so a later edit can still tell repeats apart. */
export function contextAt(text: string, anchor: CommentAnchor): { prefix: string; suffix: string } {
  return {
    prefix: text.slice(Math.max(0, anchor.start - CONTEXT_CHARS), anchor.start),
    suffix: text.slice(anchor.end, anchor.end + CONTEXT_CHARS),
  };
}

export function occurrences(text: string, quote: string): number[] {
  const out: number[] = [];
  if (quote === '') return out;
  for (let i = text.indexOf(quote); i !== -1; i = text.indexOf(quote, i + 1)) out.push(i);
  return out;
}

function best(
  text: string,
  cands: CommentAnchor[],
  prefix: string,
  suffix: string,
): CommentAnchor | null {
  let top: CommentAnchor | null = null;
  let topScore = -1;
  for (const c of cands) {
    const score =
      commonSuffix(text.slice(0, c.start), prefix) + commonPrefix(text.slice(c.end), suffix);
    if (score > topScore) {
      top = c;
      topScore = score;
    }
  }
  return top;
}

function commonSuffix(a: string, b: string): number {
  let n = 0;
  while (n < a.length && n < b.length && a[a.length - 1 - n] === b[b.length - 1 - n]) n++;
  return n;
}

function commonPrefix(a: string, b: string): number {
  let n = 0;
  while (n < a.length && n < b.length && a[n] === b[n]) n++;
  return n;
}

/** Whitespace runs → one space; map[i] is the index in the original of collapsed char i. */
function collapse(s: string): { text: string; map: number[] } {
  let text = '';
  const map: number[] = [];
  let inSpace = false;
  for (let i = 0; i < s.length; i++) {
    const ch = s.charAt(i);
    if (/\s/.test(ch)) {
      if (inSpace) continue;
      inSpace = true;
      text += ' ';
    } else {
      inSpace = false;
      text += ch;
    }
    map.push(i);
  }
  return { text, map };
}
