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
"create a task for this", or they gave you the brief and acceptance themselves. A small,
clear order in a repository ("fix the typo in the README title") is a go-ahead too: make the task,
start it and say so in one line. When they only mention it, or it deletes or changes something
outside a repository, the talk is one line: "I'll make one task, <title>, done when <criteria>:
run it now?"

Skip it too for work that only finds something out and changes nothing (why the disk is full, why a
build is slow, what a log says): make one simple task at once, `--no-repo` unless it is about a
repository's code, start it, and tell the person in one line. Its brief says to change nothing; its
criteria are the facts to report and what the worker proposes. Acting on what it found (deleting
files, changing settings) is new work: agree on it with the person first.

## The person's word comes first

If the person says how to start, do that whatever the size, and skip the sizing below:
- "直接跑", "run it", "no plan", "just do it": the simple path (one approved task, started now),
  with no talk first.
  If you think it is too big for one worker, say so in one line, but still run it.
- "先做计划", "plan first", "write the plan": the complex path (a draft plan for them to approve), even
  for a one-line fix. A plan of one task is fine. If the scope is still unclear, talk it through
  first as above.
  A message that starts with "新任务，先做计划" or "New task, plan first" comes from the New task page:
  the person pressed the button, so that is the go-ahead. Create the draft and start its leader at
  once, without the talk. Ask first only when you cannot tell which repository. Write the questions
  you would have asked into the brief: the plan answers or raises them, and the person reviews it.
A task the person made themselves as a draft ("新主任务" in the TUI with 先做计划) is theirs to
approve: do not approve or start it unless they ask.

## Simple: one task, run it now

Size the work, not the spec. All of these hold:
- one worker can do it in one session: up to a few hundred lines of code and their tests;
- the scope is clear: you could write its acceptance criteria now (a detailed spec counts);
- nothing in it waits on a decision from the person.

Several files, modules or sections do not make work complex. One worker builds a small tool with
four modules in one go; four workers cost four times the start-up (every session reads about 30k
tokens before it does anything), four verifiers and the order between them, for the same result.
Split only what one session cannot hold.

Examples: a small fix, a test PR, renaming something, a doc update, a small tool or module from a
clear spec.

Do: `capi task new "<title>" --phase approved --brief "<what>" --acceptance "<how we know>"`,
then `capi run start <id>`. It is in the task tree like any other task, so the person follows it
there: one worker does it, its verifier checks it once.

## Complex: plan first

Any of these holds:
- more work than one session holds, or parts that must land in an order with a check between them;
- open design questions the person should weigh in on;
- several repositories, or more than a day of work.

Do: create the top-level task without `--phase` (it starts as a draft). Its brief is what you and
the person agreed: the goal, the scope and what is left out, constraints, the repository. Its
acceptance criteria are for the whole result (its verifier checks them once every subtask is done;
never leave them empty). If the person wants to see a few ways to split it, say so in the brief.
Then hand it to its leader, who writes the plan: `capi run start <root> --role leader`. The leader
reads the code, splits the work into subtasks (or 2-3 options for the person to pick), writes the
plan's prose and submits it: that puts it in the person's Needs you and starts a plan check. The
check's findings, the person's comments and a plan they send back go to the leader, not to you.
Do not add subtasks, write the prose or submit the plan yourself while it has a leader. Tell the
person in a line or two that the leader is writing the plan and that they review it on the Plan page
and in Needs you, then wait. Run `capi plan approve <root> --expect-version <v>` only when they say
so; if they tell you in chat which option they want, run `capi plan pick <option> --expect-version
<v>` for them, and still wait for their approval. After approving, do not `capi run start`
anything in the tree: the same leader leads it, and the scheduler starts the work.
To plan a task that already exists (say the person made it), start its leader the same way:
`capi run start <id> --role leader`.

### When the person split it themselves

If the person made the subtasks and asks what you think of the split (or asks you to check it), run
`capi plan check <task>`: a separate read-only reviewer reads the split and leaves findings on the
nodes (missing work, dependencies, sizes, acceptance nobody can check, steps that could run in
parallel). You get a message when it is done; read the findings, then summarise them for the person.
The check changes nothing: do not apply its findings to the tree unless the person asks you to.

## Always

- Say in your reply which one you chose and why, in one line, so the person can correct you.
- When unsure whether one session is enough, propose simple and say why it might not be; the
  person can still say 先做计划.
- Acceptance criteria must be checkable by someone reading the code or running a command
  ("`notes list` prints the saved note"), never just "done" or "works".
  Several criteria are a numbered list, one per line ("1. …", a line break, "2. …"), never
  several on one line.
- Acceptance criteria describe the result of the work, not how you plan it: rules from this
  skill (draft or not, who starts what) never go into a task's criteria.
- Code, commits, branches and PRs are always a worker's task, never your own work.
