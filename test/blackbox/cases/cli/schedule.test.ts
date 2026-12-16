// Batches and critical path (#98, §5.2, §13) as a caller of `capi task tree` sees them.
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Node {
  id: string;
  title: string;
  wave: number | null;
  onCriticalPath: boolean;
}

async function tree(w: World): Promise<Record<string, Pick<Node, 'wave' | 'onCriticalPath'>>> {
  // Without a root, the tree lists top-level tasks only, so read each top-level task's subtree.
  const { nodes: tops } = await w.capJson<{ nodes: Node[] }>`task tree`;
  const nodes: Node[] = [];
  for (const top of tops) {
    nodes.push(...(await w.capJson<{ nodes: Node[] }>`task tree ${top.id}`).nodes);
  }
  return Object.fromEntries(
    nodes.map((n) => [n.title, { wave: n.wave, onCriticalPath: n.onCriticalPath }]),
  );
}

describe.skipIf(!realDaemonAvailable())('task tree: batches and critical path', () => {
  test('a diamond, and a blocked parent holding back its subtree', async () => {
    const w = await world();
    const make = async (title: string, parent?: string, size = 'M') => {
      const { task } =
        parent === undefined
          ? await w.capJson<{ task: { id: string } }>`task new ${title} --size ${size}`
          : await w.capJson<{
              task: { id: string };
            }>`task new ${title} --size ${size} --parent ${parent}`;
      return task.id;
    };
    const root = await make('root');
    const a = await make('a', root, 'S');
    const b = await make('b', root, 'L');
    const c = await make('c', root, 'S');
    const d = await make('d', root, 'S');
    const later = await make('later');
    await make('l1', later, 'S');
    for (const [x, y] of [
      [a, b],
      [a, c],
      [b, d],
      [c, d],
      [root, later],
    ] as const) {
      await w.capJson`task block ${x} ${y}`;
    }

    expect(await tree(w)).toEqual({
      root: { wave: 0, onCriticalPath: true },
      a: { wave: 0, onCriticalPath: true },
      b: { wave: 1, onCriticalPath: true },
      c: { wave: 1, onCriticalPath: false },
      d: { wave: 2, onCriticalPath: true },
      later: { wave: 3, onCriticalPath: true },
      l1: { wave: 3, onCriticalPath: true },
    });

    // Finishing the heavy branch moves the path to the light one.
    for (const intent of ['verify', 'done']) {
      const { task } = await w.capJson<{ task: { version: number } }>`task get ${b}`;
      await w.capJson`task set ${b} --intent ${intent} --expect-version ${task.version}`;
    }
    const after = await tree(w);
    expect(after['b']).toEqual({ wave: 1, onCriticalPath: false });
    expect(after['c']).toEqual({ wave: 1, onCriticalPath: true });
  });
});
