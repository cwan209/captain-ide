import { describe, expect, test } from 'vitest';
import { nextStep } from '../src/output.ts';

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
