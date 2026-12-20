// 1.28.0: `system.status` says which model a run gets when its task names none, so the desktop
// plan tree can show it on nodes without a model (desktop acceptance 12/20, line R).
import type { DaemonStatus } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('default model', () => {
  test('status names the default model, as configured', async () => {
    const w = await world({ env: { CAPTAIN_DEFAULT_MODEL: 'sonnet' } });
    const status = await w.capJson<DaemonStatus>`status`;
    expect(status.defaultModel).toBe('sonnet');
  });
});
