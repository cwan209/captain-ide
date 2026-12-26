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

    test('what the person wrote on a subtask goes along when it is merged and split', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['base', 'form', 'hint']);
      const [base, form, hint] = ['base', 'form', 'hint'].map((k) => kids[k]?.id ?? '');
      if (!base || !form || !hint) throw new Error('no subtasks');
      await w.capJson`task block ${base} ${form}`;
      await w.capJson`task block ${base} ${hint}`;
      const criterion = 'it shows a hint';
      await w.capJson`task set ${hint} --acceptance ${criterion} --expect-version ${(await node(w, hint)).version}`;
      await w.capJson`comment add ${hint} --field acceptance --quote ${criterion} --body ${'in blue'}`;
      await w.capJson`comment add ${hint} --field node --body ${'only once'}`;
      await approve(w, root);
      await until('base to work', () => working(w, base));

      const brief = async (id: string) =>
        (await w.capJson<{ brief: string }>`task brief ${id}`).brief.split('## Open comments')[1];
      await w.capJson`task merge ${hint} ${form} --why ${'Both change the same form'}`;
      expect(await brief(form)).toContain('in blue');
      expect(await brief(form)).toContain('only once');

      const file = join(w.home, 'brief.md');
      writeFileSync(file, 'A hint under the form.');
      const { task: again } = await w.capJson<{
        task: Task;
      }>`task split ${form} hint2 --criteria 2 --expect-version ${(await node(w, form)).version} --brief-file ${file} --why ${'It can run beside it'}`;
      expect(await brief(again.id)).toContain('in blue');
      expect(await brief(form)).not.toContain('in blue');
      expect(await brief(form)).toContain('only once');
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
