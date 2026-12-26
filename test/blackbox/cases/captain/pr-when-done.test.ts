// Luke 12/25: "merge it when it is done" holds for the one task it was said for: Quoll keeps it with the
// person's words, and the PR is merged by itself once it is checked, green and without conflicts.
import type { CaptainMessage, Task } from '@captain/protocol';
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const WISH = '加一个问候语，做完不用问我，直接合并';
const URL = 'https://github.com/acme/app/pull/1';
const WORDS = '做完不用问我，直接合并';
const MERGE = `capi captain pr merge ${URL} --words '${WORDS}'`;

async function until(what: string, fn: () => Promise<boolean> | boolean): Promise<void> {
  const end = Date.now() + 30_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history --limit 200`).items;

const merges = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'merge').map((a) => a[2]);

async function say(w: World, text: string): Promise<void> {
  await w.capJson`captain send ${text}`;
  await until(`"${text}" in the chat`, async () => (await rows(w)).some((m) => m.body === text));
}

/** Quoll runs `command` with its own identity, what came out. */
async function asQuoll(w: World, command: string): Promise<string> {
  const [script, out] = [join(w.home, 'order.sh'), join(w.home, 'order.out')];
  rmSync(out, { force: true });
  writeFileSync(`${script}.tmp`, `${command} >${out}.tmp 2>&1; mv ${out}.tmp ${out}\n`);
  renameSync(`${script}.tmp`, script);
  await until('the order', () => existsSync(out));
  return readFileSync(out, 'utf8');
}

/** A world whose Quoll made a task from `wish`, and how its PR is shown on GitHub. */
async function wished(wish: string) {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { captain: 'captain-exec', worker: 'pr-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const [loop, script] = [join(w.home, 'loop.sh'), join(w.home, 'order.sh')];
  // It ends with the world, whose home goes away.
  writeFileSync(
    loop,
    `while [ -e ${loop} ]; do\n  if [ -e ${script} ]; then mv ${script} ${script}.now; sh ${script}.now; fi\n  sleep 0.1\ndone\n`,
  );
  await say(w, `RUN nohup sh ${loop} >/dev/null 2>&1 &`);
  await w.capJson`source add gh-mine --kind github-pr`;
  // Two turns at once leave open which of them a task comes from.
  await until('the end of that turn', async () => (await rows(w)).some((m) => m.body === 'ran it'));
  await say(w, `${wish}\nRUN capi task new Greeting --phase approved --brief hi --acceptance ok`);
  const find = async () =>
    (await w.capJson<{ nodes: Task[] }>`task tree`).nodes.find((t) => t.title === 'Greeting');
  await until('the task', async () => (await find()) !== undefined);
  const task = await find();
  if (task === undefined) throw new Error('no task');
  const show = async (now: object) => {
    const ref = branchOf(task);
    const args = ['-C', w.repo, 'rev-parse', ref];
    const headSha = execFileSync('git', args, { encoding: 'utf8' }).trim();
    const pr = { repo: 'acme/app', number: 1, headRef: ref, title: 'Greeting', headSha };
    w.github?.set([{ ...pr, ...now }]);
    await w.capJson`source poll gh-mine`;
  };
  const finish = async () => {
    await w.capJson`run start ${task.id}`;
    const now = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    await until('the task to pass', async () => (await now()).intent === 'done');
  };
  const told = async (text: string) =>
    (await rows(w)).filter((m) => m.origin === 'agent' && m.body.includes(text));
  const keep = (more: string) => asQuoll(w, `capi captain merge-when-done ${task.id} ${more}`);
  return { w, show, finish, told, keep };
}

/**
 * What comes of the merge once Quoll's own check of the PR is over: a conflict seen on GitHub makes
 * it look at the PR again, and the merge waits for that. The agent may push meanwhile: `look` shows
 * GitHub as it is then.
 */
async function mergeAfterCheck(w: World, look = () => Promise.resolve()): Promise<string> {
  let out = '';
  await until('the check to end', async () => {
    await look();
    out = await asQuoll(w, MERGE);
    return !out.includes('is not done and checked');
  });
  return out;
}

describe.skipIf(!realDaemonAvailable())('merge it when it is done', { timeout: 120_000 }, () => {
  test('holds for that task, once GitHub has nothing against it', async () => {
    const { w, show, finish, told, keep } = await wished(WISH);
    expect(await keep(`--words '${WORDS}'`)).toContain('for this task only');
    expect(await asQuoll(w, MERGE)).not.toContain('已合并');
    await finish();
    await until('the news', async () => (await told(MERGE)).length > 0);

    for (const now of [
      { checks: 'PENDING' },
      { checks: 'FAILURE' },
      { mergeable: 'CONFLICTING' },
    ]) {
      await show(now);
      expect(await asQuoll(w, MERGE)).toContain('not merged yet');
    }
    expect(merges(w)).toEqual([]);
    // No list of words knows every "not yet": Quoll reads them itself.
    const later = '上线的日子还得跟市场部对一对';
    await say(w, later);
    // Nobody asks again, so Quoll hears it when nothing is in the way.
    const free = `Nothing is in the way of merging ${URL} any more.`;
    expect(await told(free)).toEqual([]);
    await show({ checks: 'SUCCESS' });
    await until('the word that it can go on', async () => (await told(free)).length > 0);
    expect((await told(free))[0]?.body).toContain(MERGE);
    expect((await told(free))[0]?.body).toContain(`do not merge: ask on a card.\n- ${later}\n`);

    // A commit the check did not see.
    await show({ checks: 'SUCCESS', headSha: 'f'.repeat(40) });
    expect(await mergeAfterCheck(w)).toContain('Not done');
    expect(merges(w)).toEqual([]);

    await show({ checks: 'SUCCESS' });
    // Said again now that the task is done, the order comes with it, until the PR is merged: the news
    // about a later wish had it once more, and it read as an order for the PR of that one (12/26).
    expect(await keep(`--words '${WORDS}'`)).toContain(MERGE);
    expect(await mergeAfterCheck(w, () => show({ checks: 'SUCCESS' }))).toContain('已合并');
    expect(merges(w)).toEqual([URL]);
    await show({ state: 'MERGED' });
    const again = await keep(`--words '${WORDS}'`);
    expect(again).toContain('for this task only');
    expect(again).not.toContain(MERGE);
  });

  // Exploratory test 12/25: the merge failed that once, and nothing brought it up again.
  test('goes on when GitHub is back, when it was away just then', async () => {
    const { w, show, finish, told, keep } = await wished(WISH);
    await keep(`--words '${WORDS}'`);
    await finish();
    await until('the news', async () => (await told(MERGE)).length > 0);
    await show({ checks: 'SUCCESS' });
    const gh = join(dirname(w.home), 'bin', 'gh');
    renameSync(gh, `${gh}.on`);
    const away = "echo 'error connecting to api.github.com' >&2; exit 1";
    writeFileSync(gh, `#!/bin/sh\n${away}\n`, { mode: 0o755 });
    expect(await asQuoll(w, MERGE)).toContain("The person's words hold");
    renameSync(`${gh}.on`, gh);
    const free = `Nothing is in the way of merging ${URL} any more.`;
    await until('the word that it can go on', async () => {
      await show({ checks: 'SUCCESS' });
      return (await told(free)).length > 0;
    });
    expect(await mergeAfterCheck(w)).toContain('已合并');
    expect(merges(w)).toEqual([URL]);
  });

  // Exploratory test 12/25: noted as told before it was told, so nobody ever merged it.
  test('is still said when the daemon dies as it says so, and once', async () => {
    const { w, show, finish, told, keep } = await wished(WISH);
    await keep(`--words '${WORDS}'`);
    await finish();
    await until('the news', async () => (await told(MERGE)).length > 0);
    await show({ checks: 'PENDING' });
    expect(await asQuoll(w, MERGE)).toContain('not merged yet');
    await show({ checks: 'SUCCESS' });
    const noted = join(w.home, 'captain-merge-later.json');
    // No pause between two looks: the moment is short.
    const end = Date.now() + 30_000;
    while (!readFileSync(noted, 'utf8').includes('"told":true')) {
      if (Date.now() > end) throw new Error('it was never noted as told');
    }
    await w.daemon.kill9();
    await w.daemon.start();
    // It looks every 5 s: once more would have come by then.
    await new Promise((r) => setTimeout(r, 7000));
    expect(await told(`Nothing is in the way of merging ${URL} any more.`)).toHaveLength(1);
  });

  test('does not hold for another task, nor once it is taken back', async () => {
    const { w, show, finish, told, keep } = await wished(WISH);
    expect(await keep(`--words '做完不用再问，自动合并'`)).toContain('did not say this');
    await keep(`--words '${WORDS}'`);
    await finish();
    await until('the news', async () => (await told(MERGE)).length > 0);
    const { task } = await w.capJson<{
      task: Task;
    }>`task new Farewell --phase approved --brief bye --acceptance ok`;
    await w.capJson`run start ${task.id}`;
    const now = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    await until('the other task to pass', async () => (await now()).intent === 'done');
    const other = { repo: 'acme/app', number: 2, headRef: branchOf(task), title: 'Farewell' };
    w.github?.set([other]);
    const refused = await asQuoll(w, MERGE.replace('pull/1', 'pull/2'));
    expect(refused).not.toContain('已合并');

    await show({});
    await say(w, '先别合，我想看看');
    expect(await asQuoll(w, MERGE)).toContain('they wrote since: 先别合');
    // It names no task, so Quoll cannot say that it is about another one.
    expect(await keep(`--not-about '先别合'`)).toContain('name no task');
    expect(await keep('--off')).toContain('Off');
    expect(await asQuoll(w, MERGE)).not.toContain('已合并');
    expect(merges(w)).toEqual([]);
  });

  // Real Claude, 12/25: "hours 那个，合了吧" made Quoll break its word on two other tasks.
  test('words about other tasks do not end it', async () => {
    const { w, show, finish, told, keep } = await wished(WISH);
    await keep(`--words '${WORDS}'`);
    await say(w, 'hours 写表格那个，合了吧');
    await say(w, 'categories 那个还是等 Rosa 明天点头再说');
    await finish();
    const asks = 'If that is about this task, or may be, ask on a card.';
    await until('the news', async () => (await told(asks)).length > 0);
    await show({});
    expect(await asQuoll(w, MERGE)).toContain('they wrote since: categories');
    expect(await keep(`--not-about '等 Rosa 明天点头再说'`)).toContain(MERGE);
    expect(await asQuoll(w, MERGE)).toContain('已合并');
  });

  // Real Claude, 12/25: the one that was to be merged got a card as well.
  test('is kept for the one of two tasks in a message that nobody wants to look at', async () => {
    const other = '那个告别语做完我要自己看一眼';
    const { keep } = await wished(`加一个问候语，做完直接合，${other}`);
    expect(await keep(`--words '做完直接合'`)).toContain('--not-about');
    const both = `--words '做完直接合' --not-about`;
    expect(await keep(`${both} '我要自己看一眼'`)).toContain('names no other task');
    expect(await keep(`${both} '${other}'`)).toContain('for this task only');
  });

  test('is not kept with a condition', async () => {
    const { keep } = await wished('加一个问候语，做完直接合并，除非动到数据格式');
    expect(await keep(`--words '做完直接合并'`)).toMatch(/do not promise it/i);
  });
});
