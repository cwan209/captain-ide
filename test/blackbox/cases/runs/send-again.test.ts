// Exploratory C7 (12/23): the daemon stopped after it had taken a message and before it could say so.
// `capi run send` reported an error, the person sent it again, and the agent had it twice.
// Rust only: the TS daemon is frozen.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const TEXT = 'please mind the gap';
const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe.skipIf(!realDaemonAvailable())(
  'a message sent again because the daemon stopped before it answered',
  { timeout: 120_000 },
  () => {
    test('reaches the agent once; the same words later are a new message', async () => {
      const w = await world({ agents: { worker: 'answers-each' } });
      const until = async (what: string, ok: () => boolean | Promise<boolean>) => {
        const end = Date.now() + 40_000;
        while (!(await ok())) {
          if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
          await pause(20);
        }
      };
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Answer'} --brief ${'answer me'} --phase approved`;
      const { run } = await w.capJson<{
        run: Run;
      }>`run start --task-id ${task.id} --role worker --model haiku`;
      const live = async () =>
        (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items.find(
          (r) => r.state === 'idle',
        );
      await until('the worker', async () => (await live()) !== undefined);

      const send = () => w.capArgv(['run', 'send', run.id, '--text', TEXT, '--json']);
      const seen = () =>
        w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(TEXT)).length;
      await send();
      await until('the agent to have it', () => seen() === 1);
      await w.daemon.kill9();
      // Staged: what the daemon has on disk between taking a message and answering its sender.
      const entry = { run: run.id, task: task.id, role: 'worker', text: TEXT, origin: 'user' };
      writeFileSync(join(w.home, 'unanswered-sends.json'), JSON.stringify({ m1: entry }));
      await w.daemon.start();
      await until('the worker to be back', async () => (await live()) !== undefined);
      await pause(1500);
      const before = seen();
      expect((await send()).envelope).toMatchObject({ ok: true, data: { outcome: 'delivered' } });
      await pause(2500);
      expect(seen()).toBe(before);

      expect((await send()).envelope).toMatchObject({ ok: true });
      await until('the new message', () => seen() === before + 1);
    });

    // Quoll has a new run after a restart and no task to be known by; the app may still name the old one.
    test.each(['the old run', 'the new run'] as const)(
      'reaches Quoll once, sent to %s',
      async (to) => {
        const w = await world({
          agents: { captain: 'captain-long' },
          env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
        });
        const quoll = async () => (await w.capJson<{ run: Run | null }>`captain status`).run;
        const idle = async (other?: string) => {
          const end = Date.now() + 40_000;
          for (;;) {
            const run = await quoll();
            if (run?.state === 'idle' && run.id !== other) return run;
            if (Date.now() > end) throw new Error('timed out waiting for Quoll');
            await pause(100);
          }
        };
        await w.capJson`captain send ${'hello'}`;
        const old = await idle();
        await w.daemon.kill9();
        // Staged, as above.
        const entry = { run: old.id, task: null, role: 'captain', text: TEXT, origin: 'user' };
        writeFileSync(join(w.home, 'unanswered-sends.json'), JSON.stringify({ m1: entry }));
        await w.daemon.start();
        const now = await idle(old.id);
        const send = () =>
          w.capArgv([
            'run',
            'send',
            to === 'the old run' ? old.id : now.id,
            '--text',
            TEXT,
            '--json',
          ]);
        const seen = () =>
          w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(TEXT)).length;

        expect((await send()).envelope).toMatchObject({ ok: true, data: { outcome: 'delivered' } });
        await pause(2000);
        expect(seen()).toBe(0);

        expect((await send()).envelope).toMatchObject({ ok: true });
        const end = Date.now() + 20_000;
        while (seen() === 0 && Date.now() < end) await pause(50);
        expect(seen()).toBe(1);
      },
    );
  },
);
