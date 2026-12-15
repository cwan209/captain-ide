import type { ScreenProbe } from '../types.ts';

/**
 * Screen reading for the pty fallback. Wrong answers here are asymmetric: a false "at prompt" can
 * type into a permission or trust dialog and approve something, a false "not at prompt" only raises
 * an ask. So every check leans towards "no".
 */

/** Text that means a dialog or selector is open, whatever else the screen shows. */
const DIALOG_PATTERNS: readonly RegExp[] = [
  /do you want to/i,
  /trust (the files in )?this folder/i,
  /\bno, exit\b/i,
  /^\s*[❯>]?\s*\d\.\s+(yes|no)\b/im,
  /esc to cancel/i,
  /enter to (confirm|select)/i,
];

const TRUST_PATTERN = /trust (the files in )?this folder/i;

/** The prompt marker, optionally inside a box border, with nothing typed before the cursor. */
const EMPTY_PROMPT_BEFORE_CURSOR = /^\s*[│|]?\s*[>❯]\s?$/;

export function hasDialog(screen: ScreenProbe): boolean {
  const text = screen.lines.join('\n');
  return DIALOG_PATTERNS.some((re) => re.test(text));
}

export function isTrustDialog(screen: ScreenProbe): boolean {
  return TRUST_PATTERN.test(screen.lines.join('\n'));
}

/**
 * At an empty input prompt: the cursor's line holds only the prompt marker before the cursor
 * (placeholder hints after the cursor are fine) and no dialog is on screen.
 */
export function isAtInputPrompt(screen: ScreenProbe): boolean {
  if (hasDialog(screen)) return false;
  const line = screen.lines[screen.cursor.row];
  if (line === undefined) return false;
  return EMPTY_PROMPT_BEFORE_CURSOR.test(line.slice(0, screen.cursor.col));
}
