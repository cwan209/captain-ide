import { describe, expect, test } from 'vitest';
import { CSP_NONCE_PLACEHOLDER, contentSecurityPolicy, injectNonce } from '../src/csp.ts';
import { hrefFor, parseRoute } from '../src/routes.ts';
import { age, runLabel, runStateTone } from '../src/shared/format.ts';

describe('csp', () => {
  test('is strict: no inline or eval, nothing third-party', () => {
    const csp = contentSecurityPolicy('abcdefghijklmnopqrstuv');
    expect(csp).not.toContain('unsafe-inline');
    expect(csp).not.toContain('unsafe-eval');
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain("script-src 'self'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).not.toMatch(/https?:/);
  });

  test('rejects a nonce that could break out of the header', () => {
    expect(() => contentSecurityPolicy("x'; script-src *")).toThrow();
    expect(() => contentSecurityPolicy('short')).toThrow();
  });

  test('injectNonce fills the placeholder', () => {
    const html = `<meta name="csp-nonce" content="${CSP_NONCE_PLACEHOLDER}">`;
    expect(injectNonce(html, 'n0nce')).toBe('<meta name="csp-nonce" content="n0nce">');
  });
});

describe('routes', () => {
  test('round-trip', () => {
    const r = { page: 'task', taskId: 't_019b1c2e000070008000000100000001' } as const;
    expect(parseRoute(hrefFor(r))).toEqual(r);
    expect(parseRoute('#/')).toEqual({ page: 'home' });
    expect(parseRoute(hrefFor({ page: 'connectors' }))).toEqual({ page: 'connectors' });
    const wiki = { page: 'wiki', pageId: 'w_019b1c2e000070008000000100000001' } as const;
    expect(parseRoute(hrefFor(wiki))).toEqual(wiki);
    expect(parseRoute('#/wiki')).toEqual({ page: 'wiki', pageId: null });
  });

  test('anything unexpected falls back to home', () => {
    expect(parseRoute('#/task/<script>')).toEqual({ page: 'home' });
    expect(parseRoute('')).toEqual({ page: 'home' });
  });
});

test('age', () => {
  const now = new Date('2026-12-14T12:00:00Z');
  expect(age('2026-12-14T11:59:50Z', now)).toBe('now');
  expect(age('2026-12-14T11:55:00Z', now)).toBe('5m');
  expect(age('2026-12-14T09:00:00Z', now)).toBe('3h');
  expect(age('2026-12-12T12:00:00Z', now)).toBe('2d');
});

test('a run Captain stopped reads as stopped, not as a failure, unless it never started', () => {
  expect(runLabel({ state: 'killed', lastSignal: 'process:exit' })).toBe('stopped');
  expect(runStateTone({ state: 'killed', lastSignal: 'process:exit' })).toBe('muted');
  expect(runLabel({ state: 'killed', lastSignal: 'spawn_failed' })).toBe('failed to start');
  expect(runStateTone({ state: 'killed', lastSignal: 'spawn_failed' })).toBe('bad');
  expect(runLabel({ state: 'exited', lastSignal: null })).toBe('exited');
});
