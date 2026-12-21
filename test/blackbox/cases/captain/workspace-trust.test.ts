// Captain in a workspace Claude has not trusted (desktop acceptance 12/20): the person got a
// generic "stuck" card, answering it `trust` wrote nothing and only restarted Captain behind its
// back, still untrusted, with a fresh card each time. Now the card is the workspace trust card
// (#393): answering `trust` writes the trust and Captain starts with the message it was given.
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const MARK = 'Claude has not been trusted in the workspace ';

async function waitFor<T>(what: string, get: () => Promise<T | undefined>): Promise<T> {
  for (let i = 0; i < 150; i++) {
    const got = await get();
    if (got !== undefined) return got;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`timed out waiting for ${what}`);
}

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'Captain in an untrusted workspace',
  { timeout: 90_000 },
  () => {
    test('one trust card; answering trust starts Captain', async () => {
      const ws = realpathSync(mkdtempSync('/tmp/cpt-bb-ws-trust-'));
      made.push(ws);
      const w = await world({ agents: { captain: 'idle' }, env: { CAPTAIN_WORKSPACE: ws } });
      const config = join(w.env['HOME'] ?? '', '.claude.json');
      writeFileSync(config, JSON.stringify({ numStartups: 3, projects: {} }), { mode: 0o600 });

      const sent = await w.capJson<{ runId: string }>`captain send ${'hello there'}`;
      const card = await waitFor('the trust card', async () =>
        (await openAsks(w)).find((a) => a.body.startsWith(MARK)),
      );
      expect(card).toMatchObject({ kind: 'stuck', routeTo: 'user' });
      expect(card.runId ?? null).toBeNull();
      // Only that card: no second, run-level one the trust answer cannot settle.
      expect(await openAsks(w)).toHaveLength(1);

      await w.capJson`ask answer ${card.id} --text ${'trust'}`;
      await waitFor('trust written', () =>
        Promise.resolve(
          (
            JSON.parse(readFileSync(config, 'utf8')) as {
              projects: Record<string, { hasTrustDialogAccepted?: boolean }>;
            }
          ).projects[ws]?.hasTrustDialogAccepted
            ? true
            : undefined,
        ),
      );
      const run = await waitFor('Captain running', async () => {
        const s = await w.capJson<{ run: Run | null }>`captain status`;
        return s.run && s.run.id !== sent.runId && s.run.state !== 'queued' ? s.run : undefined;
      });
      expect(run.role).toBe('captain');
      // The person's first message went with the new start.
      await waitFor('the message delivered', () =>
        Promise.resolve(
          w.agentLog().some((e) => JSON.stringify(e).includes('hello there')) ? true : undefined,
        ),
      );
      expect(await openAsks(w)).toEqual([]);
      // The restart wrote the same prompt again: it answers the waiting turn, not a second
      // "you" row carrying the task-sizing skill (Mac mini 12/21).
      await new Promise((r) => setTimeout(r, 1000));
      const said = (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.filter(
        (m) => m.kind === 'user_text' && m.origin === 'user',
      );
      expect(said.map((m) => m.body)).toEqual(['hello there']);
    });
  },
);
