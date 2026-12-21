// 1.29.0: an ask can carry two to four suggested answers; the desktop shows a button for each and a
// click answers with that text (Luke 12/21: a card about stuck workers had no clickable choices).
import type { Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('ask options', () => {
  test('capi ask create --options stores them and an option answers the ask', async () => {
    const w = await world();
    const { ask } = await w.capJson<{
      ask: Ask;
    }>`ask create ${'Postgres or SQLite?'} --route-to user --options Postgres --options ${'SQLite, file-based'}`;
    expect(ask.options).toEqual(['Postgres', 'SQLite, file-based']);
    const { ask: answered } = await w.capJson<{
      ask: Ask;
    }>`ask answer ${ask.id} --text ${'SQLite, file-based'}`;
    expect(answered.state).toBe('answered');
    expect(answered.options).toEqual(['Postgres', 'SQLite, file-based']);
  });

  test('one option, or none, is refused or left off', async () => {
    const w = await world();
    const bad = await w.cap`ask create ${'Only one?'} --route-to user --options Yes`;
    expect(bad.code).not.toBe(0);
    const { ask } = await w.capJson<{ ask: Ask }>`ask create ${'No options'} --route-to user`;
    expect(ask.options).toBeUndefined();
  });
});
