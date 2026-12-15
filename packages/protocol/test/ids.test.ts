import { describe, expect, test } from 'vitest';
import {
  createIdGenerator,
  IdRefSchema,
  idMatches,
  kindOf,
  newId,
  RunIdSchema,
  shortId,
  TaskIdSchema,
} from '../src/index.ts';

const seq = (values: number[]) => {
  let i = 0;
  return () => values[Math.min(i++, values.length - 1)] ?? 0;
};

describe('ids', () => {
  test('format is <prefix>_<32 hex> and parses with the matching schema only', () => {
    const t = newId('task');
    expect(t).toMatch(/^t_[0-9a-f]{32}$/);
    expect(TaskIdSchema.safeParse(t).success).toBe(true);
    expect(RunIdSchema.safeParse(t).success).toBe(false);
    expect(newId('commentThread')).toMatch(/^ct_/);
  });

  test('UUIDv7 version and variant bits', () => {
    const hex = newId('run').slice(2);
    expect(hex[12]).toBe('7');
    expect(['8', '9', 'a', 'b']).toContain(hex[16]);
  });

  test('timestamp is the first 48 bits', () => {
    const ms = 1_765_000_000_123;
    const gen = createIdGenerator({ now: () => ms });
    const hex = gen.newId('task').slice(2);
    expect(parseInt(hex.slice(0, 12), 16)).toBe(ms);
  });

  test('strictly increasing within one millisecond and when the clock goes back', () => {
    const gen = createIdGenerator({ now: seq([1000, 1000, 1000, 999, 1000, 1001]) });
    const ids = Array.from({ length: 6 }, () => gen.newId('task'));
    expect([...ids].sort()).toEqual(ids);
    expect(new Set(ids).size).toBe(6);
  });

  test('counter overflow moves to the next millisecond and stays ordered', () => {
    const gen = createIdGenerator({ now: () => 5000 });
    const ids = Array.from({ length: 5000 }, () => gen.newId('run'));
    expect([...ids].sort()).toEqual(ids);
  });

  test('kindOf', () => {
    expect(kindOf(newId('ask'))).toBe('ask');
    expect(kindOf(newId('commentThread'))).toBe('commentThread');
    expect(kindOf('zz_0123')).toBeNull();
    expect(kindOf('nounderscore')).toBeNull();
  });

  test('shortId uses the random tail, so ids from the same moment differ', () => {
    const gen = createIdGenerator({ now: () => 42 });
    const a = gen.newId('task');
    const b = gen.newId('task');
    expect(a.slice(0, 10)).toBe(b.slice(0, 10));
    expect(shortId(a)).toBe(`t_${a.slice(-8)}`);
    expect(shortId(a)).not.toBe(shortId(b));
  });

  test('idMatches accepts a prefix or tail of 4+ hex with the same kind', () => {
    const id = 't_0193a4f2c81b7c3d9e0f112233445566';
    expect(idMatches(id, id)).toBe(true);
    expect(idMatches(id, 't_0193a4')).toBe(true);
    expect(idMatches(id, 't_33445566')).toBe(true);
    expect(idMatches(id, 't_019')).toBe(false);
    expect(idMatches(id, 'r_0193a4')).toBe(false);
    expect(idMatches(id, 't_deadbeef')).toBe(false);
  });

  test('IdRefSchema', () => {
    expect(IdRefSchema.safeParse('t_7f3a').success).toBe(true);
    expect(IdRefSchema.safeParse('t_7f3').success).toBe(false);
    expect(IdRefSchema.safeParse('T_7F3A').success).toBe(false);
  });
});
