import { createCore, openDb, type Ctx } from '@captain/core';
import {
  RunIdSchema,
  type Actor,
  type Event,
  type Run,
  type RunId,
  type RunState,
  type TaskId,
} from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import {
  CHECKER_POLICY,
  PlanCheckService,
  checkerBrief,
  type EarlierFinding,
  type StoredFinding,
} from '../src/domains/plans/check.ts';
import type { StartRunRequest } from '../src/domains/runs/index.ts';
import { quietLog } from './helpers.ts';

const now = () => new Date().toISOString();
const ctx = (actor: Ctx['actor'] = 'user'): Ctx => ({ actor, now: now() });
const tick = () => new Promise((r) => setTimeout(r, 0));

function setup() {
  const core = createCore(openDb(':memory:'));
  const bus = new Bus();
  const publish = <T extends { events: readonly Event[] }>(out: T): T => {
    bus.emit('core.events', out.events);
    return out;
  };
  const started: StartRunRequest[] = [];
  const startedRuns: RunId[] = [];
  const stopped: RunId[] = [];
  const sent: { runId: RunId; text: string }[] = [];
  const captain: string[] = [];
  const findings: { runId: RunId; f: StoredFinding }[] = [];
  const earlier: EarlierFinding[] = [];
  /** Tasks in a draft tree Captain made. */
  const captainDrafts = new Set<TaskId>();
  let n = 0;
  const setRun = (id: string, to: RunState) => {
    publish(
      core.cmd.runs.transition(ctx(), { id: RunIdSchema.parse(id), to, confidence: 'certain' }),
    );
    bus.emit('run.changed', core.query.runs.get({ id }).run);
  };
  const makeRun = (taskId: TaskId | null, role: Run['role']): Run => {
    const { run } = publish(
      core.cmd.runs.create(ctx(), {
        taskId,
        role,
        adapter: 'claude-code',
        model: 'haiku',
        cwd: '/wt',
        runToken: `tok-${++n}-0123456789abcdef`,
        logPath: '/tmp/x.log',
      }),
    ).result;
    setRun(run.id, 'starting');
    return core.query.runs.get({ id: run.id }).run;
  };
  const svc = new PlanCheckService({
    core: () => core,
    startRun: (req) => {
      started.push(req);
      const run = makeRun(req.taskId, req.role);
      startedRuns.push(run.id);
      return Promise.resolve(run);
    },
    stopRun: (runId) => {
      stopped.push(runId);
      setRun(runId, 'exited');
      return Promise.resolve();
    },
    sendToRun: (runId, text) => {
      sent.push({ runId, text });
      return Promise.resolve();
    },
    tellCaptain: (text) => {
      captain.push(text);
      return Promise.resolve();
    },
    findingsHint: () => 'See the notes.',
    captainDraft: (id) => captainDrafts.has(id),
    openFindings: () => earlier,
    placeOf: () => Promise.resolve({ path: '/wt', plain: false }),
    addFinding: (runId, f) => findings.push({ runId, f }),
    bus,
    log: quietLog,
    now,
    model: 'haiku',
    onSubmit: true,
  });
  svc.start();
  const task = (title: string, extra: Record<string, unknown> = {}) =>
    publish(core.cmd.tasks.create(ctx(), { title, ...extra })).result.task;
  const notes = (id: TaskId) =>
    core.query.tasks
      .history({ id, limit: 100 })
      .items.filter((i) => i.type === 'task.logged')
      .map((i) => i.text.replace(/^note: /, ''));
  return {
    core,
    svc,
    earlier,
    captainDrafts,
    started,
    startedRuns,
    stopped,
    sent,
    captain,
    findings,
    setRun,
    makeRun,
    task,
    notes,
  };
}

function splitTree(s: ReturnType<typeof setup>) {
  const root = s.task('Ship login');
  const api = s.task('API', {
    parentId: root.id,
    brief: 'Add /login',
    acceptance: '200 on good creds',
  });
  const ui = s.task('UI', { parentId: root.id, brief: 'Build the form', acceptance: 'works well' });
  return { root, api, ui };
}

describe('plan check', () => {
  test('starts a read-only verifier-role run on the checked task with the split in its brief', async () => {
    const s = setup();
    const { root } = splitTree(s);
    const out = await s.svc.check(root.id, undefined, 'user');
    expect(out.taskId).toBe(root.id);
    const [req] = s.started;
    expect(req).toMatchObject({
      taskId: root.id,
      role: 'verifier',
      purpose: 'plan_check',
      model: 'haiku',
      cwd: '/wt',
      policy: CHECKER_POLICY,
    });
    expect(req?.brief).toMatch(/Build the form/);
    expect(req?.brief).toMatch(/capi plan checked/);
    expect(CHECKER_POLICY.readOnlyCwd).toBe(true);
    expect(s.notes(root.id)[0]).toMatch(/^plan check started \(haiku/);
  });

  test('refuses a task with nothing under it, and a second check of the same tree', async () => {
    const s = setup();
    const lone = s.task('Alone');
    await expect(s.svc.check(lone.id, undefined, 'user')).rejects.toMatchObject({
      code: 'validation',
    });
    const { root, api } = splitTree(s);
    s.task('API tests', { parentId: api.id });
    await s.svc.check(api.id, 'sonnet', 'user');
    await expect(s.svc.check(root.id, undefined, 'user')).rejects.toMatchObject({
      code: 'conflict',
    });
  });

  test('findings: inside the split only; a quote must be in its field; node drops the quote', async () => {
    const s = setup();
    const { root, api, ui } = splitTree(s);
    const other = s.task('Other tree');
    s.task('child', { parentId: other.id });
    const { runId } = await s.svc.check(root.id, undefined, 'user');

    expect(() =>
      s.svc.finding(runId, { taskId: other.id, kind: 'unclear', field: 'node', body: 'x' }),
    ).toThrow(/not part of the split/);
    expect(() =>
      s.svc.finding(runId, { taskId: ui.id, kind: 'unverifiable', field: 'acceptance', body: 'x' }),
    ).toThrow(/--quote is required/);
    expect(() =>
      s.svc.finding(runId, {
        taskId: ui.id,
        kind: 'unverifiable',
        field: 'acceptance',
        quote: 'not there',
        body: 'x',
      }),
    ).toThrow(/does not contain/);

    s.svc.finding(runId, {
      taskId: ui.id,
      kind: 'unverifiable',
      field: 'acceptance',
      quote: 'works well',
      body: 'say what to run',
    });
    const last = s.svc.finding(runId, {
      taskId: api.id,
      kind: 'dependency',
      field: 'node',
      quote: 'ignored',
      body: 'needs the UI schema',
    });
    expect(last.findings).toBe(2);
    expect(s.findings.map((x) => [x.runId, x.f.taskId, x.f.quote])).toEqual([
      [runId, ui.id, 'works well'],
      [runId, api.id, undefined],
    ]);

    // Only the checker that was started records findings.
    const stranger = s.makeRun(root.id, 'verifier');
    expect(() =>
      s.svc.finding(stranger.id, { taskId: api.id, kind: 'unclear', field: 'node', body: 'x' }),
    ).toThrow(/running plan check/);
  });

  test('checked: logs the summary, stops the checker, tells the agent that asked', async () => {
    const s = setup();
    const { root } = splitTree(s);
    const leader = s.makeRun(root.id, 'leader');
    const asker: Actor = `run:${leader.id}`;
    const { runId } = await s.svc.check(root.id, undefined, asker);
    s.svc.checked(runId, 'Sound.');
    await tick();
    expect(s.notes(root.id)).toContain('plan check done: 0 findings. Sound.');
    // It keeps its turn (its cost arrives at the end of it), and a finding sent after still counts.
    expect(s.stopped).toEqual([]);
    expect(
      s.svc.finding(runId, { taskId: root.id, kind: 'unclear', field: 'node', body: 'late' })
        .findings,
    ).toBe(1);
    expect(() => s.svc.checked(runId, 'twice')).toThrow(/already has its summary/);
    s.setRun(runId, 'idle');
    await tick();
    expect(s.stopped).toEqual([runId]);
    expect(s.started).toHaveLength(1);
    expect(s.sent.map((m) => m.runId)).toEqual([leader.id]);
    expect(s.sent[0]?.text).toMatch(/^\[captain\] Plan check of .*Sound\./);
    expect(() => s.svc.checked(runId, 'again')).toThrow(/running plan check/);

    // Captain asked: Captain hears it.
    s.earlier.push({ taskId: root.id, kind: 'unclear', body: 'the top task has no brief' });
    const { runId: second } = await s.svc.check(root.id, undefined, 'captain');
    expect(s.started[1]?.brief).toMatch(
      /## Already reported[\s\S]*\[unclear\] the top task has no brief/,
    );
    s.svc.checked(second, 'Still sound.');
    await tick();
    expect(s.captain).toEqual([expect.stringMatching(/Still sound\.\nSee the notes\./)]);
  });

  test('a checker that goes idle without `checked` is run once more, then the check closes', async () => {
    const s = setup();
    const { root, api } = splitTree(s);
    const { runId } = await s.svc.check(root.id, undefined, 'user');
    s.svc.finding(runId, { taskId: api.id, kind: 'parallel', field: 'node', body: 'x' });
    s.setRun(runId, 'idle');
    await tick();
    await tick();
    expect(s.started).toHaveLength(2);
    expect(s.started[1]?.brief).toMatch(/already left 1 finding/);
    const again = s.core.query.runs.list({ taskId: root.id, limit: 10 }).items[0];
    expect(again?.id).not.toBe(runId);
    s.setRun(again?.id ?? '', 'idle');
    await tick();
    await tick();
    expect(s.started).toHaveLength(2);
    expect(s.notes(root.id).at(-1)).toMatch(
      /^plan check stopped without a summary .*: 1 finding left/,
    );
  });

  test("on Captain's own draft Captain hears the findings with what to do, whoever ran the check", async () => {
    const s = setup();
    const { root, api } = splitTree(s);
    s.captainDrafts.add(root.id);
    const { runId } = await s.svc.check(root.id, undefined, 'captain');
    s.svc.finding(runId, { taskId: api.id, kind: 'order', field: 'node', body: 'add the dep' });
    s.svc.checked(runId, 'One order gap.');
    await tick();
    expect(s.captain).toHaveLength(1);
    const own = s.captain[0] ?? '';
    expect(own).toMatch(/^Plan check of "Ship login" \(t_\w+\): plan check done: 1 finding\./);
    expect(own).toMatch(/your own draft[\s\S]*without asking them first/);
    expect(own).toMatch(/capi comment list --root-id t_\w+ --state open/);
    expect(own).toMatch(/capi task block <first> <then>/);
    expect(own).toMatch(/capi comment resolve <thread>/);
    expect(own).toMatch(/disagree[\s\S]*leave it open/);
    expect(own).toMatch(/do not submit it again/);
    expect(own).not.toMatch(/Nothing in the tree was changed/);
    expect(own).not.toMatch(/The person ran/);

    // The person pressed K on Captain's draft: Captain still hears it, and that they ran it.
    s.setRun(runId, 'idle');
    await tick();
    const { runId: byPerson } = await s.svc.check(root.id, undefined, 'user');
    s.svc.checked(byPerson, 'Sound.');
    await tick();
    expect(s.captain[1]).toMatch(
      /The person ran this check on your draft\. No findings: nothing to change/,
    );

    // The person's own split, checked by them: nothing goes to Captain.
    s.captainDrafts.clear();
    s.setRun(byPerson, 'idle');
    await tick();
    const { runId: theirs } = await s.svc.check(root.id, undefined, 'user');
    s.svc.checked(theirs, 'Sound.');
    await tick();
    expect(s.captain).toHaveLength(2);
    expect(s.sent).toEqual([]);
  });

  test('the brief nests subtasks and names dependencies', () => {
    const s = setup();
    const { root, api, ui } = splitTree(s);
    s.core.cmd.tasks.addDep(ctx(), { blockerId: api.id, blockedId: ui.id });
    const { nodes, deps } = s.core.query.tasks.tree({ rootId: root.id });
    const brief = checkerBrief(root.id, nodes, deps, null, true);
    expect(brief).toMatch(/### t_\w+ Ship login/);
    expect(brief).toMatch(/#### t_\w+ UI\n\nsize: not set · depends on: t_\w+ API/);
    expect(brief).toMatch(/no repository/);
  });

  test('after Captain submits: checked once; not for a person, not while a check runs', async () => {
    const s = setup();
    const { root } = splitTree(s);
    await s.svc.afterSubmit(root.id, 'user');
    expect(s.started).toHaveLength(0);
    await s.svc.afterSubmit(root.id, 'captain');
    await s.svc.afterSubmit(root.id, 'captain');
    expect(s.started).toHaveLength(1);
    // Captain fixes the findings and submits again: no second automatic check (it looped, #194).
    const auto = s.startedRuns[0] ?? '';
    s.svc.checked(RunIdSchema.parse(auto), 'Sound.');
    s.setRun(auto, 'idle');
    await tick();
    await s.svc.afterSubmit(root.id, 'captain');
    expect(s.started).toHaveLength(1);
    // A tree with nothing to check: logged, never thrown at the submit.
    const lone = s.task('Alone');
    await expect(s.svc.afterSubmit(lone.id, 'captain')).resolves.toBeUndefined();
  });

  test('the brief carries the plan prose and asks for order findings', () => {
    const s = setup();
    const { root } = splitTree(s);
    const { nodes, deps } = s.core.query.tasks.tree({ rootId: root.id });
    const brief = checkerBrief(
      root.id,
      nodes,
      deps,
      null,
      false,
      [],
      'First the API, then the UI.',
    );
    expect(brief).toMatch(/## The plan's prose[\s\S]*First the API, then the UI\./);
    expect(brief).toMatch(/- order: /);
    expect(checkerBrief(root.id, nodes, deps, null, false)).not.toMatch(/plan's prose/);
  });
});
