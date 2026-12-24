// Exploratory TQ80 and TQ81 (12/24): cancelling a part of a plan leaves what is in it "todo". The
// plan then stood still for good, and so did a task of another part that waited for one in it.
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable } from '../../harness.ts';
import {
  approve,
  approvedTree,
  child,
  finish,
  live,
  liveWorld,
  node,
  setIntent,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('a cancelled part of a plan', { timeout: 120_000 }, () => {
  test('holds up neither the plan nor what waited for it', async () => {
    const w = await liveWorld(3, { CAPTAIN_AUTO_VERIFY: '1' });
    const { root, kids } = await approvedTree(w, ['kept', 'dropped']);
    const [kept, dropped] = [kids['kept']?.id ?? '', kids['dropped']?.id ?? ''];
    const inside = await child(w, dropped, 'inside');
    const after = await child(w, kept, 'after');
    await w.capJson`task block ${inside.id} ${after.id}`;
    await approve(w, root);
    await until('the first to work', () => working(w, inside.id));
    expect(await workers(w, after.id)).toHaveLength(0);

    await setIntent(w, dropped, 'cancelled');
    await until('its worker to stop', async () =>
      (await workers(w, inside.id)).every((r) => !live(r)),
    );
    await until('the other to work', () => working(w, after.id));
    await finish(w, after.id);
    await until('the plan to pass', async () => (await node(w, root.id)).intent === 'done');
    expect((await node(w, inside.id)).intent).toBe('todo');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
