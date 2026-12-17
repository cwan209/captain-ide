import { describe, expect, test } from 'vitest';
import { nextStep, printResult } from '../src/output.ts';

describe('nextStep (#194)', () => {
  test('ask create points at capi wait on the new ask', () => {
    const id = `a_${'1a2b3c4d'.repeat(4)}`;
    expect(nextStep('ask.create', { ask: { id } })).toContain(
      'capi wait --any a_1a2b3c4d:answered,dismissed --timeout 90s',
    );
  });

  test('nothing for other methods or a result without an ask', () => {
    expect(nextStep('ask.list', { items: [] })).toBeNull();
    expect(nextStep('ask.create', null)).toBeNull();
    expect(nextStep('ask.create', { ask: { id: 1 } })).toBeNull();
  });
});

describe('printResult --fields (#194)', () => {
  test('arrays whose objects have none of the fields stay whole', () => {
    let text = '';
    const out = { stdout: (t: string) => (text += t), stderr: () => undefined };
    const data = {
      nodes: [{ id: 't1', title: 'A', state: 'done' }],
      deps: [{ blocker: 't1', blocked: 't2' }],
    };
    printResult(out, data, true, ['title']);
    expect(JSON.parse(text)).toEqual({
      ok: true,
      data: { nodes: [{ title: 'A' }], deps: [{ blocker: 't1', blocked: 't2' }] },
    });
  });
});
