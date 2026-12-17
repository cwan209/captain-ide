import { CaptainError, shortId, type ErrorBody } from '@captain/protocol';

export interface Out {
  stdout(text: string): void;
  stderr(text: string): void;
}

/** JSON envelope (§10.3): `{ok, data}` or `{ok: false, error: {code, message, hint, data}}`. */
export function printResult(
  out: Out,
  data: unknown,
  json: boolean,
  fields?: readonly string[],
): void {
  const shown = fields && fields.length > 0 ? project(data, fields) : data;
  if (json) {
    out.stdout(`${JSON.stringify({ ok: true, data: shown })}\n`);
    return;
  }
  out.stdout(`${human(shown)}\n`);
}

/**
 * What to do next, for a result an agent tends to mishandle: on stderr, so `--json` output stays one
 * envelope. A Haiku worker that had asked a question polled `capi ask list` in a sleep loop (#194).
 */
export function nextStep(method: string, result: unknown): string | null {
  if (method !== 'ask.create' || typeof result !== 'object' || result === null) return null;
  const ask: unknown = 'ask' in result ? result.ask : null;
  if (typeof ask !== 'object' || ask === null || !('id' in ask) || typeof ask.id !== 'string') {
    return null;
  }
  const id = shortId(ask.id);
  return (
    `next: the answer comes to you as a message. To block until then, run ` +
    `\`capi wait --any ${id}:answered,dismissed --timeout 90s\` (exit 8 = timed out: run it again); ` +
    `do not poll \`capi ask list\`.\n`
  );
}

export function printError(out: Out, err: CaptainError, json: boolean): void {
  if (json) {
    // stdout, not stderr: an agent parses one stream and always finds the envelope there.
    out.stdout(`${JSON.stringify({ ok: false, error: err.toBody() })}\n`);
    return;
  }
  const body: ErrorBody = err.toBody();
  let text = `capi: ${body.message} [${body.code}]\n`;
  if (body.hint) text += `  hint: ${body.hint}\n`;
  const issues = issuesOf(body.data);
  for (const i of issues) text += `  - ${i}\n`;
  out.stderr(text);
}

export function toCaptainError(e: unknown): CaptainError {
  if (e instanceof CaptainError) return e;
  const message = e instanceof Error ? e.message : String(e);
  return new CaptainError(
    'internal',
    `capi crashed: ${message}`,
    'this is a bug in capi; please report it',
  );
}

function issuesOf(data: unknown): string[] {
  if (typeof data !== 'object' || data === null || !('issues' in data)) return [];
  const issues = data.issues;
  if (!Array.isArray(issues)) return [];
  return issues.map((i: unknown) => {
    if (typeof i !== 'object' || i === null) return String(i);
    const { path, message } = i as { path?: unknown; message?: unknown };
    return `${typeof path === 'string' && path ? `${path}: ` : ''}${String(message)}`;
  });
}

/**
 * Keep only `fields` on every object inside top-level arrays (items, nodes, events…). An array whose
 * objects have none of the fields is left whole: `task tree --fields title` must not turn `deps`
 * (edges, no title) into rows of empty objects (#194).
 */
function project(data: unknown, fields: readonly string[]): unknown {
  const isObj = (o: unknown): o is Record<string, unknown> =>
    typeof o === 'object' && o !== null && !Array.isArray(o);
  const pick = (o: unknown): unknown =>
    isObj(o) ? Object.fromEntries(fields.filter((f) => f in o).map((f) => [f, o[f]])) : o;
  const pickAll = (a: readonly unknown[]): unknown[] =>
    a.some((o) => isObj(o) && fields.some((f) => f in o)) ? a.map(pick) : [...a];
  if (Array.isArray(data)) return pickAll(data);
  if (!isObj(data)) return data;
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(data)) out[k] = Array.isArray(v) ? pickAll(v) : v;
  return out;
}

/** Readable for a person; agents use --json. Kept dumb on purpose: YAML-like, no colours. */
export function human(value: unknown, indent = ''): string {
  if (value === null || value === undefined) return `${indent}-`;
  if (typeof value === 'string') return `${indent}${value}`;
  if (typeof value !== 'object') return `${indent}${JSON.stringify(value)}`;
  if (Array.isArray(value)) {
    if (value.length === 0) return `${indent}(none)`;
    return value
      .map((v) => {
        const inner = human(v, `${indent}  `).trimStart();
        return `${indent}- ${inner}`;
      })
      .join('\n');
  }
  const entries = Object.entries(value as Record<string, unknown>);
  if (entries.length === 0) return `${indent}(empty)`;
  return entries
    .map(([k, v]) => {
      if (
        typeof v === 'object' &&
        v !== null &&
        (Array.isArray(v) ? v.length > 0 : Object.keys(v).length > 0)
      ) {
        return `${indent}${k}:\n${human(v, `${indent}  `)}`;
      }
      const scalar = typeof v === 'string' && v.includes('\n') ? JSON.stringify(v) : human(v);
      return `${indent}${k}: ${scalar}`;
    })
    .join('\n');
}
