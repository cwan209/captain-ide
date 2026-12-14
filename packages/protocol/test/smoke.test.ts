import { expect, test } from 'vitest';
import { PROTOCOL_VERSION } from '../src/index.ts';

test('protocol package loads', () => {
  expect(PROTOCOL_VERSION).toBe('0.0.0');
});
