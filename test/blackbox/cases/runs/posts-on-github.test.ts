// Real Claude, 12/25: a leader told its worker to answer a reviewer on the PR, and the worker did,
// under the person's own name. Such words go out only when the person asked for them or agrees.
import type { Ask, Run, Task } from '@captain/protocol';
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const PR = 'https://github.com/acme/app/pull/41';
const REPLIES = 'repos/acme/app/pulls/41/comments/77/replies';

async function until<T>(what: string, fn: () => Promise<T | undefined>): Promise<T> {
  const end = Date.now() + 20_000;
  for (;;) {
    const got = await fn();
    if (got !== undefined) return got;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
    a.body.includes('GitHub'),
  );

/** What was posted: where, and the JSON given to `gh`. */
const posted = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'posted').map((a) => a.slice(1));

/** A worker on a task with this brief, and what the hook says before a command of its. */
async function worker(brief: string) {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'captain-exec', captain: 'captain-exec', verifier: 'verify-pass' },
  });
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief ${brief} --acceptance ok`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  const [input, script, out] = ['call.json', 'call.sh', 'call.out'].map((f) => join(w.home, f));
  if (input === undefined || script === undefined || out === undefined) throw new Error('paths');
  writeFileSync(
    script,
    `capi hook PreToolUse --starts <${input} >${out}.tmp; mv ${out}.tmp ${out}\n`,
  );
  const before = async (command: string) => {
    rmSync(out, { force: true });
    const call = { hook_event_name: 'PreToolUse', tool_name: 'Bash', tool_input: { command } };
    writeFileSync(`${input}.tmp`, JSON.stringify(call));
    renameSync(`${input}.tmp`, input);
    await w.capJson`run send ${run.id} --text ${`RUN sh ${script}`}`;
    return until('the hook', () =>
      Promise.resolve(existsSync(out) ? readFileSync(out, 'utf8') : undefined),
    );
  };
  return { w, task, before };
}

describe.skipIf(!realDaemonAvailable())('words on GitHub', { timeout: 120_000 }, () => {
  test('wait for the person, who agrees with one click', async () => {
    const { w, before } = await worker('Fix the 409. A reviewer had a question.');
    const answer = (text: string) => `gh api ${REPLIES} -f body='${text}'`;

    expect(await before(answer('It gets a 409.'))).toContain('"deny"');
    const card = (await cards(w))[0];
    expect(card?.body).toContain(`${PR}#discussion_r77`);
    expect(card?.body).toContain('\n\n> It gets a 409.');
    // One card, however often the agent tries, and another wording is no way round it.
    expect(await before(answer('It gets a 409!'))).toContain('has not answered yet');
    expect(await before(`gh pr comment ${PR} --body-file x.md`)).toContain('one plain command');
    expect(await cards(w)).toHaveLength(1);
    expect(posted(w)).toEqual([]);

    await w.capJson`ask answer ${card?.id ?? ''} --text ${card?.options?.[0] ?? ''}`;
    await until('the post', () => Promise.resolve(posted(w)[0]));
    expect(posted(w)).toEqual([[REPLIES, '{"body":"It gets a 409."}']]);
    expect(await before(answer('It gets a 409.'))).toContain('posted these words already');

    // A no is a no.
    expect(await before(`gh pr comment ${PR} --body 'All done'`)).toContain('"deny"');
    const second = (await cards(w))[0];
    await w.capJson`ask answer ${second?.id ?? ''} --text ${second?.options?.[1] ?? ''}`;
    expect(await before(`gh pr comment ${PR} --body 'All done'`)).toContain('did not agree');
    expect(await cards(w)).toEqual([]);
    expect(posted(w)).toHaveLength(1);
    // A yes may be typed.
    expect(await before(`gh pr comment ${PR} --body 'Try it now'`)).toContain('"deny"');
    await w.capJson`ask answer ${(await cards(w))[0]?.id ?? ''} --text ${'好的，发吧'}`;
    await until('the second post', () => Promise.resolve(posted(w)[1]));
    // Looking is free.
    expect(await before(`gh pr view ${PR} --comments`)).toBe('');
  });

  // The answer was kept and the post forgotten, and the agent heard that it was posted.
  test.each(['stop', 'kill9'] as const)('go out once when Quoll restarts (%s)', async (how) => {
    const { w, before } = await worker('Fix the 409. A reviewer had a question.');
    await before(`gh api ${REPLIES} -f body='It gets a 409.'`);
    const card = (await cards(w))[0];
    await w.capJson`ask answer ${card?.id ?? ''} --text ${card?.options?.[0] ?? ''}`;
    await w.daemon[how]();
    await w.daemon.start();
    await until('the post', () => Promise.resolve(posted(w)[0]));
    const looked = () =>
      (w.github?.calls() ?? []).some((a) => a[1]?.includes('?per_page') === true);
    await until('the look', () => Promise.resolve(looked() || undefined));
    await new Promise((r) => setTimeout(r, 1000));
    expect(posted(w)).toEqual([[REPLIES, '{"body":"It gets a 409."}']]);
    expect(await cards(w)).toEqual([]);
  });

  // Real Claude, 12/26: such an agent gets no card of its own, and its finished work was "partial".
  test('that Quoll asks about itself are no fault of the work', async () => {
    const { w, task, before } = await worker('Fix the 409. A reviewer had a question.');
    const ask = `${PR}: post this?\\n\\n> It gets a 409.`;
    await w.capJson`captain send ${`RUN capi ask create "$(printf '${ask}')" --route-to user`}`;
    const quolls = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.find((a) =>
        a.body.includes(PR),
      );
    const card = await until('the card of Quoll', quolls);
    expect(await before(`gh pr comment ${PR} --body 'Fixed.'`)).toContain('Quoll is asking');
    // Answered before the check, the card says nothing any more.
    await w.capJson`ask answer ${card.id} --text ${'Not now'}`;
    await w.capJson`task verify ${task.id}`;
    const brief = await until('the check', () =>
      Promise.resolve(
        w
          .agentLog()
          .map((e) => (typeof e['text'] === 'string' ? e['text'] : ''))
          .find((t) => t.includes('# Verify:')),
      ),
    );
    expect(brief).toContain('## Its words for GitHub');
    expect(brief).toContain(`- ${PR}: left to Quoll`);
  });

  test('go out when the person asked for them, or where nobody else wrote', async () => {
    const asked = await worker('Fix the 409, then reply to the reviewer on PR #41.');
    expect(await asked.before(`gh pr comment ${PR} --body 'It gets a 409.'`)).toBe('');
    expect(await asked.before(`gh pr comment 42 -R acme/app --body hi`)).toContain('"deny"');

    const { w, task, before } = await worker('Fix the 409.');
    const pr = { repo: 'acme/app', number: 41 };
    w.github?.set([pr]);
    await w.capJson`artifact add ${PR} --task-id ${task.id} --kind pr`;
    expect(await before(`gh pr comment ${PR} --body 'How to try it'`)).toBe('');
    w.github?.set([{ ...pr, comments: [{ id: 1, author: 'mira', body: 'Why?' }] }]);
    expect(await before(`gh pr comment 41 --body 'How to try it'`)).toContain('"deny"');
    expect(await cards(w)).toHaveLength(1);
  });

  // Real Claude, 12/26: the person named the colleague and not the PR, and got a card.
  test('go out to the colleague the person named, on the one PR where they wrote', async () => {
    const { w, task, before } = await worker('Mira 说得对，改掉，改的 agent 自己回 Mira');
    const on = (number: number, author: string) => ({
      repo: 'acme/app',
      number,
      comments: [{ id: number, author, body: 'Why?' }],
    });
    w.github?.set([on(41, 'mira-k'), on(42, 'tom')]);
    for (const pr of [PR, 'https://github.com/acme/app/pull/42'])
      await w.capJson`artifact add ${pr} --task-id ${task.id} --kind pr`;
    expect(await before(`gh pr comment 42 -R acme/app --body 'Done'`)).toContain('"deny"');
    expect(await before(`gh pr comment ${PR} --body 'Done, thanks'`)).toBe('');
    w.github?.set([on(41, 'mira-k'), on(42, 'mira-k')]);
    expect(await before(`gh pr comment ${PR} --body 'And this'`)).toContain('"deny"');
  });

  // A worker was started to answer what another one had written (real Claude, 12/25).
  test('do not come back as news, while words the person wrote on GitHub do', async () => {
    const { w, before } = await worker('Fix the 409, then reply to the reviewer on PR #41.');
    const poll = async (...bodies: string[]) => {
      const said = bodies.map((body, n) => ({ id: n + 1, author: 'luke', body }));
      w.github?.set([{ repo: 'acme/app', number: 41, comments: said }]);
      await w.capJson`source poll gh-mine`;
    };
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.cap`watch add --source gh-mine --match ${{ kind: { eq: 'pr.commented' } }} --actions ${[{ do: 'ask_user' }]}`;
    await poll();
    expect(await before(`gh pr comment ${PR} --body 'It gets a 409.'`)).toBe('');
    const news = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
        (a) => a.kind === 'event',
      );
    await poll('It gets a 409.');
    expect(await news()).toEqual([]);
    await poll('It gets a 409.', 'Please rename it too.');
    expect((await news()).map((a) => a.body)).toEqual([
      expect.stringContaining('Please rename it too.'),
    ]);
  });
});
