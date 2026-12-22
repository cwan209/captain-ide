import { describe, expect, it } from 'vitest';
import { missing, plan } from './plan.ts';

const red = { ok: false, summary: 'desktop-open', report: 'R' };
const green = { ok: true, summary: '', report: 'R' };
// 03:05 on 23 December in Melbourne.
const NOW = '2026-12-22T16:05:00Z';
const open = { number: 202, created_at: '2026-12-17T16:06:40Z' };

describe('the nightly smoke test issue', () => {
  it('opens on the first red night, naming the person and the local date', () => {
    expect(plan(red, undefined, NOW)).toEqual({
      do: 'open',
      title: 'Nightly smoke test red since 2026-12-23: desktop-open',
      body: '@cwan209 the smoke test of 2026-12-23 is red: desktop-open\n\nR',
    });
  });

  it('says on later nights since when it is red', () => {
    expect(plan(red, open, NOW)).toMatchObject({
      do: 'comment',
      issue: 202,
      title: 'Nightly smoke test red since 2026-12-18: desktop-open',
      close: false,
    });
  });

  it('closes on a green night, and is quiet when nothing was open', () => {
    expect(plan(green, open, NOW)).toMatchObject({ do: 'comment', issue: 202, close: true });
    expect(plan(green, undefined, NOW)).toEqual({ do: 'nothing' });
  });
});

describe('a night without a result', () => {
  const MORNING = '2026-12-22T20:10:00Z';
  it('is red when only the night before reported, or nothing ever did', () => {
    expect(missing(['2026-12-21T19:30:00Z'], MORNING)?.ok).toBe(false);
    expect(missing([], MORNING)?.ok).toBe(false);
  });
  it('is not when tonight reported', () => {
    expect(missing(['2026-12-21T16:05:00Z', NOW], MORNING)).toBeUndefined();
  });
});
