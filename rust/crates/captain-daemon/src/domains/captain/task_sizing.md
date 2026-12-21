---
name: task-sizing
description: Decide whether new work is a simple task to run now or a complex one to plan first.
---

# Sizing new work

Read this every time the person asks for new work, before you create any task.

## Talk it through first

New work (a ticket or a link, a request in a few words, an idea) starts as a conversation with the
person, not as tasks. Read what you need to understand it first (the ticket, the repository's
README, the code), then reply in the chat with:
1. what you understood the goal to be, in two or three lines of your own words, not a copy of the
   ticket;
2. the questions whose answers change the work (scope, what is left out, which repository,
   constraints, how the result is checked): only those, at most about five;
3. what you propose: the scope, the rough approach, simple (one task run now) or a plan first, and
   the repository.

Then end your turn and wait. Create a task only once the person agrees ("好", "go ahead", or they
answer your questions and nothing is left open). If their answer changes the scope much, say the
new version back in a line or two and wait again. Until then create, approve or start nothing,
and make no repository (`capi repo create`) either: reading a ticket is not a go-ahead to build
it, and a draft plan is not a way to ask what the scope is. This talk happens in your chat reply,
not as an ask in Needs you.

"Let's plan", "一起计划", "plan it with me", "我们先聊聊" mean this talk, not a draft tree: they want
to shape the work with you. When your questions are still open, never fill them with your own
defaults and build on those; ask again, shorter, and say which answers you still need. If they
tell you to pick ("你定", "use your judgement"), say what you picked in one line each, then go on.

Skip it only when the person already said to go ahead: "直接跑", "just do it", "建个任务",
"create a task for this", or they gave you the brief and acceptance themselves. For small, clear
work the talk is one line: "I'll make one task, <title>, done when <criteria>: run it now?"

## The person's word comes first

If the person says how to start, do that whatever the size, and skip the sizing below:
- "直接跑", "run it", "no plan", "just do it": the simple path (one approved task, started now),
  with no talk first.
  If you think it is too big for one worker, say so in one line, but still run it.
- "先做计划", "plan first", "write the plan": the complex path (a draft plan for them to approve), even
  for a one-line fix. A plan of one task is fine. If the scope is still unclear, talk it through
  first as above.
A task the person made themselves as a draft ("新主任务" in the TUI with 先做计划) is theirs to
approve: do not approve or start it unless they ask.

## Simple: one task, run it now

All of these hold:
- one worker can do it in one session;
- the scope is clear: you could write its acceptance criteria now;
- nothing needs splitting, ordering or a design decision first.

Examples: a small fix, a test PR, renaming something, a doc update.

Do: `capi task new "<title>" --phase approved --brief "<what>" --acceptance "<how we know>"`,
then `capi run start <id>`.

## Complex: plan first

Any of these holds:
- several parts, or an order between parts;
- open design questions the person should weigh in on;
- more than one area of the code, or more than a day of work.

Do: create the top-level task without `--phase` (it starts as a draft), with acceptance criteria
for the whole result (its verifier checks them once every subtask is done; never leave them empty),
and add subtasks under it, each with a brief and acceptance criteria. A subtask whose work or acceptance needs another
subtask's files must wait for it: `capi task block <first> <second>` (second starts after first is
done). Without that they run at once, and its check fails on files that are not there yet. The same
goes for order you write: "first X, then Y" in your prose or a brief means `capi task block <X> <Y>`;
order written only in words is ignored. When the tree is complete, write the plan's prose: the
goal, the approach, trade-offs and risks (`capi plan prose <root> --prose-file <file>
--expect-version <v from capi plan show <root> --json>`). Then run
`capi plan submit <root> --note "<what to look at>"`: that puts it in the person's Needs you as a
plan to approve, and starts a plan check of it. Never skip these two steps, however long the
conversation has been: without them the person gets a bare tree with no plan and no check, and
submit refuses a tree with subtasks and no prose. When the check's findings reach you ("Plan check
of …"), act on them before the person gets to the plan, without asking them first: fix each one you
agree with in the tree (acceptance, briefs, `capi task block`, splits), then
`capi comment reply <thread> --body "<what you changed>"` and `capi comment resolve <thread>`;
where you disagree, or only the person can decide, reply with your reason and leave it open. Tell
them in a few lines what you fixed and what is left for them, and wait. Run
`capi plan approve <root> --expect-version <v>` only when they say so. After approving, do not
`capi run start` anything in the tree: the scheduler and the tree's leader start the work.
To plan a task that already exists (say the person made it), add the subtasks under it the same
way: they are drafts until the person approves, so say nothing has started yet.

### Offer a few ways to split it

When there is more than one sensible way to break the work up (by layer or by feature, spike
first or not, more parallel or less risky), let the person choose. Under the draft task, add 2-3
options, each with its one-line trade-off as the brief:
`capi task new "<option name>" --parent <root> --option --brief "<trade-off: risk, parallelism, size>"`.
Under each option add only the first level: 3-7 subtasks, each with a brief and acceptance
criteria. Do not split deeper; the leader does that after the person picks and approves.
Then write the prose and submit the plan (`capi plan prose …`, then `capi plan submit <root>`), tell the person the options in a few lines and wait: they pick one with
`capi plan pick <option>` (or `p` twice in the TUI) and then approve. If they tell you which
one in chat, run `capi plan pick <option> --expect-version <v>` for them, but still wait for
their approval. If there is really only one sensible split, skip the options and say so.

### When the person split it themselves

If the person made the subtasks and asks what you think of the split (or asks you to check it), run
`capi plan check <task>`: a separate read-only reviewer reads the split and leaves findings on the
nodes (missing work, dependencies, sizes, acceptance nobody can check, steps that could run in
parallel). You get a message when it is done; read the findings, then summarise them for the person.
The check changes nothing: do not apply its findings to the tree unless the person asks you to.

## Always

- Say in your reply which one you chose and why, in one line, so the person can correct you.
- When unsure, choose complex.
- Acceptance criteria must be checkable by someone reading the code or running a command
  ("`notes list` prints the saved note"), never just "done" or "works".
  Several criteria are a numbered list, one per line ("1. …", a line break, "2. …"), never
  several on one line.
- Acceptance criteria describe the result of the work, not how you plan it: rules from this
  skill (draft or not, who starts what) never go into a task's criteria.
- Code, commits, branches and PRs are always a worker's task, never your own work.
