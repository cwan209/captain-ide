/**
 * What a permission card shows (#131). A one-line summary alone ("Write: /repo/a.ts") hides what is
 * being approved, so the body carries the command, the content to write or the edit as a diff,
 * capped so a large write can't flood the card. The text is agent-written: data, never markup.
 */

/** Room for a screenful of diff; past it the card says how much was left out. */
export const MAX_APPROVAL_CONTENT = 4000;

/**
 * Put in front of the summary line, not on a line of its own: lists that show one line per ask
 * (TUI Home, notifications) must still show it.
 */
export const OUTSIDE_SANDBOX_MARK = '⚠ OUTSIDE SANDBOX · ';

function asRecord(v: unknown): Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : {};
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' ? v : undefined;
}

function prefixed(text: string, mark: string): string {
  return text
    .split('\n')
    .map((l) => `${mark}${l}`)
    .join('\n');
}

function editDiff(oldText: string, newText: string): string {
  return [prefixed(oldText, '- '), prefixed(newText, '+ ')].join('\n');
}

function cap(text: string): string {
  if (text.length <= MAX_APPROVAL_CONTENT) return text;
  const rest = text.length - MAX_APPROVAL_CONTENT;
  return `${text.slice(0, MAX_APPROVAL_CONTENT)}\n… (${rest} more characters not shown)`;
}

/**
 * Bash asks to leave its sandbox by setting `dangerouslyDisableSandbox` on the retry, after the
 * sandbox stopped the first try (allowUnsandboxedCommands, see sandbox.ts).
 */
export function isOutsideSandbox(tool: string, input: unknown): boolean {
  return tool === 'Bash' && asRecord(input)['dangerouslyDisableSandbox'] === true;
}

/** The part of a call the person needs to judge it, or '' when the summary already says it all. */
export function approvalContent(tool: string, input: unknown): string {
  const inp = asRecord(input);
  switch (tool) {
    case 'Bash': {
      const command = str(inp['command']) ?? '';
      const why = str(inp['description']);
      return [command, why === undefined ? '' : `(${why})`].filter((s) => s !== '').join('\n');
    }
    case 'Write':
      return str(inp['content']) ?? '';
    case 'Edit':
      return editDiff(str(inp['old_string']) ?? '', str(inp['new_string']) ?? '');
    case 'MultiEdit': {
      const edits = Array.isArray(inp['edits']) ? inp['edits'] : [];
      return edits
        .map((e) => {
          const r = asRecord(e);
          return editDiff(str(r['old_string']) ?? '', str(r['new_string']) ?? '');
        })
        .join('\n…\n');
    }
    case 'NotebookEdit':
      return str(inp['new_source']) ?? '';
    default:
      return input === undefined ? '' : JSON.stringify(input, null, 2);
  }
}

/**
 * The card body: the summary line (marked when the call leaves the sandbox), then the content,
 * unless the summary already shows all of it, as for a short one-line command.
 */
export function approvalBody(tool: string, input: unknown, summary: string): string {
  // A trailing newline would only show as an empty last line (and a misleading `…` when folded).
  const content = cap(approvalContent(tool, input).replace(/\n+$/, ''));
  const lines = [isOutsideSandbox(tool, input) ? `${OUTSIDE_SANDBOX_MARK}${summary}` : summary];
  if (content !== '' && !summary.endsWith(`: ${content}`)) lines.push('', content);
  return lines.join('\n');
}
