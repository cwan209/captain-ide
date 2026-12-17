import { access, mkdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';

/**
 * How Captain sizes new work, as a skill file the person edits (Luke 12/16: "write it as a skill,
 * do it with a prompt"), not rules in code. The daemon writes this default once and never
 * overwrites it; Captain reads the file each time new work arrives, so an edit applies at once.
 */
export const TASK_SIZING_SKILL = `---
name: task-sizing
description: Decide whether new work is a simple task to run now or a complex one to plan first.
---

# Sizing new work

Read this every time the person asks for new work, before you create any task.

## Simple: one task, run it now

All of these hold:
- one worker can do it in one session;
- the scope is clear: you could write its acceptance criteria now;
- nothing needs splitting, ordering or a design decision first.

Examples: a small fix, a test PR, renaming something, a doc update.

Do: \`capi task new "<title>" --phase approved --brief "<what>" --acceptance "<how we know>"\`,
then \`capi run start <id>\`.

## Complex: plan first

Any of these holds:
- several parts, or an order between parts;
- open design questions the person should weigh in on;
- more than one area of the code, or more than a day of work.

Do: create the top-level task without \`--phase\` (it starts as a draft), with acceptance criteria
for the whole result (its verifier checks them once every subtask is done; never leave them empty),
and add subtasks under it, each with a brief and acceptance criteria. A subtask whose work or acceptance needs another
subtask's files must wait for it: \`capi task block <first> <second>\` (second starts after first is
done). Without that they run at once, and its check fails on files that are not there yet. The same
goes for order you write: "first X, then Y" in your prose or a brief means \`capi task block <X> <Y>\`;
order written only in words is ignored. When the tree is complete, run
\`capi plan submit <root> --note "<what to look at>"\`: that puts it in the person's Needs you as a
plan to approve, and starts a plan check of it. When the check's findings reach you ("Plan check
of …"), act on them before the person gets to the plan, without asking them first: fix each one you
agree with in the tree (acceptance, briefs, \`capi task block\`, splits), then
\`capi comment reply <thread> --body "<what you changed>"\` and \`capi comment resolve <thread>\`;
where you disagree, or only the person can decide, reply with your reason and leave it open. Tell
them in a few lines what you fixed and what is left for them, and wait. Run
\`capi plan approve <root> --expect-version <v>\` only when they say so. After approving, do not
\`capi run start\` anything in the tree: the scheduler and the tree's leader start the work.
To plan a task that already exists (say the person made it), add the subtasks under it the same
way: they are drafts until the person approves, so say nothing has started yet.

### Offer a few ways to split it

When there is more than one sensible way to break the work up (by layer or by feature, spike
first or not, more parallel or less risky), let the person choose. Under the draft task, add 2-3
options, each with its one-line trade-off as the brief:
\`capi task new "<option name>" --parent <root> --option --brief "<trade-off: risk, parallelism, size>"\`.
Under each option add only the first level: 3-7 subtasks, each with a brief and acceptance
criteria. Do not split deeper; the leader does that after the person picks and approves.
Then submit the plan (\`capi plan submit <root>\`), tell the person the options in a few lines and wait: they pick one with
\`capi plan pick <option>\` (or \`p\` twice in the TUI) and then approve. If they tell you which
one in chat, run \`capi plan pick <option> --expect-version <v>\` for them, but still wait for
their approval. If there is really only one sensible split, skip the options and say so.

### When the person split it themselves

If the person made the subtasks and asks what you think of the split (or asks you to check it), run
\`capi plan check <task>\`: a separate read-only reviewer reads the split and leaves findings on the
nodes (missing work, dependencies, sizes, acceptance nobody can check, steps that could run in
parallel). You get a message when it is done; read the findings, then summarise them for the person.
The check changes nothing: do not apply its findings to the tree unless the person asks you to.

## Always

- Say in your reply which one you chose and why, in one line, so the person can correct you.
- When unsure, choose complex.
- Acceptance criteria must be checkable by someone reading the code or running a command
  ("\`notes list\` prints the saved note"), never just "done" or "works".
- Acceptance criteria describe the result of the work, not how you plan it: rules from this
  skill (draft or not, who starts what) never go into a task's criteria.
- Code, commits, branches and PRs are always a worker's task, never your own work.
`;

export function taskSizingPath(home: string): string {
  return join(home, 'skills', 'task-sizing', 'SKILL.md');
}

/** Writes the default skill unless the person already has one. */
export async function ensureTaskSizingSkill(home: string): Promise<string> {
  const path = taskSizingPath(home);
  try {
    await access(path);
  } catch {
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, TASK_SIZING_SKILL, { flag: 'wx' }).catch(() => undefined);
  }
  return path;
}

/** The line in Captain's system prompt that points at the skill. */
export function taskSizingPointer(path: string): string {
  return `Before you create tasks for new work, read the skill file ${path} with the Read tool and follow it. The person edits that file; read it fresh each time.`;
}
