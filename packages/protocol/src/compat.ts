import { z } from 'zod';
import { ERROR_EXIT_CODES } from './errors.ts';
import { EVENT_TYPES, EntityKindSchema, EventSchema } from './events.ts';
import { ID_PREFIXES } from './ids.ts';
import { METHODS } from './methods/index.ts';
import { PROTOCOL_VERSION } from './version.ts';
import { ClientFrameSchema, ServerFrameSchema } from './wire/frames.ts';
import { TerminalFrameType } from './wire/terminal.ts';

/**
 * The frozen protocol as data (docs/PROTOCOL.md): everything a client may depend on, with the
 * schemas as JSON Schema. Snapshots of it per version live in packages/protocol/api/; the compat
 * test compares them so a breaking change cannot land as a minor version.
 */
export interface ProtocolSurface {
  version: string;
  methods: Record<string, MethodSurface>;
  events: { types: string[]; entities: string[]; schema: JsonSchema };
  frames: { client: JsonSchema; server: JsonSchema };
  errors: Record<string, number>;
  terminalFrames: Record<string, number>;
  idPrefixes: Record<string, string>;
}

export interface MethodSurface {
  mutates: boolean;
  destructive: boolean;
  perm: Record<string, string>;
  cli: {
    path: string[] | null;
    positional: string[];
    fileArgs: string[];
    aliases: Record<string, string>;
  };
  params: JsonSchema;
  result: JsonSchema;
}

export type JsonSchema = Record<string, unknown>;

/** Hooks for the test daemon; not part of the promise. */
export const TEST_ONLY_METHODS: readonly string[] = ['system.clockAdvance'];

/** Keys that document a schema without constraining it. */
const IGNORED_KEYS = new Set(['$schema', 'description', 'title', 'examples', 'default']);

function schemaOf(schema: z.ZodType, io: 'input' | 'output'): JsonSchema {
  return clean(z.toJSONSchema(schema, { io, unrepresentable: 'any' })) as JsonSchema;
}

/** Drops documentation keys and sorts keys, so a snapshot changes only when a constraint does. */
function clean(v: unknown, names = false): unknown {
  if (Array.isArray(v)) return v.map((x) => clean(x));
  if (typeof v !== 'object' || v === null) return v;
  const out: Record<string, unknown> = {};
  for (const k of Object.keys(v).sort()) {
    // Under properties/$defs the keys are field names: a field may well be called `title`.
    if (!names && IGNORED_KEYS.has(k)) continue;
    out[k] = clean(
      (v as Record<string, unknown>)[k],
      !names && (k === 'properties' || k === '$defs'),
    );
  }
  return out;
}

export function protocolSurface(): ProtocolSurface {
  const methods: Record<string, MethodSurface> = {};
  for (const m of Object.values(METHODS)) {
    if (TEST_ONLY_METHODS.includes(m.name)) continue;
    methods[m.name] = {
      mutates: m.mutates,
      destructive: m.destructive ?? false,
      perm: { ...m.perm },
      cli: {
        path: m.cli.path === undefined ? null : [...m.cli.path],
        positional: [...(m.cli.positional ?? [])],
        fileArgs: [...(m.cli.fileArgs ?? [])],
        aliases: { ...m.cli.aliases },
      },
      params: schemaOf(m.params, 'input'),
      result: schemaOf(m.result, 'output'),
    };
  }
  return {
    version: PROTOCOL_VERSION,
    methods,
    events: {
      types: [...EVENT_TYPES],
      entities: [...EntityKindSchema.options],
      schema: schemaOf(EventSchema, 'output'),
    },
    frames: {
      client: schemaOf(ClientFrameSchema, 'input'),
      server: schemaOf(ServerFrameSchema, 'output'),
    },
    errors: { ...ERROR_EXIT_CODES },
    terminalFrames: { ...TerminalFrameType },
    idPrefixes: { ...ID_PREFIXES },
  };
}

// --- comparison ------------------------------------------------------------------------------

/**
 * `in`: something the daemon reads (params, client frames). The new schema must accept everything
 * the old one did. `out`: something clients read (results, events, server frames). Fields, enum
 * values and union branches may be added; nothing may be removed, retyped, made optional or nullable.
 */
type Dir = 'in' | 'out';

interface Ctx {
  oldRoot: JsonSchema;
  newRoot: JsonSchema;
  seen: Set<string>;
}

/** Every change from `prev` to `next` that breaks a caller written against `prev`. */
export function breakingChanges(prev: ProtocolSurface, next: ProtocolSurface): string[] {
  const out: string[] = [];
  for (const [name, a] of Object.entries(prev.methods)) {
    const b = next.methods[name];
    if (b === undefined) {
      out.push(`${name}: method removed`);
      continue;
    }
    out.push(...methodChanges(name, a, b));
  }
  out.push(...missing('event type', prev.events.types, next.events.types));
  out.push(...missing('entity kind', prev.events.entities, next.events.entities));
  out.push(...schemaChanges('events', prev.events.schema, next.events.schema, 'out'));
  out.push(...schemaChanges('client frames', prev.frames.client, next.frames.client, 'in'));
  out.push(...schemaChanges('server frames', prev.frames.server, next.frames.server, 'out'));
  out.push(...sameValues('error code', prev.errors, next.errors));
  out.push(...sameValues('terminal frame', prev.terminalFrames, next.terminalFrames));
  out.push(...sameValues('id prefix', prev.idPrefixes, next.idPrefixes));
  return out;
}

function methodChanges(name: string, a: MethodSurface, b: MethodSurface): string[] {
  const out: string[] = [];
  if (a.mutates !== b.mutates) out.push(`${name}: mutates changed`);
  if (!a.destructive && b.destructive) out.push(`${name}: became destructive (callers need --yes)`);
  for (const [caller, scope] of Object.entries(a.perm)) {
    const now = b.perm[caller];
    if (now !== scope)
      out.push(`${name}: permission for ${caller} changed ${scope} → ${now ?? 'none'}`);
  }
  if (JSON.stringify(a.cli.path) !== JSON.stringify(b.cli.path)) {
    out.push(`${name}: CLI path changed`);
  }
  a.cli.positional.forEach((p, i) => {
    if (b.cli.positional[i] !== p) out.push(`${name}: CLI positional ${String(i)} changed`);
  });
  out.push(...missing(`${name} file arg`, a.cli.fileArgs, b.cli.fileArgs));
  for (const [alias, target] of Object.entries(a.cli.aliases)) {
    if (b.cli.aliases[alias] !== target) out.push(`${name}: CLI alias --${alias} changed`);
  }
  out.push(...schemaChanges(`${name} params`, a.params, b.params, 'in'));
  out.push(...schemaChanges(`${name} result`, a.result, b.result, 'out'));
  return out;
}

function missing(what: string, prev: readonly string[], next: readonly string[]): string[] {
  return prev.filter((x) => !next.includes(x)).map((x) => `${what} ${x} removed`);
}

function sameValues(
  what: string,
  prev: Record<string, unknown>,
  next: Record<string, unknown>,
): string[] {
  return Object.entries(prev)
    .filter(([k, v]) => next[k] !== v)
    .map(([k]) => `${what} ${k} removed or changed`);
}

function schemaChanges(path: string, a: JsonSchema, b: JsonSchema, dir: Dir): string[] {
  return compare(a, b, dir, path, { oldRoot: a, newRoot: b, seen: new Set() });
}

const isObj = (v: unknown): v is JsonSchema =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

function resolve(s: JsonSchema, root: JsonSchema): JsonSchema {
  const ref = s['$ref'];
  if (typeof ref !== 'string') return s;
  const name = ref.replace('#/$defs/', '');
  const defs = root['$defs'];
  const target = isObj(defs) ? defs[name] : undefined;
  return isObj(target) ? target : {};
}

/** A schema as a list of alternatives: anyOf/oneOf members, or one entry per listed type. */
function branches(s: JsonSchema): JsonSchema[] {
  const union = s['anyOf'] ?? s['oneOf'];
  if (Array.isArray(union)) return union.filter(isObj).flatMap((u) => branches(u));
  const type = s['type'];
  if (Array.isArray(type)) return (type as unknown[]).map((t) => ({ ...s, type: t }));
  return [s];
}

const isNull = (s: JsonSchema) => s['type'] === 'null';

function compare(a0: JsonSchema, b0: JsonSchema, dir: Dir, path: string, ctx: Ctx): string[] {
  const aRef = a0['$ref'];
  const bRef = b0['$ref'];
  if (typeof aRef === 'string' || typeof bRef === 'string') {
    const key = `${String(aRef)}|${String(bRef)}|${dir}`;
    if (ctx.seen.has(key)) return [];
    ctx.seen.add(key);
  }
  const a = resolve(a0, ctx.oldRoot);
  const b = resolve(b0, ctx.newRoot);
  const as = branches(a);
  const bs = branches(b);
  if (as.length > 1 || bs.length > 1) return compareUnion(as, bs, dir, path, ctx);
  return compareOne(as[0] ?? {}, bs[0] ?? {}, dir, path, ctx);
}

function compareUnion(
  as: JsonSchema[],
  bs: JsonSchema[],
  dir: Dir,
  path: string,
  ctx: Ctx,
): string[] {
  const out: string[] = [];
  if (dir === 'out') {
    if (!as.some(isNull) && bs.some(isNull)) out.push(`${path}: became nullable`);
    if (as.length === 1 && bs.filter((s) => !isNull(s)).length > 1) {
      out.push(`${path}: output widened to a union`);
    }
  }
  for (const [i, oldB] of as.entries()) {
    const fits = bs.some((newB) => compare(oldB, newB, dir, path, ctx).length === 0);
    if (!fits) {
      const best = bs.map((newB) => compare(oldB, newB, dir, path, ctx));
      const closest = best.sort((x, y) => x.length - y.length)[0];
      out.push(...(closest ?? [`${path}: alternative ${String(i)} removed`]));
    }
  }
  return out;
}

function valuesOf(s: JsonSchema): unknown[] | null {
  if ('const' in s) return [s['const']];
  const e = s['enum'];
  return Array.isArray(e) ? e : null;
}

const typeOf = (s: JsonSchema): string | null => {
  const t = s['type'];
  return typeof t === 'string' ? t : null;
};

function compareOne(a: JsonSchema, b: JsonSchema, dir: Dir, path: string, ctx: Ctx): string[] {
  const out: string[] = [];
  const ta = typeOf(a);
  const tb = typeOf(b);
  // `{}` accepts anything: fine on the accepting side, a narrowing on the other.
  const wide = dir === 'in' ? b : a;
  const narrow = dir === 'in' ? a : b;
  if (typeOf(wide) === null && valuesOf(wide) === null && wide['$ref'] === undefined) {
    if (Object.keys(wide).length === 0) return out;
  }
  if (ta !== tb) {
    const ok =
      (ta === 'integer' && tb === 'number' && dir === 'in') ||
      (ta === 'number' && tb === 'integer' && dir === 'out');
    if (!ok) return [`${path}: type ${ta ?? 'any'} → ${tb ?? 'any'}`];
  }

  const va = valuesOf(a);
  const vb = valuesOf(b);
  if (va !== null || vb !== null) {
    if (vb === null && dir === 'out') out.push(`${path}: no longer a fixed set of values`);
    if (va === null && dir === 'in') out.push(`${path}: now limited to fixed values`);
    if (va !== null && vb !== null) {
      for (const v of va)
        if (!vb.includes(v)) out.push(`${path}: value ${JSON.stringify(v)} removed`);
    }
  }

  out.push(...bounds(a, b, dir, path));
  for (const key of ['pattern', 'format'] as const) {
    if (narrow[key] !== undefined || wide[key] !== undefined) {
      if (wide[key] !== undefined && wide[key] !== narrow[key]) out.push(`${path}: ${key} changed`);
    }
  }

  if (ta === 'array' || tb === 'array') {
    const ia = a['items'];
    const ib = b['items'];
    if (isObj(ia) && isObj(ib)) out.push(...compare(ia, ib, dir, `${path}[]`, ctx));
  }
  if (ta === 'object' || tb === 'object') out.push(...compareObject(a, b, dir, path, ctx));
  return out;
}

/** Lower bounds may only drop and upper bounds only rise for inputs; the reverse for outputs. */
function bounds(a: JsonSchema, b: JsonSchema, dir: Dir, path: string): string[] {
  const out: string[] = [];
  const lower = ['minimum', 'exclusiveMinimum', 'minLength', 'minItems'];
  const upper = ['maximum', 'exclusiveMaximum', 'maxLength', 'maxItems'];
  for (const key of [...lower, ...upper]) {
    const x = a[key];
    const y = b[key];
    if (x === y) continue;
    const isLower = lower.includes(key);
    const wideSide = dir === 'in' ? y : x;
    const narrowSide = dir === 'in' ? x : y;
    if (typeof wideSide !== 'number') continue;
    if (typeof narrowSide !== 'number') {
      out.push(`${path}: ${key} ${dir === 'in' ? 'added' : 'dropped'}`);
      continue;
    }
    if (isLower ? wideSide > narrowSide : wideSide < narrowSide)
      out.push(`${path}: ${key} tightened`);
  }
  return out;
}

function compareObject(a: JsonSchema, b: JsonSchema, dir: Dir, path: string, ctx: Ctx): string[] {
  const out: string[] = [];
  const pa = isObj(a['properties']) ? a['properties'] : {};
  const pb = isObj(b['properties']) ? b['properties'] : {};
  const ra = Array.isArray(a['required']) ? (a['required'] as string[]) : [];
  const rb = Array.isArray(b['required']) ? (b['required'] as string[]) : [];
  for (const [k, s] of Object.entries(pa)) {
    const t = pb[k];
    if (!isObj(t)) {
      out.push(`${path}.${k}: removed`);
      continue;
    }
    if (isObj(s)) out.push(...compare(s, t, dir, `${path}.${k}`, ctx));
  }
  if (dir === 'in') {
    for (const k of rb) if (!ra.includes(k)) out.push(`${path}.${k}: now required`);
    // Output objects all say additionalProperties:false (zod strips unknown keys); only inputs mean it.
    if (a['additionalProperties'] !== false && b['additionalProperties'] === false) {
      out.push(`${path}: now rejects unknown keys`);
    }
  } else {
    for (const k of ra) if (!rb.includes(k)) out.push(`${path}.${k}: no longer always present`);
  }
  const xa = a['additionalProperties'];
  const xb = b['additionalProperties'];
  if (isObj(xa) && isObj(xb)) out.push(...compare(xa, xb, dir, `${path}{}`, ctx));
  return out;
}

/** Orders `MAJOR.MINOR.PATCH` strings numerically. */
export function compareVersions(a: string, b: string): number {
  const pa = a.split('.').map(Number);
  const pb = b.split('.').map(Number);
  for (let i = 0; i < 3; i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}
