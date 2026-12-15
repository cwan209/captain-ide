import type { AgentEvent } from '@captain/protocol';

type ToolCall = Extract<AgentEvent, { t: 'tool_call' }>;
type Ref = NonNullable<ToolCall['refs']>[number];

const MAX_SUMMARY = 160;

function asRecord(v: unknown): Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : {};
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v !== '' ? v : undefined;
}

function oneLine(s: string): string {
  const first = s.split('\n', 1)[0] ?? '';
  const flat = first.replaceAll(/\s+/g, ' ').trim();
  return flat.length > MAX_SUMMARY ? `${flat.slice(0, MAX_SUMMARY - 1)}…` : flat;
}

/** Text a tool returned, from the shapes Claude uses (string, {stdout}, {content}, [{text}]). */
function responseText(resp: unknown): string {
  if (typeof resp === 'string') return resp;
  const r = asRecord(resp);
  const parts = [str(r['stdout']), str(r['output']), str(r['content']), str(r['result'])];
  if (Array.isArray(resp)) for (const item of resp) parts.push(str(asRecord(item)['text']));
  return parts.filter((p) => p !== undefined).join('\n');
}

const PR_URL = /https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+/g;

/** "Bash: gh pr create → owner/repo#12", "Edit: src/a.ts". Agent output is data, kept to one line. */
export function summarizeTool(
  name: string,
  input: unknown,
  response: unknown,
): { summary: string; ok?: boolean; refs?: Ref[] } {
  const inp = asRecord(input);
  const resp = asRecord(response);
  let subject =
    str(inp['command']) ??
    str(inp['file_path']) ??
    str(inp['path']) ??
    str(inp['pattern']) ??
    str(inp['url']) ??
    str(inp['description']);
  const refs: Ref[] = [];

  const text = responseText(response);
  for (const url of new Set(text.match(PR_URL) ?? [])) {
    refs.push({ kind: 'pr', value: url });
  }
  const file = str(inp['file_path']);
  if (file !== undefined && (name === 'Edit' || name === 'Write' || name === 'MultiEdit')) {
    refs.push({ kind: 'file', value: file });
  }
  const firstPr = refs.find((r) => r.kind === 'pr');
  if (subject !== undefined && firstPr !== undefined) {
    subject = `${oneLine(subject)} → ${firstPr.value.replace('https://github.com/', '').replace('/pull/', '#')}`;
  }

  // Claude sends PostToolUse only for calls that succeeded (failures go to PostToolUseFailure), and
  // most tools carry no success flag (Edit has none), so only an explicit error marker means failed.
  // A call with no response at all (PermissionRequest) has no outcome yet.
  const ok =
    response === undefined
      ? undefined
      : !(resp['is_error'] === true || resp['success'] === false || resp['interrupted'] === true);

  return {
    summary: subject === undefined ? name : `${name}: ${oneLine(subject)}`,
    ...(ok === undefined ? {} : { ok }),
    ...(refs.length === 0 ? {} : { refs }),
  };
}

/** "Bash: ls x — failed: Exit code 1". Claude sends a failed call as PostToolUseFailure, never PostToolUse. */
export function summarizeToolFailure(
  name: string,
  input: unknown,
  error: string,
): { summary: string; ok: false; refs?: Ref[] } {
  const { summary, refs } = summarizeTool(name, input, undefined);
  const why = oneLine(error);
  return {
    summary: why === '' ? `${summary} — failed` : `${summary} — failed: ${why}`,
    ok: false,
    ...(refs === undefined ? {} : { refs }),
  };
}
