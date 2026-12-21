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

