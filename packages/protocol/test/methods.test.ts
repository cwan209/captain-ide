import { describe, expect, test } from 'vitest';
import { z } from 'zod';
import { CALLER_KINDS, METHOD_NAMES, METHODS, type MethodDef } from '../src/index.ts';

const all = Object.values(METHODS) as MethodDef[];
/** Called by a run about itself; a person has nothing to send. */
const AGENT_ONLY = new Set([
  'run.heartbeat',
  'run.signal',
  'captain.say',
  'captain.pr',
  'captain.mergeWhenDone',
  'captain.readPr',
  'verdict.record',
  'plan.finding',
  'plan.checked',
]);
const cliPath = (m: MethodDef) => m.cli.path ?? m.name.split('.');

describe('method table', () => {
  test('names are noun.verb in camelCase', () => {
    for (const name of METHOD_NAMES) expect(name).toMatch(/^[a-z]+\.[a-z][A-Za-z]*$/);
  });

  test('every method has a summary, a CLI path, and examples that use that path', () => {
    for (const m of all) {
      expect(m.summary.length, m.name).toBeGreaterThan(10);
      const prefix = `capi ${cliPath(m).join(' ')}`;
      for (const ex of m.cli.examples) expect(ex.startsWith(prefix), `${m.name}: ${ex}`).toBe(true);
    }
  });

  test('CLI paths are unique', () => {
    const paths = all.map((m) => cliPath(m).join(' '));
    expect(new Set(paths).size).toBe(paths.length);
  });

  test('positional, file and alias annotations name real params', () => {
    for (const m of all) {
      expect(m.params, m.name).toBeInstanceOf(z.ZodObject);
      const keys = Object.keys((m.params as z.ZodObject).shape);
      const named = [
        ...(m.cli.positional ?? []),
        ...(m.cli.fileArgs ?? []),
        ...Object.values(m.cli.aliases ?? {}),
      ];
      for (const k of named) expect(keys, `${m.name}.${String(k)}`).toContain(k);
    }
  });

  test('permissions: someone may call it, only known callers, user always may', () => {
    for (const m of all) {
      const callers = Object.keys(m.perm);
      expect(callers.length, m.name).toBeGreaterThan(0);
      for (const c of callers) expect(CALLER_KINDS, `${m.name}: ${c}`).toContain(c);
      if (!AGENT_ONLY.has(m.name)) expect(m.perm.user, m.name).toBe('any');
    }
  });

  test('destructive implies mutates; only the user deletes tasks', () => {
    for (const m of all) if (m.destructive) expect(m.mutates, m.name).toBe(true);
    expect(Object.keys(METHODS['task.delete'].perm)).toEqual(['user']);
  });

  test('external callers never answer asks or approve (§10.4)', () => {
    expect(METHODS['ask.answer'].perm.external).toBeUndefined();
    expect(METHODS['ask.dismiss'].perm.external).toBeUndefined();
  });

  test('params and results convert to JSON Schema (for capi schema)', () => {
    for (const m of all) {
      expect(() => z.toJSONSchema(m.params, { io: 'input' }), `${m.name} params`).not.toThrow();
      expect(() => z.toJSONSchema(m.result), `${m.name} result`).not.toThrow();
    }
  });
});
