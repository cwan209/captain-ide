// Exploratory round 121 (12/24): what the person wrote to Quoll while the disk was full had been
// sent, and was not in the chat, neither then nor after the restart that follows a full disk.
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
const run = async (w: World) => (await w.capJson<{ run: Run | null }>`captain status`).run;
const idle = (w: World) => until('Quoll idle', async () => (await run(w))?.state === 'idle');
const written = async (w: World) =>
  (await history(w))
    .filter((m) => m.kind === 'user_text' && m.origin === 'user')
    .map((m) => m.body)
    .filter((b) => b !== 'hello');

/** The chat refuses new rows with a full disk's words, or takes them again. */
function refuse(w: World, on: boolean): void {
  const db = new DatabaseSync(join(w.home, 'captain.db'));
  db.exec('PRAGMA busy_timeout = 5000');
  db.exec(
    on
      ? "CREATE TRIGGER disk_full BEFORE INSERT ON captain_messages BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END"
      : 'DROP TRIGGER disk_full',
  );
  db.close();
}

async function captain(): Promise<World> {
  const w = await world({
    agents: { captain: 'captain-long' },
    env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
  });
  await w.capJson`captain send ${'hello'}`;
  await until('its answer', async () =>
    (await history(w)).some((m) => m.kind === 'assistant_text'),
  );
  await idle(w);
  return w;
}

describe.skipIf(!realDaemonAvailable())(
  'the database refuses rows of the chat',
  { timeout: 90_000 },
  () => {
    test('they go in, in order, before the next one it takes', async () => {
      const w = await captain();
      refuse(w, true);
      await w.capJson`captain send ${'is CI green?'}`;
      await idle(w);
      expect(await written(w)).toEqual([]);
      refuse(w, false);
      // As the app sends: the prompt's hook puts this one into the chat.
      await w.capJson`run send ${(await run(w))?.id ?? ''} --text ${'and rename the task'}`;
      await until('both', async () => (await written(w)).length === 2);
      expect(await written(w)).toEqual(['is CI green?', 'and rename the task']);
    });

    test('they go in after a restart, and what had no answer is given again', async () => {
      const w = await captain();
      refuse(w, true);
      await w.capJson`captain send ${'write a long story'}`;
      await until('the story', async () => (await run(w))?.state === 'working');
      await w.daemon.kill9();
      refuse(w, false);
      await w.daemon.start();
      await until('Quoll to hear it again', () =>
        Promise.resolve(
          w
            .agentLog()
            .some(
              (e) =>
                e.t === 'input' && String(e['text']).includes('The person: write a long story'),
            ),
        ),
      );
      expect(await written(w)).toEqual(['write a long story']);
    });
  },
);
