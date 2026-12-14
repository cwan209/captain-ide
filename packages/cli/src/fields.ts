import { z } from 'zod';

/** How a CLI token becomes a param value. Derived from the zod schema, never written per method. */
export type ValueKind =
  | { kind: 'string' }
  | { kind: 'number' }
  | { kind: 'boolean' }
  | { kind: 'enum'; options: readonly string[] }
  | { kind: 'array'; element: ValueKind; elementSchema: z.ZodType }
  /** Objects, unions, records, unknown: given as JSON (or a registered shorthand). */
  | { kind: 'json'; schema: z.ZodType };

export interface FieldInfo {
  value: ValueKind;
  optional: boolean;
  nullable: boolean;
  /** The unwrapped schema, used to find nested fields and shorthands. */
  base: z.ZodType;
}

export function describeField(schema: z.ZodType): FieldInfo {
  let s: z.ZodType = schema;
  let optional = false;
  let nullable = false;
  for (;;) {
    if (s instanceof z.ZodOptional) {
      optional = true;
      s = s.unwrap() as z.ZodType;
    } else if (s instanceof z.ZodNullable) {
      nullable = true;
      s = s.unwrap() as z.ZodType;
    } else if (s instanceof z.ZodDefault || s instanceof z.ZodPrefault) {
      optional = true;
      s = s.unwrap() as z.ZodType;
    } else if (s instanceof z.ZodReadonly) {
      s = s.unwrap() as z.ZodType;
    } else if (s instanceof z.ZodPipe) {
      s = s.in as z.ZodType;
    } else {
      break;
    }
  }
  return { value: kindOf(s), optional, nullable, base: s };
}

function kindOf(s: z.ZodType): ValueKind {
  if (s instanceof z.ZodString) return { kind: 'string' };
  if (s instanceof z.ZodNumber) return { kind: 'number' };
  if (s instanceof z.ZodBoolean) return { kind: 'boolean' };
  if (s instanceof z.ZodEnum) return { kind: 'enum', options: s.options.map(String) };
  if (s instanceof z.ZodLiteral) {
    const values = [...s.values].map(String);
    return { kind: 'enum', options: values };
  }
  if (s instanceof z.ZodArray) {
    const el = s.element as z.ZodType;
    const inner = describeField(el);
    return { kind: 'array', element: inner.value, elementSchema: inner.base };
  }
  if (s instanceof z.ZodTemplateLiteral) return { kind: 'string' };
  // `user | captain | leader:r_…` is typed as plain text, not JSON.
  if (s instanceof z.ZodUnion) {
    const kinds = (s.options as z.ZodType[]).map((o) => describeField(o).value.kind);
    if (kinds.every((k) => k === 'string' || k === 'enum')) return { kind: 'string' };
  }
  return { kind: 'json', schema: s };
}

/** The fields of a params schema. Every method's params is a z.object (method-table test). */
export function objectShape(schema: z.ZodType): Readonly<Record<string, z.ZodType>> | null {
  const base = describeField(schema).base;
  return base instanceof z.ZodObject ? base.shape : null;
}

export function typeLabel(v: ValueKind): string {
  switch (v.kind) {
    case 'string':
    case 'number':
    case 'boolean':
      return v.kind;
    case 'enum':
      return v.options.join('|');
    case 'array':
      return `${typeLabel(v.element)}...`;
    case 'json':
      return 'json';
  }
}

export const kebab = (s: string): string => s.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
