// What the person answers a version of an eval is about that version (real eval, 12/23): two
// versions were told "中文" and "英文", both answers became standing decisions of the task, and the
// verifier of its next eval read both and marked good work down.
import type { Ask, Run, Task, WikiPage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { verifyWith } from './done-trial.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')(
  'answers to versions of an eval',
  { timeout: 180_000 },
  () => {
    test('only the picked version’s answer becomes a decision of the task', async () => {
      const w = await world({ agents: { worker: 'trial-waits', verifier: 'verify-pass' } });
      verifyWith(w, 'test -f work.txt');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'} --phase approved`;
      const { trial } = await w.capJson<{
        trial: { id: string };
      }>`trial start ${task.id} --variants ${'sonnet,haiku'} --budget ${'2'} --verifier ${'opus'}`;
      const until = async (what: string, ok: () => Promise<boolean>) => {
        const end = Date.now() + 90_000;
        while (!(await ok())) {
          if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
          await new Promise((r) => setTimeout(r, 250));
        }
      };
      const asks = async () =>
        (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
      const decisions = async () =>
        (
          await w.capJson<{ items: WikiPage[] }>`wiki list --task-id ${task.id} --kind decision`
        ).items.filter((p) => p.state === 'current');
      const brief = async () => (await w.capJson<{ brief: string }>`task brief ${task.id}`).brief;

      await until('both versions to ask', async () => (await asks()).length === 2);
      const { items: runs } = await w.capJson<{ items: Run[] }>`run list --limit 50`;
      for (const ask of await asks()) {
        const model = runs.find((r) => r.id === ask.runId)?.model ?? '';
        const text = model.includes('sonnet') ? '中文' : '英文';
        await w.capJson`ask answer ${ask.id} --text ${text}`;
      }
      await until(
        'the eval to end',
        async () => (await w.capJson<{ state: string }>`trial show ${trial.id}`).state === 'done',
      );
      // Each version's check read what that version was told, and nothing of the other.
      const briefs = w
        .agentLog()
        .filter((e) => e.t === 'input' && String(e['text']).includes('# Verify a trial result'))
        .map((e) => String(e['text']));
      expect(briefs).toHaveLength(2);
      const told = (text: string) => briefs.filter((b) => b.includes(`answered: ${text}`));
      expect([told('中文').length, told('英文').length]).toEqual([1, 1]);
      expect(told('中文')[0]).not.toContain('英文');
      expect(await decisions()).toEqual([]);
      expect(await brief()).not.toMatch(/中文|英文/);

      await w.capJson`trial pick ${trial.id} --variant ${'2'} --reason ${'better'}`;
      expect((await decisions()).map((p) => p.title)).toEqual([
        'Which port should the server use? · 英文',
      ]);
      expect(await brief()).toContain('英文');
      expect(await brief()).not.toContain('中文');

      await w.capJson`trial pick ${trial.id} --variant ${'1'} --reason ${'second thoughts'}`;
      expect((await decisions()).map((p) => p.title)).toEqual([
        'Which port should the server use? · 中文',
      ]);
      expect(await brief()).not.toContain('英文');
    });
  },
);
