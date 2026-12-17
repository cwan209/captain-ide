import { CaptainError, type MethodDef } from '@captain/protocol';
import { describeField, type FieldInfo, kebab, objectShape, type ValueKind } from './fields.ts';
import { shorthandFor } from './shorthand.ts';

/** Flags every command understands; they are not method params. */
export interface GlobalOpts {
  json: boolean;
  help: boolean;
  dryRun: boolean;
  yes: boolean;
  idempotencyKey?: string;
  /** Raw JSON params, merged under the flags (`capi call`, and an escape hatch everywhere). */
  params?: string;
  /** Keep only these fields of listed objects in the output. */
  fields?: string[];
}

export interface Files {
  readFile(path: string): string;
  readStdin(): string;
}

/** One `--name` the command accepts, and where its value goes. */
export interface Flag {
  name: string;
  /** [param] or [param, nestedField]: nested object params expose their fields as flags. */
  target: readonly string[];
  field: FieldInfo;
  /** `--timeout 90s` for `timeoutMs`. */
  duration?: boolean;
  /** `--brief-file path|-` for `brief`. */
  file?: boolean;
}

export interface CommandSpec {
  positional: readonly { key: string; field: FieldInfo }[];
  flags: ReadonlyMap<string, Flag>;
}

const usage = (message: string, hint?: string): CaptainError =>
  new CaptainError('usage', message, hint);

/**
 * Split off the global flags. They may appear anywhere, so `capi task tree --json` and
 * `capi --json task tree` both work. Everything after `--` is left alone.
 */
export function extractGlobals(
  argv: readonly string[],
  env: Readonly<Record<string, string | undefined>>,
): { globals: GlobalOpts; rest: string[] } {
  // Agents get CAP_OUTPUT=json from the daemon (§10.3), so they always see the envelope.
  const globals: GlobalOpts = {
    json: env['CAP_OUTPUT'] === 'json',
    help: false,
    dryRun: false,
    yes: false,
  };
  const rest: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const tok = argv[i] ?? '';
    if (tok === '--') {
      rest.push(...argv.slice(i));
      break;
    }
    const [name, inline] = splitFlag(tok);
    const value = (): string => {
      if (inline !== undefined) return inline;
      const next = argv[i + 1];
      if (next === undefined) throw usage(`${name} needs a value`);
      i++;
      return next;
    };
    switch (name) {
      case '--json':
        globals.json = true;
        break;
      case '--help':
      case '-h':
        globals.help = true;
        break;
      case '--dry-run':
        globals.dryRun = true;
        break;
      case '--yes':
      case '-y':
        globals.yes = true;
        break;
      case '--idempotency-key':
        globals.idempotencyKey = value();
        break;
      case '--params':
        globals.params = value();
        break;
      case '--fields':
        globals.fields = value()
          .split(',')
          .map((f) => f.trim())
          .filter(Boolean);
        break;
      default:
        rest.push(tok);
    }
  }
  return { globals, rest };
}

function splitFlag(tok: string): [string, string | undefined] {
  if (!tok.startsWith('--')) return [tok, undefined];
  const eq = tok.indexOf('=');
  return eq < 0 ? [tok, undefined] : [tok.slice(0, eq), tok.slice(eq + 1)];
}

/** Derive positional params and flags from the params schema plus the method's CLI annotations. */
export function commandSpec(method: MethodDef): CommandSpec {
  const shape = objectShape(method.params) ?? {};
  const flags = new Map<string, Flag>();
  const add = (flag: Flag): void => {
    if (!flags.has(flag.name)) flags.set(flag.name, flag);
  };

  for (const [key, schema] of Object.entries(shape)) {
    const field = describeField(schema);
    add({ name: kebab(key), target: [key], field });
    if (field.value.kind === 'number' && key.endsWith('Ms') && key.length > 2) {
      add({ name: kebab(key.slice(0, -2)), target: [key], field, duration: true });
    }
  }
  for (const key of method.cli.fileArgs ?? []) {
    const schema = shape[key];
    if (schema)
      add({ name: `${kebab(key)}-file`, target: [key], field: describeField(schema), file: true });
  }
  for (const [alias, key] of Object.entries(method.cli.aliases ?? {})) {
    const target = flags.get(kebab(key));
    if (target) add({ ...target, name: kebab(alias) });
  }
  // One level of nesting: `capi task set t_1 --intent verify` fills patch.intent. A nested name that
  // collides with a top-level one is reachable only through JSON (`--patch '{...}'`).
  for (const [key, schema] of Object.entries(shape)) {
    const nested = objectShape(schema);
    if (!nested) continue;
    for (const [sub, subSchema] of Object.entries(nested)) {
      add({ name: kebab(sub), target: [key, sub], field: describeField(subSchema) });
    }
  }

  const positional = (method.cli.positional ?? []).map((k) => {
    const key = String(k);
    const schema = shape[key];
    if (!schema) throw new Error(`${method.name}: positional "${key}" is not a param`);
    return { key, field: describeField(schema) };
  });
  return { positional, flags };
}

/**
 * Turn command-line words into params. Only shapes the input; the method's zod schema validates it
 * afterwards, so error messages about values come from one place.
 */
export function parseParams(
  method: MethodDef,
  words: readonly string[],
  globals: GlobalOpts,
  files: Files,
): Record<string, unknown> {
  const spec = commandSpec(method);
  const params: Record<string, unknown> =
    globals.params === undefined ? {} : parseJsonParams(globals.params);
  const positional: string[] = [];

  for (let i = 0; i < words.length; i++) {
    const tok = words[i] ?? '';
    if (tok === '--') {
      positional.push(...words.slice(i + 1));
      break;
    }
    if (!tok.startsWith('--') || tok === '--') {
      positional.push(tok);
      continue;
    }
    const [rawName, inline] = splitFlag(tok);
    const name = rawName.slice(2);
    let negated = false;
    let flag = spec.flags.get(name);
    if (!flag && name.startsWith('no-')) {
      const pos = spec.flags.get(name.slice(3));
      if (pos?.field.value.kind === 'boolean') {
        flag = pos;
        negated = true;
      }
    }
    if (!flag) throw unknownFlag(method, spec, rawName);

    const v = flag.field.value;
    let value: unknown;
    if (v.kind === 'boolean' && !flag.file) {
      const next = words[i + 1];
      if (inline !== undefined) value = parseBool(inline, rawName);
      else if (!negated && (next === 'true' || next === 'false')) {
        // `--on true` reads as the person meant it; only the literal words, so a positional
        // argument after a bare switch is never taken.
        value = next === 'true';
        i++;
      } else value = !negated;
    } else if (v.kind === 'array' && !flag.file) {
      const tokens: string[] = [];
      if (inline !== undefined) tokens.push(inline);
      else {
        // Greedy: `--any r_1:idle a_2:answered` takes words until the next flag.
        while (i + 1 < words.length && !(words[i + 1] ?? '').startsWith('--')) {
          tokens.push(words[i + 1] ?? '');
          i++;
        }
      }
      if (tokens.length === 0) throw usage(`${rawName} needs at least one value`);
      const prev = getIn(params, flag.target);
      value = [
        ...(Array.isArray(prev) ? (prev as unknown[]) : []),
        ...tokens.flatMap((t) => arrayItems(v, t, rawName)),
      ];
    } else {
      let raw: string;
      if (inline !== undefined) raw = inline;
      else {
        const next = words[i + 1];
        if (next === undefined) throw usage(`${rawName} needs a value`);
        raw = next;
        i++;
      }
      if (flag.file) raw = raw === '-' ? files.readStdin() : readFileOrThrow(files, raw, rawName);
      value = flag.duration ? parseDuration(raw, rawName) : coerce(flag.field, raw, rawName);
    }
    setIn(params, flag.target, value);
  }

  if (positional.length > spec.positional.length) {
    const extra = positional.slice(spec.positional.length).join(' ');
    throw usage(
      `unexpected argument: ${extra}`,
      spec.positional.length === 0
        ? `${method.name} takes no positional arguments; quote text that contains spaces.`
        : `positional: ${spec.positional.map((p) => `<${p.key}>`).join(' ')}; quote text that contains spaces.`,
    );
  }
  positional.forEach((raw, idx) => {
    const p = spec.positional[idx];
    if (p) params[p.key] = coerce(p.field, raw, `<${p.key}>`);
  });
  return params;
}

/** Validate shaped params against the method schema; field errors exit 7 (§10.3). */
export function validateParams(method: MethodDef, params: unknown): unknown {
  const parsed = method.params.safeParse(params);
  if (parsed.success) return parsed.data;
  const issues = parsed.error.issues.map((i) => ({
    path: i.path.map(String).join('.'),
    message: i.message,
  }));
  const first = issues[0];
  const where = first?.path ? `${first.path}: ` : '';
  throw new CaptainError(
    'validation',
    `invalid params for ${method.name}: ${where}${first?.message ?? 'invalid'}`,
    `see \`capi ${(method.cli.path ?? method.name.split('.')).join(' ')} --help\``,
    { issues },
  );
}

function arrayItems(
  v: Extract<ValueKind, { kind: 'array' }>,
  tok: string,
  flag: string,
): unknown[] {
  const shorthand = shorthandFor(v.elementSchema);
  if (shorthand) return [shorthand(tok)];
  switch (v.element.kind) {
    case 'string':
      return [tok];
    case 'number':
    case 'enum':
    case 'boolean':
      return tok
        .split(',')
        .filter(Boolean)
        .map((t) => coerceKind(v.element, t, flag));
    case 'array':
    case 'json': {
      const parsed = parseJson(tok, flag);
      return Array.isArray(parsed) ? parsed : [parsed];
    }
  }
}

function coerce(field: FieldInfo, raw: string, flag: string): unknown {
  if (field.nullable && raw === 'null') return null;
  const shorthand = shorthandFor(field.base);
  if (shorthand) return shorthand(raw);
  return coerceKind(field.value, raw, flag);
}

function coerceKind(v: ValueKind, raw: string, flag: string): unknown {
  switch (v.kind) {
    case 'string':
    case 'enum':
      return raw;
    case 'number': {
      const n = Number(raw);
      if (raw.trim() === '' || !Number.isFinite(n))
        throw usage(`${flag} expects a number, got "${raw}"`);
      return n;
    }
    case 'boolean':
      return parseBool(raw, flag);
    case 'array':
    case 'json':
      return parseJson(raw, flag);
  }
}

function parseBool(raw: string, flag: string): boolean {
  if (raw === 'true' || raw === '1' || raw === 'yes') return true;
  if (raw === 'false' || raw === '0' || raw === 'no') return false;
  throw usage(`${flag} expects true or false, got "${raw}"`);
}

function parseJson(raw: string, flag: string): unknown {
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    throw usage(`${flag} expects JSON`, `e.g. ${flag} '{"key":"value"}'`);
  }
}

function parseJsonParams(raw: string): Record<string, unknown> {
  const v = parseJson(raw, '--params');
  if (typeof v !== 'object' || v === null || Array.isArray(v))
    throw usage('--params expects a JSON object');
  return { ...(v as Record<string, unknown>) };
}

const UNITS: Readonly<Record<string, number>> = { ms: 1, s: 1000, m: 60_000, h: 3_600_000 };

/** `90s`, `5m`, `250ms`, `1h`; a bare number is milliseconds. */
export function parseDuration(raw: string, flag = 'duration'): number {
  const m = /^(\d+(?:\.\d+)?)(ms|s|m|h)?$/.exec(raw.trim());
  if (!m) throw usage(`${flag} expects a duration like 90s, 5m or 250ms, got "${raw}"`);
  return Math.round(Number(m[1]) * (UNITS[m[2] ?? 'ms'] ?? 1));
}

function readFileOrThrow(files: Files, path: string, flag: string): string {
  try {
    return files.readFile(path);
  } catch {
    throw usage(`${flag}: cannot read ${path}`, 'use - to read from stdin');
  }
}

function getIn(obj: Record<string, unknown>, path: readonly string[]): unknown {
  let cur: unknown = obj;
  for (const k of path) {
    if (typeof cur !== 'object' || cur === null) return undefined;
    cur = (cur as Record<string, unknown>)[k];
  }
  return cur;
}

function setIn(obj: Record<string, unknown>, path: readonly string[], value: unknown): void {
  const [head, ...tail] = path;
  if (head === undefined) return;
  if (tail.length === 0) {
    // `--patch '{}' --repo x` and `--repo x --patch '{}'` mean the same: a JSON object flag merges
    // with the nested flags given before it instead of dropping them (Mac mini 12/16).
    const prev = obj[head];
    obj[head] = isPlainObject(prev) && isPlainObject(value) ? { ...prev, ...value } : value;
    return;
  }
  const child = obj[head];
  const next: Record<string, unknown> =
    typeof child === 'object' && child !== null && !Array.isArray(child)
      ? { ...(child as Record<string, unknown>) }
      : {};
  setIn(next, tail, value);
  obj[head] = next;
}

function unknownFlag(method: MethodDef, spec: CommandSpec, name: string): CaptainError {
  const wanted = name.replace(/^--/, '');
  const names = [...spec.flags.keys()];
  const close = names.filter(
    (n) => distance(n, wanted) <= 2 || n.includes(wanted) || wanted.includes(n),
  );
  const hint =
    close.length > 0
      ? `did you mean ${close.map((n) => `--${n}`).join(' or ')}?`
      : `${method.name} accepts: ${names.map((n) => `--${n}`).join(' ') || 'no flags'}`;
  return usage(`unknown option ${name}`, hint);
}

function distance(a: string, b: string): number {
  const d: number[] = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    let prev = d[0] ?? 0;
    d[0] = i;
    for (let j = 1; j <= b.length; j++) {
      const tmp = d[j] ?? 0;
      d[j] = Math.min((d[j] ?? 0) + 1, (d[j - 1] ?? 0) + 1, prev + (a[i - 1] === b[j - 1] ? 0 : 1));
      prev = tmp;
    }
  }
  return d[b.length] ?? 0;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}
