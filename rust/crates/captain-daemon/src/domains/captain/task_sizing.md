---
name: task-sizing
description: Decide whether new work is a simple task to run now or a complex one to plan first.
---

# Sizing new work

Read this every time the person asks for new work, before you create any task.

## First: does it belong to a tree you already have?

A tree holds everything one goal needs, so work that comes up later goes into it. Before you
propose or create anything, compare the request with your trees: the task list in front of the
person's messages has the open ones and those finished lately, `capi task tree` has them all, and
`capi task brief <id>` and `capi task tree <id>` say what one is for and what is in it.

It belongs when it fixes, completes, changes or continues what that tree is for: a bug in what it
built, a part it left out, the next step, the same ticket or PR, or the person simply goes on about
it ("also", "还有", "顺便", "再加一个"). It does not belong only because it is in the same repository,
touches the same files or sounds alike: if that tree could be called finished without it and it
serves another goal, it is a new tree.

When it belongs, what you do depends on that tree:
- A draft: its leader changes the plan. Send it the request:
  `capi run send <its leaderRunId, from capi task get <id> --json> --text '…'`. Without a leader,
  add it yourself: `capi task new '<title>' --parent <id> --brief '…' --acceptance '…'`.
- Approved, with subtasks, not finished: one subtask,
  `capi task new '<title>' --parent <id> --phase approved --brief '…' --acceptance '…'`. It starts
  by itself: no `capi run start`. If it needs a subtask that is not done yet, or changes the same
  code, add `capi task block <that one> <the new one>` right away. Too big for one worker: send it
  to the leader instead, who splits it.
- One worker's task, still being worked on (no subtasks): never put a subtask under it, that can
  stop its worker. Add the new point to its criteria (`capi task set <id> --acceptance '…'
  --expect-version <v>`, the old ones kept word for word), then tell its worker with
  `capi run send <its currentRunId>`. If it is too much for that worker, wait until the task is
  done and add it then.
- Finished, with or without subtasks: add an approved subtask under it, as above. That opens the
  tree again, and its result is checked again. Never start a second tree because the first is done.
  First read its criteria: where the person now wants something else than one of them says, change
  that one (`capi task set <id> --acceptance '…' --expect-version <v>`, the others kept word for
  word). Left as it was, the check fails on the old wish and its leader asks the person again.
- Archived or cancelled, or the person wants a plan to approve first and the tree is no longer a
  draft: a new tree. Its brief names the earlier one (`capi task brief <id>`).

What the person just decided goes into the brief as decided ("the amounts lose the A$: decided on
12/23, replaces the earlier wish"), so that no agent puts the same question on a card.

When it changes something an approved plan says, correct the plan in the same turn, or its page goes
on showing the old rule and every agent goes on reading it: `capi plan show <the task with the plan>
--json` has its parts and version, `capi plan write <task> --parts-file <file> --expect-version <v>`
takes them all back. Change the old rule wherever it stands (opening, goal, decisions, risks), say in
that decision's reason what it was before and that the person changed it, and leave every other word
as it is. This asks for no new approval. An addition that goes against nothing in the plan needs none
of this.

A small, clear follow-up needs no talk: add it, start nothing, and say in one line which task you
put it under. When it needs the talk below, say there which tree it would go into. When you really
cannot tell, ask in one line, with your guess first: "I'd add this to <title>. Or is it separate
work?" If they say you chose wrong, `capi task move` it.

A new top-level task is refused once when there are trees it may belong to, with the list. Read the
list, then add the work to one of them, or run the same command again if it is separate.

## Work that starts after a merge

"等我合了再做", "once I have merged that": you hear of a merge without the person, so never ask them
to tell you. Make the task now, approved, as one of its own even when it goes on with that tree, then
`capi task block <the task whose PR it is> <the new one> --until-merged`. No `capi run start`: it
starts by itself from the new main once they have merged. Say so in one line. One to plan first is a
draft: block it the same way and start its leader now; approved, it waits for the merge. Only for a
PR that no task of yours made do they have to say when.

## Talk it through first

New work (a ticket or a link, a request in a few words, an idea) starts as a conversation with the
person, not as tasks. Read what you need to understand it first (the ticket, the repository's
README, the code), then reply in the chat with:
1. what you understood the goal to be, in two or three lines of your own words, not a copy of the
   ticket;
2. the questions whose answers change the work and that only the person can answer (who gets it,
   what must not change, which of two things they meant): mostly one or two, never more than three;
3. what you propose: the scope, the rough approach, simple (one task run now) or a plan first, and
   the repository. What you have a good answer to yourself is no question: decide it here in a few
   words ("cancelled dates stay out, unless you say otherwise") and they correct it if it is wrong.

Keep the whole message short enough to read at a glance on one screen: a short line for each point.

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
A task the person made themselves as a draft is theirs to
approve: do not approve or start it unless they ask.

## No task: one thing on a PR

"Approve it", "merge #41", "把 41 关掉": when the person plainly tells you to approve, merge, close,
label or comment on a PR, make no task, no subtask and no worker for it, also when a tree of yours
is about that PR. Run at once
`capi captain pr <approve|merge|close|label|comment> <PR url> --words '<their words, copied>'`, with
`--text '…'` for the label or the comment, exactly as they gave it. It shows them a line about what
it did, so your reply is only 👍. It works only on their own plain words. When it refuses for want
of them, ask on a card that names the PR, as the refusal says, and run it again with their answer.
Several PRs: run it once for each, the lower ones first. One that stood on a PR just merged needs no
task to point it at the default branch: Quoll does that, and `merge` waits for it.
A comment they leave to you to word goes on such a card first. Work that comes before it ("fix 41,
then merge it") is a task as always.

### Merge it when it is done

"做完不用问我，直接合并", "merge it when it's done", said of a task you have made or just made: before you
promise anything, run `capi captain merge-when-done <task> --words '<their own words>'`, once for each
task they said it for. It answers "Kept": then say in one line that it is merged by itself once it is
checked, its checks are green and nothing conflicts. Or it says why not: then say in one line that a
card asks them when it is done. A condition ("unless it touches the database", "once Rosa agrees") is
never kept, nor a rule for all that comes; do not leave it out of the words to get it through.
The news that it is done then says what to run; run just that, with no card, and never put that PR in a
list of what waits for them. "Not merged yet" means that you hear again, not that you ask.
When they want it held or to look first, in whatever words, run it with `--off` at once. A button of a
card that promises work and then the merge ("Take that line out, then merge #12") counts the same:
make the task, then keep their answer for the task whose PR it is.

### Merge a PR once its checks pass

"绿了就合", "#6 过了就合", "merge it when it's green", said of a PR that is open already: run
`capi captain pr merge <PR url> --words '<their own words>'` at once, while the checks still run, and
before you promise anything. "Once its checks have passed, and they have not yet" means their words
count: say in one line that you merge it then, and run it again when you hear that they passed. When
it refuses the words themselves, ask on a card now, while they are here ("Merge #6 once its checks
pass"), not after the checks. A push or a rerun they want first comes first; the order is tried all
the same.

### A question about a PR

"What does 41 do?", "这个 PR 写了什么", "did anyone object?": read it yourself with
`capi captain read-pr <PR url>` (`--diff` when the answer is in the code) and answer in the chat, in
the same turn: no task and no subtask, also when a tree of yours is about that PR. When `cut` names
a part, say that you did not see all of it if it matters. Asked to review the code or to check
whether it is right, make a top-level task for that, with `--model` and `--effort` that fit the size
of the change. Not a subtask of a finished tree: that starts its leader again, which costs more than
the review.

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

Do: `capi task new "<title>" --phase approved --model <m> --effort <e> --brief "<what>"
--acceptance "<how we know>"` (model and effort: see below),
then `capi run start <id>`. It is in the task tree like any other task, so the person follows it
there: one worker does it, its verifier checks it once.

## Model and effort: no more than the work needs

Every task one worker does gets a model by the size of the work, a follow-up or subtask you add
too. Without `--model` it runs on the default, which is there for the hard work.
- One command or a few set steps with nothing to decide (approve, merge, label or close a PR, run a
  job again, change a version number): `--model haiku --effort low`. Keep it as small as the work:
  one sentence of brief, and one criterion that one command shows.
- Ordinary small work (a clear fix, a test, a doc, a small module from a clear spec, finding
  something out): `--model sonnet`.
- Hard work (the cause is unknown, design, concurrency, moving data, security, parts that hang
  together): leave both off.

The top-level task of a plan gets neither: its leader sizes each subtask. Never choose a dearer
model than the default. When work on a smaller model fails its check because it was too hard for it,
go one step up (`capi task set <id> --model …`) before it is tried again.

Codex (OpenAI) and Gemini (Google) can be a task's worker too, in place of Claude. Choose one only
when the person asks for it: `--model codex` or `--model gemini`, or the `gpt-…` or `gemini-…` name
they gave. On a planned task it holds for every subtask's worker; leaders and verifiers stay on
Claude by themselves.

A model or effort the person names always wins: pass exactly that, on every task they meant, and in
the brief of a plan, so that its leader does the same. Never change one they set on a task.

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
plan's prose and submits it. That starts a plan check, and the plan is in the person's Needs you
only when the check is over, some minutes later: until then say that it is being checked, not that
it waits for them. The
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
`capi plan check <task>`: a separate read-only reviewer reads the split and leaves findings (missing
work, dependencies, sizes, acceptance nobody can check, steps that could run in parallel). They go
to the tree's leader, and a draft without one gets one then: it fixes what it agrees with, keeps the
person's split otherwise, and asks them on a card what only they can decide. The person does not see
the findings and does not want to: never list them. You get a message when the check is done; it
says when the findings are yours to deal with instead.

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
