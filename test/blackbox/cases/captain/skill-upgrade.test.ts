// The plan's prose step (12/20) is a rule in the task-sizing skill. The daemon writes that
// skill once and keeps a file the person edited; a file still byte-for-byte an earlier default
// is brought up to date, else an install made before the rule never gets it. Rust daemon only:
// the frozen TS daemon never rewrites the file. Later edits to the default (criteria one per line,
// talking new work through first, handing complex plans to the tree's leader, sizing by session) are taken out first, so
// EARLIER stays the 12/20 default that skills.rs lists.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { REPO_ROOT, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const RULE = "write the plan's prose";
/** In today's default only: work is sized by what one session holds, not by its parts (12/21). */
const NEWEST = 'Size the work, not the spec.';
const CURRENT = readFileSync(
  join(REPO_ROOT, 'rust/crates/captain-daemon/src/domains/captain/task_sizing.md'),
  'utf8',
);
/** Added 12/24 (one command on a PR needs no task); skills.rs takes it out the same way. */
const WITHOUT_PR_ORDERS = (() => {
  const start = CURRENT.indexOf('## No task: one thing on a PR');
  const end = CURRENT.indexOf('## Simple: one task, run it now', start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the rule for one thing on a PR');
  return `${CURRENT.slice(0, start)}${CURRENT.slice(end)}`;
})();
/** Added 12/24 (model and effort by the size of the work); skills.rs takes it out the same way. */
const WITHOUT_MODELS = (() => {
  const start = WITHOUT_PR_ORDERS.indexOf('## Model and effort: no more than the work needs');
  const end = WITHOUT_PR_ORDERS.indexOf('## Complex: plan first', start);
  const now =
    '--phase approved --model <m> --effort <e> --brief "<what>"\n--acceptance "<how we know>"` (model and effort: see below),\nthen';
  if (start < 0 || end < 0 || !WITHOUT_PR_ORDERS.includes(now)) {
    throw new Error('task_sizing.md lost the model rules');
  }
  return `${WITHOUT_PR_ORDERS.slice(0, start)}${WITHOUT_PR_ORDERS.slice(end)}`.replace(
    now,
    '--phase approved --brief "<what>" --acceptance "<how we know>"`,\nthen',
  );
})();
/** Changed 12/24 (findings go to the leader, not the person); skills.rs swaps the old block back the same way. */
const FINDINGS_TOLD = (() => {
  const old = readFileSync(
    join(
      REPO_ROOT,
      'rust/crates/captain-daemon/src/domains/captain/testdata/task_sizing_hand_split_1223.md',
    ),
    'utf8',
  );
  const start = WITHOUT_MODELS.indexOf('If the person made the subtasks and asks what');
  const end = WITHOUT_MODELS.indexOf('## Always', start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the hand-split section');
  return `${WITHOUT_MODELS.slice(0, start)}${old}${WITHOUT_MODELS.slice(end)}`;
})();
/** Added 12/23 (a follow-up goes into the tree it belongs to); taken out next. */
const WITHOUT_TREES = (() => {
  const start = FINDINGS_TOLD.indexOf('## First: does it belong to a tree you already have?');
  const end = FINDINGS_TOLD.indexOf('## Talk it through first', start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the existing-tree section');
  return `${FINDINGS_TOLD.slice(0, start)}${FINDINGS_TOLD.slice(end)}`;
})();
/** Changed 12/22 (the terminal UI is gone); skills.rs swaps the old words back the same way. */
const NAMING_TUI = (() => {
  const now = 'A task the person made themselves as a draft is theirs to\n';
  if (!WITHOUT_TREES.includes(now)) throw new Error('task_sizing.md lost the own-draft rule');
  return WITHOUT_TREES.replace(
    now,
    'A task the person made themselves as a draft ("新主任务" in the TUI with 先做计划) is theirs to\n',
  );
})();
/** Added 12/22 (a plan-first message from the New task page is a go-ahead); taken out first. */
const PAGE_GO =
  / {2}A message that starts with "新任务，先做计划"[\s\S]*?and the person reviews it\.\n/;
/** Added after the prose step; skills.rs takes it out the same way. */
const ONE_PER_LINE =
  '  Several criteria are a numbered list, one per line ("1. …", a line break, "2. …"), never\n  several on one line.\n';
/**
 * The default as shipped until 12/20: today's without the one-per-line rule and without the prose
 * step (Luke 12/20).
 */
/** Changed 12/21 (size by one session, not by parts); skills.rs swaps the old block back the same way. */
const PART_SIZING = (() => {
  const old = readFileSync(
    join(
      REPO_ROOT,
      'rust/crates/captain-daemon/src/domains/captain/testdata/task_sizing_sizes_1221.md',
    ),
    'utf8',
  );
  const start = NAMING_TUI.indexOf('## Simple: one task, run it now');
  const end = NAMING_TUI.indexOf('Do: create the top-level task without `--phase`', start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the sizing rules');
  return `${NAMING_TUI.slice(0, start)}${old}${NAMING_TUI.slice(end)}`.replace(
    '- When unsure whether one session is enough, propose simple and say why it might not be; the\n  person can still say 先做计划.\n',
    '- When unsure, choose complex.\n',
  );
})();
/** Added 12/21 (the tree's leader writes a complex plan); skills.rs swaps the old block back the same way. */
const OWN_PLANS = (() => {
  const old = readFileSync(
    join(
      REPO_ROOT,
      'rust/crates/captain-daemon/src/domains/captain/testdata/task_sizing_complex_1221.md',
    ),
    'utf8',
  );
  const start = PART_SIZING.indexOf('Do: create the top-level task without `--phase`');
  const end = PART_SIZING.indexOf('### When the person split it themselves', start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the leader-plans paragraph');
  return `${PART_SIZING.slice(0, start)}${old}${PART_SIZING.slice(end)}`;
})();
/** Added 12/21 (talk new work through before creating tasks); skills.rs takes it out the same way. */
const WITHOUT_TALK = (() => {
  const start = OWN_PLANS.indexOf('## Talk it through first');
  const end = OWN_PLANS.indexOf("## The person's", start);
  if (start < 0 || end < 0) throw new Error('task_sizing.md lost the talk-first section');
  if (!PAGE_GO.test(OWN_PLANS)) throw new Error('task_sizing.md lost the New task page rule');
  return `${OWN_PLANS.slice(0, start)}${OWN_PLANS.slice(end)}`
    .replace(PAGE_GO, '')
    .replace('started now),\n  with no talk first.', 'started now).')
    .replace('"write the plan": the complex', '"plan it": the complex')
    .replace(' If the scope is still unclear, talk it through\n  first as above.', '');
})();
const EARLIER = (() => {
  if (!WITHOUT_TALK.includes(ONE_PER_LINE)) {
    throw new Error('task_sizing.md lost the one-per-line rule');
  }
  const base = WITHOUT_TALK.replace(ONE_PER_LINE, '');
  const start = base.indexOf(RULE);
  const end = base.indexOf('Then run\n', start) + 'Then run\n'.length;
  return `${base.slice(0, start)}run\n${base.slice(end)}`
    .replace(
      ' Never skip these two steps, however long the\nconversation has been: without them the person gets a bare tree with no plan and no check, and\nsubmit refuses a tree with subtasks and no prose.',
      '',
    )
    .replace(
      'Then write the prose and submit the plan (`capi plan prose …`, then `capi plan submit <root>`)',
      'Then submit the plan (`capi plan submit <root>`)',
    );
})();

async function until(what: string, fn: () => boolean, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

describe.skipIf(!realDaemonAvailable())('task-sizing skill upgrade', { timeout: 90_000 }, () => {
  test.each([
    ['an untouched earlier default is updated', EARLIER, CURRENT],
    ['an edited skill is kept', `${EARLIER}\n- Mine.\n`, `${EARLIER}\n- Mine.\n`],
  ])('%s', async (_name, before, after) => {
    const w = await world({ agents: { captain: 'captain' } });
    const skill = join(w.home, 'skills', 'task-sizing', 'SKILL.md');
    mkdirSync(join(w.home, 'skills', 'task-sizing'), { recursive: true });
    writeFileSync(skill, before);
    await w.capJson`captain send ${'hello'}`;
    const inputs = () =>
      w
        .agentLog()
        .filter((e) => e.t === 'input')
        .map((e) => String(e['text']));
    await until('the first message', () => inputs().length >= 1);
    expect(readFileSync(skill, 'utf8')).toBe(after);
    // Captain's instructions carry the skill's text as it is after the upgrade.
    const args = (w.agentLog().find((e) => e.t === 'start')?.['args'] ?? []) as string[];
    const instructions = args[args.indexOf('--append-system-prompt') + 1] ?? '';
    expect(instructions.includes(NEWEST)).toBe(after === CURRENT);
  });
});
