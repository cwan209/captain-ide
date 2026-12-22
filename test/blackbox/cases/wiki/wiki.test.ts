// §5.6 wiki and artifacts (protocol 1.22, Rust only): pages by id or slug, CAS edits, search in
// Chinese and English with superseded pages still found, links both ways, a deleted task's pages
// kept and its artifacts gone; §22.7 agents may write the wiki but never decision pages or pages
// the person wrote.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Artifact, Ask, LinkView, Run, Task, WikiPage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Envelope<T> {
  ok: boolean;
  data?: T;
  error?: { code: string; message: string };
}

/** Run `capi …` as the worker (its run's identity) through the captain-exec fake agent. */
function workerShell(w: World, run: Run) {
  let n = 0;
  return async <T>(cmd: string): Promise<{ code: number; env: Envelope<T> }> => {
    n += 1;
    const out = join(w.home, '..', `wiki-worker-${String(n)}.json`);
    const done = `${out}.code`;
    await w.capJson`run send ${run.id} --text ${`RUN capi ${cmd} --json > ${out} 2>&1; echo $? > ${done}`}`;
    const end = Date.now() + 60_000;
    while (!existsSync(done) || readFileSync(done, 'utf8').trim() === '') {
      if (Date.now() > end) throw new Error(`worker did not run: ${cmd}`);
      await new Promise((r) => setTimeout(r, 100));
    }
    const code = Number(readFileSync(done, 'utf8').trim());
    const line = readFileSync(out, 'utf8')
      .split('\n')
      .find((l) => l.startsWith('{"ok"'));
    if (line === undefined) throw new Error(`no envelope from capi ${cmd}`);
    return { code, env: JSON.parse(line) as Envelope<T> };
  };
}

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')('wiki and artifacts', () => {
  test('pages, CAS, search, supersede, links, and a deleted task', async () => {
    const w = await world();
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
    const body = join(w.home, '..', 'page.md');
    writeFileSync(body, '我们决定用数据库做缓存，不用 Redis。\n\n## Why\nFewer moving parts.\n');
    const { page: old } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'缓存方案'} --kind design --body-file ${body} --task-id ${root.id} --labels cache`;
    expect(old).toMatchObject({ slug: '缓存方案', author: 'user', version: 1, state: 'current' });
    const { page: v2 } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'Cache v2'} --kind design --body ${'Postgres materialized views'}`;

    // By slug; a stale version is a conflict (exit 4).
    const shown = await w.capJson<{ page: WikiPage }>`wiki show ${'缓存方案'}`;
    expect(shown.page.body).toContain('Fewer moving parts.');
    await w.capJson`wiki edit ${old.id} --expect-version 1 --title ${'缓存方案 v1'}`;
    expect((await w.cap`wiki edit ${old.id} --expect-version 1 --title x`).code).toBe(4);

    await w.capJson`wiki supersede ${old.id} --by ${v2.slug} --reason ${'load test'}`;
    // Superseded pages are still found, marked; 3+ chars use the index, 2 chars the scan.
    for (const q of ['数据库', '缓存', 'moving parts']) {
      const { items } = await w.capJson<{
        items: { page: WikiPage; snippet: string }[];
      }>`wiki search ${q}`;
      expect(
        items.map((i) => i.page.id),
        q,
      ).toEqual([old.id]);
      expect(items[0]?.page.state).toBe('superseded');
    }
    expect((await w.capJson<{ items: unknown[] }>`wiki search ${'"OR ('}`).items).toEqual([]);
    const { items: current } = await w.capJson<{
      items: WikiPage[];
    }>`wiki list --state current`;
    expect(current.map((p) => p.id)).toEqual([v2.id]);

    // The tree lists the page as an artifact; a PR added by hand sits beside it.
    const { task: leaf } = await w.capJson<{
      task: Task;
    }>`task new ${'Bench'} --parent-id ${root.id}`;
    await w.capJson`artifact add ${'https://github.com/o/r/pull/7'} --task-id ${leaf.id} --kind pr --state draft`;
    const { items: arts } = await w.capJson<{
      items: Artifact[];
    }>`artifact list --root-id ${root.id}`;
    expect(arts.map((a) => [a.kind, a.taskId])).toEqual([
      ['pr', leaf.id],
      ['wiki', root.id],
    ]);
    await w.capJson`wiki link ${v2.id} --task-id ${leaf.id} --role uses`;

    // Deleting the tree drops its artifacts; pages stay and show the task as deleted.
    await w.capJson`task delete ${root.id} --yes`;
    expect((await w.capJson<{ items: Artifact[] }>`artifact list`).items).toEqual([]);
    const after = await w.capJson<{ page: WikiPage; links: LinkView[] }>`wiki show ${old.id}`;
    const toTask = after.links.find((l) => l.kind === 'task');
    expect(toTask).toMatchObject({ id: root.id, title: 'Cache layer', deleted: true });
    expect(after.links.find((l) => l.role === 'supersedes')).toMatchObject({
      direction: 'in',
      id: v2.id,
    });

    // It all survives a restart.
    await w.daemon.stop();
    await w.daemon.start();
    expect((await w.capJson<{ items: WikiPage[] }>`wiki list --label cache`).items).toHaveLength(1);
  });

  test('agents write pages and artifacts, never decisions or the person’s pages', async () => {
    const w = await world({ agents: { worker: 'captain-exec' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Tree'}`;
    const { task: leaf } = await w.capJson<{
      task: Task;
    }>`task new ${'Leaf'} --parent-id ${root.id}`;
    const { page: mine } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'House rules'} --kind spec --body ${'no force push'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${leaf.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    const sh = workerShell(w, run);

    const made = await sh<{ page: WikiPage }>(
      `wiki create "Bench notes" --kind research --body "p99 4ms" --task-id ${leaf.id}`,
    );
    expect(made.code, JSON.stringify(made.env)).toBe(0);
    expect(made.env.data?.page.author).toBe(`run:${run.id}`);
    const decision = await sh(`wiki create "Use Postgres" --kind decision --body x`);
    expect([decision.code, decision.env.error?.code]).toEqual([5, 'forbidden']);
    const edit = await sh(`wiki edit ${mine.id} --expect-version 1 --body hacked`);
    expect([edit.code, edit.env.error?.code]).toEqual([5, 'forbidden']);
    const ownArt = await sh(`artifact add bench.md --task-id ${leaf.id} --kind report`);
    expect(ownArt.code, JSON.stringify(ownArt.env)).toBe(0);
    const otherArt = await sh(`artifact add x.md --task-id ${root.id} --kind report`);
    expect(otherArt.code).toBe(5);
    expect((await w.capJson<{ page: WikiPage }>`wiki show ${mine.id}`).page.body).toBe(
      'no force push',
    );
  });

  test('answering a question records a decision; briefs carry linked pages', async () => {
    const w = await world();
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
    const { task: leaf } = await w.capJson<{
      task: Task;
    }>`task new ${'Bench'} --parent-id ${root.id}`;
    const { ask } = await w.capJson<{
      ask: Ask;
    }>`ask create ${'Postgres or SQLite for the cache?'} --task-id ${leaf.id} --route-to user`;
    const { ask: answered } = await w.capJson<{
      ask: Ask;
    }>`ask answer ${ask.id} --text ${'SQLite: one less service'}`;
    expect(answered.decisionWikiId).not.toBeNull();
    const shown = await w.capJson<{ page: WikiPage; links: LinkView[] }>`wiki show ${String(
      answered.decisionWikiId,
    )}`;
    expect(shown.page).toMatchObject({
      kind: 'decision',
      author: 'user',
      title: 'Postgres or SQLite for the cache? · SQLite: one less service',
    });
    expect(shown.page.body).toContain('SQLite: one less service');
    expect(shown.links.map((l) => l.id)).toEqual([leaf.id]);

    // The decision is on the leaf; a page linked to the root reaches the leaf's brief too.
    await w.capJson`wiki create ${'House rules'} --kind spec --body ${'Never force push.'} --task-id ${root.id}`;
    const { brief } = await w.capJson<{ brief: string }>`task brief ${leaf.id}`;
    expect(brief).toContain('## Wiki');
    expect(brief).toContain('SQLite: one less service');
    expect(brief).toContain('Never force push.');
  });
});
