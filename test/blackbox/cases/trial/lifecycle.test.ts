// M5 #41 line D1: a trial runs one leaf task as N variants (model × effort) from the same frozen
// brief and commit, each headless in its own worktree and branch, each checked by the same verify
// commands and verifier model; the task itself is untouched until a variant is picked (§21.2–§21.4).
import { execFileSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

/** Git with no GIT_* from the caller: a hook's GIT_DIR must never point this at the real repo. */
function git(cwd: string, ...args: string[]): string {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  ) as Record<string, string>;
  return execFileSync('git', args, { cwd, stdio: 'pipe', env }).toString().trim();
}

interface VariantView {
  variant: number;
  model: string;
  effort: string | null;
  run: string | null;
  outcome: string;
  verify: {
    commands: string | null;
    verdict: string | null;
    passed: number | null;
    total: number | null;
    summary?: string | null;
  };
  costUsd: number | null;
  capUsd: number;
  overCap: boolean;
  durationSec: number | null;
  turns: number | null;
  asks: number | null;
  diff: { files: number | null; insertions: number | null; deletions: number | null };
  branch: string;
}

interface Baseline {
  branch: string;
  sha: string;
  diff: { files: number; insertions: number; deletions: number };
  verdict: { verdict: string; passed: number | null; total: number | null } | null;
}

interface TrialView {
  trial: string;
  task: string;
  state: string;
  budgetUsd: number;
  spentUsd: number;
  verifier: string;
  variants: VariantView[];
}

interface Started {
  trial: { id: string; state: string } | null;
  estimate: { basis: string; samples: number };
  ask: Ask | null;
}

const show = (w: World, id: string) => w.capJson<TrialView>`trial show ${id}`;

async function leafTask(
  w: World,
  title = 'Add a greeting',
  acceptance = 'work.txt exists',
): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --brief ${'write work.txt'} --acceptance ${acceptance}`;
  return task;
}

function config(w: World, cfg: Record<string, unknown>): void {
  writeFileSync(join(w.home, 'config.json'), JSON.stringify(cfg));
}

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')(
  'trial lifecycle',
  { timeout: 180_000 },
  () => {
    test('variants run apart, are verified by one verifier, and the task stays as it was', async () => {
      const w = await world({
        agents: {
          worker_sonnet: 'trial-work',
          worker_haiku: 'trial-overspend',
          verifier: 'trial-verify-lingers',
        },
      });
      config(w, { verify: { commands: ['test -f work.txt'] } });
      const task = await leafTask(w, 'Add a greeting', '1. work.txt exists\n2. it is committed');

      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet:medium,haiku'} --budget ${'2'} --verifier ${'opus'}`;
      expect(started.ask).toBeNull();
      expect(started.estimate.basis).toBe('none');
      const id = started.trial?.id ?? '';
      expect(id).toMatch(/^tr_/);

      // How a leader waits for its trial (§21.3): events.wait on the trial, woken by its events.
      // JSON form: the `tr_x:done` shorthand is the CLI's business.
      const cond = JSON.stringify({ kind: 'trial', id, states: ['done', 'stopped'] });
      const waited = await w.capArgv(['wait', '--any', cond, '--timeout', '90s', '--json']);
      expect(waited.envelope).toMatchObject({ ok: true, data: { outcome: 'met', index: 0 } });
      const view = await show(w, id);
      expect(view).toMatchObject({ task: task.id, state: 'done', budgetUsd: 2, verifier: 'opus' });

      const [a, b] = view.variants;
      expect(a).toMatchObject({
        variant: 1,
        model: 'sonnet',
        effort: 'medium',
        outcome: 'finished',
        verify: { commands: 'pass', verdict: 'pass', passed: 2, total: 2 },
        branch: `captain/${task.id}-try-1`,
      });
      // work.txt and guard.txt, committed on the variant's own branch.
      expect(a?.diff.files).toBe(2);
      expect(a?.costUsd).toBeGreaterThan(0.19);
      expect(a?.turns).toBeGreaterThanOrEqual(1);
      expect(b).toMatchObject({
        variant: 2,
        model: 'haiku',
        outcome: 'over_budget',
        branch: `captain/${task.id}-try-2`,
        capUsd: 1,
        overCap: true,
      });
      expect(a).toMatchObject({ capUsd: 1, overCap: false });
      expect(b?.verify.verdict).toBeNull();
      // The budget is split: each variant is capped at $1, and the spend adds up across variants.
      expect(view.spentUsd).toBeGreaterThan(1);
      // The verifier is paid from the trial's money too: its $0.03 on top of the variants'.
      const variantsUsd = view.variants.reduce((n, x) => n + (x.costUsd ?? 0), 0);
      expect(view.spentUsd).toBeCloseTo(variantsUsd + 0.03, 2);

      // The worker ran headless, in its variant worktree, with the trial on its run.
      const worker = (
        await w.capJson<{
          run: Run & { trialId?: string; variant?: number };
        }>`run get ${a?.run ?? ''}`
      ).run;
      expect(worker).toMatchObject({ trialId: id, variant: 1, role: 'worker', model: 'sonnet' });
      expect(worker.cwd.endsWith(`${task.id}-try-1`)).toBe(true);

      // A variant may not change its task: the hand-over it tried was refused.
      expect(git(w.repo, 'show', `captain/${task.id}-try-1:guard.txt`)).toBe('refused');
      expect(git(w.repo, 'show', `captain/${task.id}-try-1:work.txt`)).toContain(task.id);
      const after = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
      expect(after.intent).toBe(task.intent);
      // The verifier's verdict is the variant's, not the task's.
      expect((await w.capJson<{ items: unknown[] }>`verdict list ${task.id}`).items).toEqual([]);

      // The verifier was the trial's model for both checks, and saw no model name.
      const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id} --limit 20`)
        .items;
      const verifiers = runs.filter((r) => r.role === 'verifier');
      expect(verifiers.map((r) => r.model)).toEqual(['opus']);
      // Stopped after its verdict, the verifier still reported what it spent.
      expect(verifiers[0]?.costUsd).toBeGreaterThan(0.02);

      const listed = await w.capJson<{
        items: { id: string; state: string }[];
      }>`trial list --task-id ${task.id}`;
      expect(listed.items.map((t) => [t.id, t.state])).toEqual([[id, 'done']]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test("Captain hears the trial's end, not each run; a known-too-small budget is refused", async () => {
      const w = await world({
        agents: { captain: 'captain', worker_haiku: 'trial-work', verifier: 'verify-pass' },
      });
      config(w, { verify: { commands: ['test -f work.txt'] } });
      await w.capJson`captain send ${'hello'}`;
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'haiku'} --budget ${'1'}`;
      const id = started.trial?.id ?? '';
      const cond = JSON.stringify({ kind: 'trial', id, states: ['done'] });
      await w.capArgv(['wait', '--any', cond, '--timeout', '90s', '--json']);

      const rows = async () =>
        (await w.capJson<{ items: { body: string }[] }>`captain history --limit 200`).items.map(
          (m) => m.body,
        );
      await until('the trial news', async () =>
        (await rows()).some((b) => b.includes(`Eval ${id}`) && b.includes('is done')),
      );
      // The variant's worker and its verifier ended too: neither is news on its own.
      expect((await rows()).filter((b) => /^Run \S+ \((worker|verifier)/.test(b))).toEqual([]);

      // History now says one variant of this size costs about $0.20: three won't fit in $0.30.
      const next = await leafTask(w, 'Add a farewell');
      const dry =
        await w.capJson<Started>`trial start ${next.id} --variants ${'a,b,c'} --budget ${'0.3'} --dry-run`;
      expect(dry.estimate.basis).toBe('history');
      const refused =
        await w.cap`trial start ${next.id} --variants ${'a,b,c'} --budget ${'0.3'} --json`;
      expect(refused.code).toBe(7);
      if (refused.envelope?.ok === false) {
        expect(refused.envelope.error.data).toMatchObject({ reason: 'estimate_over_budget' });
      }
      // A model never tried is estimated at its family's floor, not at haiku's $0.20 ...
      const opus = await w.capJson<
        Started & {
          estimate: { perVariantUsd: (number | null)[] };
        }
      >`trial start ${next.id} --variants ${'opus:low'} --budget ${'1'} --dry-run`;
      expect(opus.estimate.perVariantUsd).toEqual([0.25]);
      // ... and a cap below one opus turn is refused (12/19: $0.222 on a $0.10 cap).
      // The dry run refuses it too: a preview must not pass what the start refuses.
      const preview =
        await w.cap`trial start ${next.id} --variants ${'opus:low'} --budget ${'0.2'} --dry-run --json`;
      expect(preview.code).toBe(7);
      const small =
        await w.cap`trial start ${next.id} --variants ${'opus:low'} --budget ${'0.2'} --json`;
      expect(small.code).toBe(7);
      if (small.envelope?.ok === false) {
        expect(small.envelope.error.data).toMatchObject({
          reason: 'cap_below_first_turn',
          model: 'opus',
        });
      }
      expect(
        (await w.capJson<{ items: unknown[] }>`trial list --task-id ${next.id}`).items,
      ).toEqual([]);
    });

    test('dry run estimates; caps, presets and leaf-only are enforced', async () => {
      const w = await world({ agents: { worker: 'trial-work' } });
      config(w, {
        trials: { dailyBudgetUsd: 3, presets: { solo: { variants: ['haiku'], budgetUsd: 1 } } },
      });
      const task = await leafTask(w);

      const dry = await w.capJson<Started>`trial start ${task.id} --preset ${'solo'} --dry-run`;
      expect(dry).toMatchObject({
        trial: null,
        ask: null,
        estimate: { basis: 'none', samples: 0 },
      });
      expect((await w.capJson<{ items: unknown[] }>`trial list`).items).toEqual([]);

      const over =
        await w.cap`trial start ${task.id} --variants ${'sonnet'} --budget ${'5'} --json`;
      expect(over.code).toBe(7);
      expect(over.envelope?.ok).toBe(false);
      if (over.envelope?.ok === false) {
        expect(over.envelope.error.data).toMatchObject({ reason: 'daily_budget', remainingUsd: 3 });
      }

      const five =
        await w.cap`trial start ${task.id} --variants ${'a,b,c,d,e'} --budget ${'1'} --json`;
      expect(five.code).toBe(7);
      // A cap below one turn's cost only measures overspend: $0.05 over two is $0.025 each.
      const tiny =
        await w.cap`trial start ${task.id} --variants ${'sonnet,haiku'} --budget ${'0.05'} --json`;
      expect(tiny.code).toBe(7);
      const noBudget = await w.cap`trial start ${task.id} --variants ${'sonnet'} --json`;
      expect(noBudget.code).toBe(7);

      await w.capJson`task new ${'Child'} --parent ${task.id}`;
      const parent = await w.cap`trial start ${task.id} --preset ${'solo'} --json`;
      expect(parent.code).toBe(7);

      const presets = await w.capJson<{
        presets: Record<string, unknown>;
        spentTodayUsd: number;
        remainingUsd: number;
      }>`trial presets`;
      expect(Object.keys(presets.presets)).toEqual(['solo']);
      expect(presets).toMatchObject({ spentTodayUsd: 0, remainingUsd: 3 });
    });

    test('stop ends the running variants as stopped and keeps what they spent', async () => {
      const w = await world({ agents: { worker: 'trial-slow' } });
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet,haiku'} --budget ${'2'}`;
      const id = started.trial?.id ?? '';
      // Headless Claude reports its cost only when a turn ends, so wait for both to be at work.
      await until('both variants to work', async () => {
        const runs = (await show(w, id)).variants.map((v) => v.run);
        if (runs.some((r) => r === null)) return false;
        for (const r of runs) {
          const run = (await w.capJson<{ run: Run }>`run get ${r ?? ''}`).run;
          if (run.state !== 'working') return false;
        }
        return true;
      });
      // A working variant shows its turns so far, not a blank until it ends.
      expect((await show(w, id)).variants.map((v) => v.turns)).toEqual([1, 1]);
      const stopped = await w.capJson<{ trial: { state: string } }>`trial stop ${id}`;
      expect(stopped.trial.state).toBe('stopped');
      const view = await show(w, id);
      expect(view.variants.map((v) => v.outcome)).toEqual(['stopped', 'stopped']);
      expect(view.spentUsd).toBeGreaterThanOrEqual(0.2);
      for (const v of view.variants) {
        await w.capJson`wait --any ${v.run ?? ''}:exited,killed --timeout 30s`;
      }
      // A stopped trial no longer holds the task: a new one may start.
      const again =
        await w.cap`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'} --dry-run --json`;
      expect(again.code).toBe(0);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test("a variant's question names its trial and holds the variant until answered", async () => {
      const w = await world({ agents: { worker: 'trial-asks' } });
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      const id = started.trial?.id ?? '';
      let ask: Ask | undefined;
      await until('the variant to ask', async () => {
        ask = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items[0];
        return ask !== undefined;
      });
      expect(ask?.body).toMatch(/^\[trial tr_[0-9a-f]{8}\] Which port/);
      // Idle with its question open, the variant is not over.
      await new Promise((r) => setTimeout(r, 1500));
      expect((await show(w, id)).state).toBe('running');
      await w.capJson`trial stop ${id}`;
      expect((await show(w, id)).variants[0]?.outcome).toBe('stopped');
    });

    test('a variant that waits for its answer inside its turn shows that it asked', async () => {
      // Real eval (12/22): only a turn that ended counted as waiting, so this read `running`.
      const w = await world({ agents: { worker: 'trial-waits', verifier: 'verify-pass' } });
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      const id = started.trial?.id ?? '';
      const outcome = async () => (await show(w, id)).variants[0]?.outcome;
      await until('the variant to have asked', async () => (await outcome()) === 'asked');
      const runs = await w.capJson<{ items: Run[] }>`run list --limit 50`;
      expect(runs.items.find((r) => r.taskId === task.id)?.state).toBe('working');
      const [ask] = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
      await w.capJson`ask answer ${ask?.id ?? ''} --text ${'8080'}`;
      await until('the variant to run again', async () => (await outcome()) === 'running');
      await until('the trial to end', async () => (await show(w, id)).state === 'done', 60_000);
      expect(await outcome()).toBe('finished');
    });

    test('a turn that ends in an error ends its variant, with what Claude said', async () => {
      // Exploratory P23 (12/22): Claude refused the model, the run sat `errored` at its prompt, and
      // the variant showed as running for good, so nothing in the trial could be picked.
      const w = await world({
        agents: { worker: 'knows-models', worker_sonnet: 'trial-work', verifier: 'knows-models' },
      });
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet,claude-ghost-9'} --budget ${'2'} --verifier ${'claude-ghost-9'}`;
      const id = started.trial?.id ?? '';
      await until('the trial to end', async () => (await show(w, id)).state === 'done', 90_000);
      const [works, refused] = (await show(w, id)).variants;
      expect(refused).toMatchObject({ outcome: 'failed', verify: { verdict: null } });
      expect(refused?.verify.summary).toContain('issue with the selected model (claude-ghost-9)');
      // The verifier's error ends its check the same way: the work is there, without a verdict.
      expect(works).toMatchObject({ outcome: 'finished', verify: { verdict: null } });
      expect(works?.verify.summary).toContain('issue with the selected model (claude-ghost-9)');
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'the only one that ran'}`;
    });

    test('a running trial refuses a second one on the same task', async () => {
      const w = await world({ agents: { worker: 'trial-slow' } });
      const task = await leafTask(w);
      const first =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      const second =
        await w.cap`trial start ${task.id} --variants ${'haiku'} --budget ${'1'} --json`;
      expect(second.code).toBe(4);
      await w.capJson`trial stop ${first.trial?.id ?? ''}`;
    });

    test('a done task is tried from where it started, and a variant that changes nothing fails', async () => {
      // Luke 12/21: an Eval on a finished task started every variant at the task's HEAD, which
      // already held the work; sonnet found it done, changed nothing, and the verifier passed it.
      const w = await world({
        agents: { worker: 'commit-task', worker_sonnet: 'says-done', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add greeting'} --phase approved --brief ${'say hi'} --acceptance ${'hi.txt exists'}`;
      await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the task to be done', async () =>
        Promise.resolve(
          (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done',
        ),
      );
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      const id = started.trial?.id ?? '';
      await until('the trial to end', async () => (await show(w, id)).state === 'done', 90_000);
      const v = (await show(w, id)).variants[0];
      // The variant's worktree is cut where the task began: the task's own file is not there.
      const dir = join(w.home, 'worktrees', `${task.id}-try-1`);
      expect(existsSync(join(dir, `${task.id}.txt`))).toBe(false);
      expect(v).toMatchObject({
        outcome: 'finished',
        verify: { commands: 'none', verdict: 'fail', passed: null, total: null },
        diff: { files: 0, insertions: 0, deletions: 0 },
      });
      expect(v?.verify.summary).toContain('changed nothing');

      // The task's own work is the #0 baseline: its one file, and the verifier's pass.
      const shown = await w.capJson<TrialView & { baseline: Baseline | null }>`trial show ${id}`;
      expect(shown.baseline).toMatchObject({
        branch: `captain/${task.id}`,
        diff: { files: 1, insertions: 1, deletions: 0 },
        verdict: { verdict: 'pass' },
      });
      const vsOriginal = await w.capJson<{
        files: { path: string }[];
      }>`trial diff ${id} --a ${'1'} --original`;
      expect(vsOriginal.files.map((f) => f.path)).toEqual([`${task.id}.txt`]);

      // Nobody picked it, so its branch and worktree stay; another trial numbers past them.
      const again =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      const id2 = again.trial?.id ?? '';
      await until(
        'the second trial to end',
        async () => (await show(w, id2)).state === 'done',
        90_000,
      );
      expect((await show(w, id2)).variants[0]?.branch).toBe(`captain/${task.id}-try-2`);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a trial started while the finished task still stops its worker waits for it', async () => {
      // The worker outlives its closed terminal, so stopping it takes a few seconds. CI 12/22: a
      // trial started in that moment was refused over the live run.
      const w = await world({ agents: { worker: 'survives-hup', worker_sonnet: 'trial-work' } });
      const task = await leafTask(w);
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until(
        'the worker to work',
        async () => (await w.capJson<{ run: Run }>`run get ${run.id}`).run.state === 'working',
      );
      const { task: now } = await w.capJson<{ task: Task }>`task get ${task.id}`;
      await w.capJson`task set ${task.id} --intent done --expect-version ${now.version}`;
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'}`;
      expect(started.trial?.id).toBeTruthy();
      const old = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
      expect(['exited', 'stopped', 'failed', 'killed']).toContain(old.state);
    });

    test('work a variant left uncommitted is committed for it; caches are not counted', async () => {
      const w = await world({
        agents: {
          worker_sonnet: 'trial-work',
          worker_haiku: 'trial-leaves-untracked',
          verifier: 'trial-verify-lingers',
        },
      });
      const task = await leafTask(w);
      const started =
        await w.capJson<Started>`trial start ${task.id} --variants ${'sonnet,haiku'} --budget ${'2'}`;
      const id = started.trial?.id ?? '';
      await until('the trial to end', async () => (await show(w, id)).state === 'done', 90_000);
      const two = (await show(w, id)).variants[1];
      expect(two?.diff).toEqual({ files: 1, insertions: 1, deletions: 0 });
      const dir = join(w.home, 'worktrees', `${task.id}-try-2`);
      expect(git(dir, 'status', '--porcelain', '--untracked-files=no')).toBe('');
      expect(git(dir, 'log', '-1', '--format=%s')).toContain('committed by Captain');
      expect(git(dir, 'ls-files')).not.toContain('__pycache__');
      const pair = await w.capJson<{
        files: { path: string }[];
      }>`trial diff ${id} --a ${'1'} --b ${'2'}`;
      expect(pair.files.map((f) => f.path)).toContain('note.txt');
    });
  },
);
