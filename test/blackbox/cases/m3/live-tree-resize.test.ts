// Luke 12/26: the leader may split and merge subtasks while the tree is worked on. What is built
// stays the same, the workers at it go on, and the person sees why beside the task.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable } from '../../harness.ts';
import {
  approve,
  approvedTree,
  child,
  finish,
  liveWorld,
  node,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'resizing the subtasks of a running tree',
  { timeout: 120_000 },
  () => {
    test('part of a subtask at work runs beside it, and whoever waited waits for both', async () => {
      const w = await liveWorld(2);
      const { root } = await approvedTree(w, []);
      const list = ['lists orders', 'exports a PDF', 'prints it'].flatMap((c) => [
        '--acceptance',
        c,
      ]);
      const a = (await child(w, root.id, 'Orders', list)).id;
      const mail = (await child(w, root.id, 'Mail')).id;
      await w.capJson`task block ${a} ${mail}`;
      await approve(w, root);
      await until('Orders to work', () => working(w, a));

      const brief = join(w.home, 'brief.md');
      writeFileSync(brief, 'The person gets a file to print.');
      const { task: pdf } = await w.capJson<{
        task: Task;
      }>`task split ${a} ${'PDF export'} --criteria 3 --criteria 4 --expect-version ${(await node(w, a)).version} --brief-file ${brief} --size M --why ${'It can run beside the list'}`;
      expect(pdf.acceptance).toBe('1. exports a PDF\n2. prints it');
      expect(pdf.reshaped).toEqual([
        {
          how: 'split_from',
          taskId: a,
          title: 'Orders',
          why: 'It can run beside the list',
          underWay: true,
        },
      ]);
      expect((await node(w, a)).acceptance).toBe('1. it is done\n2. lists orders');
      await until('the export to work', () => working(w, pdf.id));
      expect(await working(w, a)).toBe(true);

      await finish(w, a);
      expect(await workers(w, mail)).toHaveLength(0);
      await finish(w, pdf.id);
      await until('Mail to work', () => working(w, mail));
      await finish(w, mail);
      expect(await workers(w, a)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('two small subtasks become one before a worker starts', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['base', 'form', 'hint', 'mail']);
      const [base, form, hint, mail] = ['base', 'form', 'hint', 'mail'].map(
        (k) => kids[k]?.id ?? '',
      );
      if (!base || !form || !hint || !mail) throw new Error('no subtasks');
      await w.capJson`task block ${base} ${form}`;
      await w.capJson`task block ${form} ${hint}`;
      await w.capJson`task block ${hint} ${mail}`;
      await approve(w, root);
      await until('base to work', () => working(w, base));

      await w.capJson`task merge ${hint} ${form} --size S --why ${'Both change the same form'}`;
      const { nodes } = await w.capJson<{ nodes: Task[] }>`task tree ${root.id}`;
      expect(nodes.map((n) => n.title)).toEqual(['Root', 'base', 'form', 'mail']);
      await finish(w, base);
      await until('form to work', () => working(w, form));
      await finish(w, form);
      await until('mail to work', () => working(w, mail));
      await finish(w, mail);
      const { items } = await w.capJson<{ items: Run[] }>`run list --limit 200`;
      expect(items.filter((r) => r.taskId === hint)).toHaveLength(0);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
