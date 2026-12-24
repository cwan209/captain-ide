// M4 plan review (#160, #161): plan prose and the generated PLAN.md, comment threads anchored to
// quoted text, the person's comments reaching Captain, who revises and resolves them; orphaned
// threads after an edit or a delete; open comments in a sent-back plan and in an agent's brief.
import type { Ask, CaptainMessage, CommentThread, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  asCaptain,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';

afterEach(closeAllWorlds);

async function until<T>(fn: () => Promise<T | undefined>, what: string, ms = 20_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const threads = async (w: World, rootId: string) =>
  (await w.capJson<{ threads: CommentThread[] }>`comment list --root-id ${rootId}`).threads;

/** The same tree drafted by Captain (whose plans can be sent back to it), not by the person. */
async function captainTree(w: World) {
  await asCaptain(
    w,
    'J="node $FAKE_AGENT_DIR/jget.ts"; R=$(capi task new "Fix login retries" --json | $J data.task.id) && A=$(capi task new "Add backoff" --parent "$R" --brief "Retry 3 times with jitter." --acceptance "unit tests" --size S --model sonnet --json | $J data.task.id) && B=$(capi task new "Load test" --parent "$R" --brief "Run k6." --acceptance "report" --json | $J data.task.id) && capi task block "$A" "$B" --json && capi plan prose "$R" --prose "Backoff first, then measure." --expect-version 0 --json && capi plan submit "$R" --json',
  );
  const nodes = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes;
  const pick = (title: string) => {
    const t = nodes.find((n) => n.title === title);
    if (t === undefined) throw new Error(`Quoll built no ${title}`);
    return t;
  };
  return { root: pick('Fix login retries'), a: pick('Add backoff'), b: pick('Load test') };
}

async function draftTree(w: World) {
  const { task: root } = await w.capJson<{
    task: Task;
  }>`task new ${'Fix login retries'} --phase draft`;
  const { task: a } = await w.capJson<{
    task: Task;
  }>`task new ${'Add backoff'} --parent ${root.id} --brief ${'Retry 3 times with jitter.'} --acceptance ${'unit tests'} --size S --model sonnet`;
  const { task: b } = await w.capJson<{
    task: Task;
  }>`task new ${'Load test'} --parent ${root.id} --brief ${'Run k6.'} --acceptance ${'report'}`;
  await w.capJson`task block ${a.id} ${b.id}`;
  return { root, a, b };
}

describe.skipIf(!realDaemonAvailable())(
  'plan review: prose, PLAN.md, comments',
  { timeout: 90_000 },
  () => {
    test('prose is CAS; plan show renders prose and the tree; stale write exits 4', async () => {
      const w = await world();
      const { root } = await draftTree(w);
      const empty = await w.capJson<{ plan: null; markdown: string }>`plan show ${root.id}`;
      expect(empty.plan).toBeNull();
      expect(empty.markdown).toContain('_No plan prose yet._');
      await w.capJson`plan prose ${root.id} --prose ${'Backoff first, then measure.'} --expect-version 0`;
      const stale = await w.cap`plan prose ${root.id} --prose ${'x'} --expect-version 0`;
      expect(stale.code).toBe(4);
      const shown = await w.capJson<{
        plan: { version: number };
        markdown: string;
      }>`plan show ${root.id}`;
      expect(shown.plan.version).toBe(1);
      expect(shown.markdown).toContain('## Plan\n\nBackoff first, then measure.');
      expect(shown.markdown).toContain('### 1 Add backoff');
      expect(shown.markdown).toContain('size S · model sonnet');
      expect(shown.markdown).toContain('after: Add backoff');
      // Plain capi prints the document itself, readable by a person.
      const human = await w.cap`plan show ${root.id}`;
      expect(human.stdout).toContain('# Fix login retries');
    });

    test("the person comments → Quoll revises, replies, resolves; the sent-back plan lists what's open", async () => {
      const w = await world({
        agents: { captain: 'captain-comments' },
        // Long enough for two `capi` calls on a busy machine: both comments go in one message.
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '2000' },
      });
      const { root, a, b } = await captainTree(w);
      const { thread } = await w.capJson<{
        thread: CommentThread;
      }>`comment add ${a.id} --field brief --quote ${'3 times'} --body ${'why 3? use 5'}`;
      expect(thread).toMatchObject({
        state: 'open',
        rootId: root.id,
        anchor: { start: 6, end: 13 },
      });
      await w.capJson`comment add ${b.id} --field node --body ${'too vague'}`;

      // Both reach Captain as one daemon message quoting the person: a folded system turn in the
      // dock, never a bubble as if the person had typed the instructions (#194).
      const msg = await until(async () => {
        const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
        return items.find((m) => m.body.includes('[plan comments]'));
      }, 'the comments at Quoll');
      expect(msg.origin).toBe('system');
      expect(msg.body).toContain('why 3? use 5');
      expect(msg.body).toContain('too vague');

      // The fake Captain changes each brief, answers and resolves.
      const done = await until(async () => {
        const all = await threads(w, root.id);
        return all.every((t) => t.state === 'resolved') ? all : undefined;
      }, 'both threads resolved');
      expect(done.map((t) => t.comments.map((c) => c.author))).toEqual([
        ['user', 'captain'],
        ['user', 'captain'],
      ]);
      // The brief changed, so the quote is gone: a resolved thread stays resolved, not orphaned.
      const { task: revised } = await w.capJson<{ task: Task }>`task get ${a.id}`;
      expect(revised.brief).toBe('revised after review');

      // A new comment left open goes back with the plan when the person sends it back.
      await w.capJson`plan submit ${root.id}`;
      await w.capJson`comment add ${root.id} --field title --quote ${'retries'} --body ${'name it after the bug'}`;
      const review = await until(async () => {
        const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`;
        return items.find((x) => x.kind === 'plan_review' && x.state === 'open');
      }, 'the review');
      await w.capJson`ask answer ${review.id} --text ${'see my comment'}`;
      const back = await until(async () => {
        const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
        return items.find((m) => m.body.includes('[plan sent back]'));
      }, 'the plan sent back');
      expect(back.body).toContain('Open comments on the plan (1');
      expect(back.body).toContain('name it after the bug');
    });

    test('an edit that removes the quote orphans the thread; deleting the task keeps it, orphaned', async () => {
      const w = await world();
      const { root, a, b } = await draftTree(w);
      await w.capJson`comment add ${a.id} --field brief --quote ${'jitter'} --body ${'full jitter?'}`;
      await w.capJson`comment add ${b.id} --field node --body ${'split'}`;
      await w.capJson`task set ${a.id} --brief ${'Retry forever.'} --expect-version ${a.version}`;
      await w.capJson`task delete ${b.id} --yes`;
      const all = await threads(w, root.id);
      expect(all.map((t) => [t.field, t.state])).toEqual([
        ['brief', 'orphaned'],
        ['node', 'orphaned'],
      ]);
      // A reply to a thread on a deleted task still works for the person.
      await w.capJson`comment reply ${all[1]?.id ?? ''} --body ${'never mind'}`;
      // A quote that is not there is refused with a hint.
      const bad =
        await w.cap`comment add ${a.id} --field brief --quote ${'nope'} --body ${'x'} --json`;
      expect(bad.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
    });

    test("open comments travel with an approved task into its agent's brief", async () => {
      const w = await world();
      const { root, a } = await draftTree(w);
      await w.capJson`comment add ${a.id} --field acceptance --quote ${'unit tests'} --body ${'and a soak test'}`;
      const { task: r } = await w.capJson<{ task: Task }>`task get ${root.id}`;
      await w.capJson`plan approve ${root.id} --expect-version ${r.version}`;
      const { brief } = await w.capJson<{ brief: string }>`task brief ${a.id}`;
      expect(brief).toContain('## Open comments');
      expect(brief).toContain('and a soak test');
    });

    test('deleting a commented task before its comment goes out keeps the daemon up; approving tells Quoll', async () => {
      const w = await world({
        agents: { captain: 'idle' },
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '1500' },
      });
      const { root, b } = await draftTree(w);
      await w.capJson`comment add ${b.id} --field node --body ${'drop this one'}`;
      // Inside the batch window (Mac mini 12/17: this crashed the daemon).
      await w.capJson`task delete ${b.id} --yes`;
      const msg = await until(async () => {
        const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
        return items.find((m) => m.body.includes('[plan comments]'));
      }, 'the comment at Quoll');
      expect(msg.body).toContain('deleted task');
      const { task: r } = await w.capJson<{ task: Task }>`task get ${root.id}`;
      await w.capJson`plan submit ${root.id}`;
      await w.capJson`plan approve ${root.id} --expect-version ${r.version}`;
      // Not a turn of its own: the news goes along with the next message.
      await until(async () => {
        const { task } = await w.capJson<{ task: Task }>`task get ${root.id}`;
        return task.phase === 'approved' ? task : undefined;
      }, 'the approval');
      await until(async () => {
        await w.capJson`captain send ${'and now?'}`;
        return w.agentLog().find((e) => String(e['text']).includes('was approved'));
      }, 'Quoll told of the approval');
      // Still the same daemon answering.
      expect((await threads(w, root.id)).map((t) => t.state)).toEqual(['orphaned']);
    });
  },
);
