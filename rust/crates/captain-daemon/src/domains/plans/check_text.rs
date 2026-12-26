//! The plan checker's texts (#109): its brief, with the split inline so it needs no tool to read
//! the tree, and the checks and notes around its findings. Moved out of check.rs unchanged.

use std::collections::HashMap;

use captain_core::{CommentField, CommentListParams, CommentThreadState, Core, TaskDep, TaskNode};
use captain_protocol::{CaptainError, ErrorCode};

use super::check::EarlierFinding;
use crate::run_control::short_id;

/// A quote must be in its field exactly once: one that is not there would be an orphan from birth
/// (#161); one that is there twice would point at either.
pub(super) fn checked_quote(
    task: &TaskNode,
    field: CommentField,
    quote: Option<&str>,
) -> Result<String, CaptainError> {
    let name = field.as_str();
    let id = short_id(&task.task.id);
    let quote = quote.map(str::trim).unwrap_or_default();
    if quote.is_empty() {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("--quote is required with --field {name}"),
        )
        .with_hint("copy the exact words from that field, or use --field node"));
    }
    let text = match field {
        CommentField::Title => &task.task.title,
        CommentField::Brief => &task.task.brief,
        _ => &task.task.acceptance,
    };
    let n = text.matches(quote).count();
    if n > 1 {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("\"{quote}\" appears more than once in the {name} of {id}"),
        )
        .with_hint("quote a few more words so it is unique, or use --field node"));
    }
    if n == 0 {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("the {name} of {id} does not contain \"{quote}\""),
        )
        .with_hint("copy a few words exactly as they appear, or use --field node"));
    }
    Ok(quote.to_owned())
}

/// Findings from earlier checks still open under the task: the next checker must not repeat them.
pub(super) fn open_findings(c: &Core, task_id: &str) -> Result<Vec<EarlierFinding>, CaptainError> {
    Ok(c.comment_list(&CommentListParams {
        root_id: Some(task_id.to_owned()),
        state: Some(CommentThreadState::Open),
        ..CommentListParams::default()
    })?
    .into_iter()
    .filter(|t| {
        t.label.is_some()
            && t.comments
                .first()
                .is_some_and(|c| c.author.starts_with("run:"))
    })
    .map(|t| EarlierFinding {
        task_id: t.task_id,
        kind: t.label.unwrap_or_default(),
        body: t
            .comments
            .into_iter()
            .next()
            .map(|c| c.body)
            .unwrap_or_default(),
    })
    .collect())
}

pub(super) fn findings_hint(task_id: &str) -> String {
    format!(
        "Read them: `capi comment list --root-id {task_id} --state open` (author = the checker run, label = kind)."
    )
}

/// What whoever deals with the findings does. Told only to read them, Haiku Captain listed six to
/// the person, asked "shall I?" and changed nothing; the plan was approved with five open and an
/// empty top-level acceptance (M4 acceptance, 12/17). Told to leave open what it disagreed with, a
/// leader left it for a person who does not want to read findings (Luke 12/24), so none stays open.
/// That is only the default: when the person already said how to treat these findings ("only report
/// them, don't touch the tree"), an order to fix them pushed Captain against the person's words
/// (#256), so their words come first.
pub(super) fn handle_steps(
    task_id: &str,
    open: usize,
    done: bool,
    draft: bool,
    by_leader: bool,
) -> String {
    if open == 0 && !done {
        return "The check did not finish, so having no findings does not mean the plan is fine. Tell the person that.".to_owned();
    }
    if open == 0 {
        return "No findings: nothing to change, and no need to reply.".to_owned();
    }
    let mut steps = vec![
        "The findings are yours to deal with: the person does not see them. If the person already told you how to handle check findings on this plan (for example: only report them, do not change the tree or submit again), do what they said instead of the steps below. Otherwise act on the findings now, without asking them first:".to_owned(),
        format!("1. {}", findings_hint(task_id)),
        "2. Each finding you agree with: fix the tree now (`capi task set <id> --expect-version <v> --acceptance/--brief …`, <v> from `capi task get <id> --json`; `capi task block <first> <then>` for order, `capi task new … --parent <id>` to split), then `capi comment reply <thread> --body \"<what you changed>\"` and `capi comment resolve <thread>`.".to_owned(),
        "3. Each one you disagree with: `capi comment reply <thread> --body \"<your reason>\"`, then `capi comment resolve <thread>`.".to_owned(),
        format!("4. Only when the person alone can decide it: put it to them as a question that makes sense without the finding, on a card with the answers they can choose from (`capi ask create \"<question>\" --task-id {task_id} --route-to user --options \"<answer>\" --options \"<answer>\"`), then reply that you asked and resolve the thread. Leave none open: nobody looks at an open one."),
    ];
    if draft {
        // Told never to submit again, a leader split a task in three and the card still described
        // the plan before that (real Claude, 12/23). Its own fixes start no second check.
        steps.push(format!("5. The person reads the note you submitted above the plan. If your fixes made it wrong or incomplete (tasks added, split, dropped or reordered, a decision changed), submit once more with a note that describes the plan as it is now, not only the fixes: `capi plan submit {task_id} --note \"…\"`; that starts no new check. If the note still holds, do not submit again: the plan stays in their Needs you."));
    } else {
        steps.push("5. This plan is approved and may be running: change only subtasks that have not started. For one that has, tell its worker (`capi run send`) or add a subtask.".to_owned());
    }
    steps.push(if by_leader {
        "6. End your turn with one or two lines on what changed in the plan. Do not go through the findings.".to_owned()
    } else {
        "6. Then tell the person in one or two lines what changed in the plan, if anything did. Do not go through the findings.".to_owned()
    });
    steps.join("\n")
}

pub(super) fn count(n: u32) -> String {
    if n == 1 {
        "1 finding".into()
    } else {
        format!("{n} findings")
    }
}

pub(super) fn retry_note(n: u32, task_id: &str) -> String {
    let left = if n == 0 {
        "It left no findings.".to_owned()
    } else {
        format!(
            "It already left {} (`capi comment list --root-id {}` shows them): do not repeat those.",
            count(n),
            short_id(task_id)
        )
    };
    format!(
        "## Again\n\nAn earlier checker ended without running `capi plan checked`. {left} Finish the review and end with `capi plan checked`."
    )
}

/// What the tasks above `n` wait for: `n` starts only after that, too.
fn waits_above<'a>(n: &TaskNode, nodes: &'a [TaskNode], deps: &'a [TaskDep]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut at = n.task.parent_id.as_deref();
    // `nodes` lists a task once, so more steps than that are a loop in bad data.
    for _ in nodes {
        let Some(up) = nodes.iter().find(|x| Some(x.task.id.as_str()) == at) else {
            break;
        };
        out.extend(
            deps.iter()
                .filter(|d| d.blocked_id == up.task.id)
                .map(|d| d.blocker_id.as_str()),
        );
        at = up.task.parent_id.as_deref();
    }
    out
}

/// One node as the checker sees it: id, title, size, model, dependencies, brief, acceptance.
pub(super) fn node_block(
    n: &TaskNode,
    depth: usize,
    nodes: &[TaskNode],
    deps: &[TaskDep],
    title: &HashMap<&str, &str>,
) -> String {
    let named = |id: &str| {
        format!(
            "{} {}",
            short_id(id),
            title.get(id).copied().unwrap_or_default()
        )
        .trim()
        .to_owned()
    };
    let after: Vec<String> = deps
        .iter()
        .filter(|d| d.blocked_id == n.task.id)
        .map(|d| named(&d.blocker_id))
        .collect();
    let above: Vec<String> = waits_above(n, nodes, deps).into_iter().map(named).collect();
    let mut facts = vec![n.task.size.map_or_else(
        || "size: not set".to_owned(),
        |s| format!("size: {}", s.as_str()),
    )];
    if let Some(m) = &n.task.model {
        facts.push(format!("model: {m}"));
    }
    facts.push(if after.is_empty() {
        "depends on: nothing".into()
    } else {
        format!("depends on: {}", after.join("; "))
    });
    if !above.is_empty() {
        facts.push(format!("waits with its parent for: {}", above.join("; ")));
    }
    let indent = "#".repeat((depth + 3).min(6));
    let or_empty = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            "(empty)".to_owned()
        } else {
            t.to_owned()
        }
    };
    [
        format!("{indent} {} {}", short_id(&n.task.id), n.task.title),
        facts.join(" · "),
        format!("Brief:\n{}", or_empty(&n.task.brief)),
        format!("Acceptance:\n{}", or_empty(&n.task.acceptance)),
    ]
    .join("\n\n")
}

/// `s.replace(/\s+/g, ' ')`.
pub(super) fn squash_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

/// The brief of a plan that comes again after the person sent it back.
pub(super) fn with_what_was_asked(brief: String, said: &[String]) -> String {
    if said.is_empty() {
        return brief;
    }
    let said: Vec<String> = said.iter().map(|s| format!("- {}", squash_ws(s))).collect();
    format!(
        "{brief}\n\n## What the person asked for\n\nThey sent earlier versions of this plan back with these words, oldest first. What they asked for is settled, also where it goes against something above (a flat list instead of groups, say): never report it.\n\n{}",
        said.join("\n")
    )
}

/// The checker's whole brief: the split inline, so it needs no tool to read the tree.
#[must_use]
pub fn checker_brief(
    root_id: &str,
    nodes: &[TaskNode],
    deps: &[TaskDep],
    parent: Option<&TaskNode>,
    plain: bool,
    earlier: &[EarlierFinding],
    prose: &str,
) -> String {
    let title: HashMap<&str, &str> = nodes
        .iter()
        .map(|n| (n.task.id.as_str(), n.task.title.as_str()))
        .collect();
    let mut depth: HashMap<&str, usize> = HashMap::new();
    let blocks: Vec<String> = nodes
        .iter()
        .map(|n| {
            let d = if n.task.id == root_id {
                0
            } else {
                let p = n.task.parent_id.as_deref().unwrap_or(root_id);
                depth.get(p).copied().unwrap_or(0) + 1
            };
            depth.insert(n.task.id.as_str(), d);
            node_block(n, d, nodes, deps, &title)
        })
        .collect();
    let root_title = nodes
        .iter()
        .find(|n| n.task.id == root_id)
        .map_or_else(|| short_id(root_id), |n| n.task.title.clone());
    let look = [
        "## What to look for",
        "- missing_work: something the top task needs that no subtask covers (tests, migrations, docs, wiring the pieces together, cleanup).",
        "- dependency: a subtask that needs another one’s output but could start before it; or a dependency that is not needed and only slows the plan.",
        "- granularity: a split without a reason. Work stands alone when it can run beside other work, when it is more than one worker does in one go, when it needs another model, or when the person wants it by itself (a PR, a step they asked to see). Report two subtasks that always wait one for the other and change the same files (say which goes into which), small ones that one worker could do together, and a split at all when one worker could do the whole task. One worker does a quarter of an hour's work and a thousand changed lines in one go: ask for a further split only of what is clearly more, never because a subtask is bigger than its siblings.",
        "- granularity, too: a part with only one subtask, or whose subtasks only wait one for the other and are no PRs of their own, or that holds things with no common result: they stand better without it. And more than six subtasks side by side that do fall into groups with a result each: name the groups. A reason that the leader wrote in a brief or in an answer settles it: do not report it again.",
        "- unverifiable: acceptance that is empty, or that nobody could check (\"works well\", \"clean code\"): say what to run or look at instead.",
        // A photo library was approved without a word on it, and one locked file stopped a whole
        // move for good (real Claude, 12/26).
        "- unverifiable, too: work that can lose or move files or data, or that holds private data, a sign-in or money, whose acceptance only says what is true when all goes well. Name the one to three cases that will really happen there (a locked file or a read-only folder in the middle of many, no room left, a stop half-way, the same thing sent twice, somebody without permission) and ask for what is true then: nothing lost or shown, the rest done, a way on or back for the person. Report it once, on the subtask that does it.",
        // Real Claude, 12/24: four findings in one plan said that a part waits for nothing.
        "A task with subtasks counts as done only when all of them are, so what waits for a part waits for everything in it: no gap.",
        "- parallel: subtasks chained by dependencies that could run at the same time. Look at each \"depends on\": it needs a reason, the other one’s result or the same code to change. Several that use one new piece each wait for that piece, not for each other. A wait for a task that has subtasks is a wait for all of them: report it where the work uses only one, and name that one; a subtask may wait for a single subtask of another part and starts with its work.",
        "- granularity, last: the same slow suite (minutes long, or on shared Docker containers or a shared database) in the acceptance of several subtasks. Report it once, on the task above them: each names the tests of its own change, and the whole suite is a criterion only of the subtask that waits for all the others. Never ask for it on the top task as well: its verifier would run it once more.",
        "- unclear: a brief another agent could not act on without asking (which file, which API, what output).",
        "- unclear, too: several numbered acceptance criteria on one line (\"1. … 2. … 3. …\"); ask for each on its own line.",
        "- order: the prose or a brief says one part comes before another (\"first the API, then the page\", \"after the schema is in\"), but no \"depends on\" or \"waits with its parent for\" below enforces it, so both would start at the same time. Put it on the task that must wait and name what it should depend on. This is the most common mistake: check every sentence that implies an order.",
        // Real Claude, 12/24: such a plan was approved, and built as the brief had it.
        "- unclear, and the worst of all: a brief or a criterion that goes against something the plan's prose tells the person (a decision, what will be true then, what is left out), or against another subtask's. The person approves the prose and hardly reads the briefs, so nobody else notices. Go through the prose sentence by sentence, think of the cases it covers (a retry, an old entry, two at once), and quote the words that break it.",
        if plain {
            "This work has no repository; you start in its shared folder, which may be empty. Judge the plan from what it says."
        } else {
            "You start in the repository the work will happen in. Read code to check the plan against it (what exists, what would also have to change); you cannot change anything here."
        },
        "Who opens the PRs, when and against which branch is not a gap: Quoll does that, and its leader need not write it down.",
        "Report only real problems, most important first; at most about ten. A sound split may get none.",
    ]
    .join("\n");
    let report = [
        "## How to report",
        "For each problem, run once (the task id is the short id in the heading):",
        "`capi plan finding <task id> --kind <missing_work|dependency|granularity|unverifiable|parallel|unclear|order> --body \"<what is wrong, and what to change>\"`",
        "To point at specific words, add `--field <title|brief|acceptance> --quote \"<words copied exactly from that field>\"`. Missing work belongs on the task that should hold it, or on the top task.",
        // As one more point of the list above, a small model passed over it twice (real Claude, 12/25: a
        // form that says "sent" and drops the request).
        "Before you end, one last look, at the parts below each brief's line `## For the agent` only: the person never sees them. Go through them sentence by sentence and ask: does something get lost or thrown away here, is a user told what is not so (a \"thank you\" for a form that is not saved), is someone locked out, does it cost money? For each that nothing above the line says, report `--kind unclear` with the words quoted, and ask for a ⚠ row above the line, or for a design that needs none. Small limits, file names and commands are fine below.",
        "When you are done, run exactly once, even if you found nothing:",
        "`capi plan checked --summary \"<one or two sentences: is this split ready to run?>\"`",
    ]
    .join("\n\n");
    let parts = [
        format!("# Check the plan: {root_title}"),
        "This task was split into subtasks, by a person or by Quoll. Agents will run each leaf on its own, in dependency order, knowing only its own brief and acceptance (and a short summary of its parent). Review the split before it runs and leave findings where they apply. You do not change the plan; its leader gets your findings and fixes what it agrees with, so write them for an agent: name each task by its title, and say what to change.".to_owned(),
        parent.map_or_else(String::new, |p| {
            format!(
                "## Context: the task above it\n\n{} {}\n\n{}",
                short_id(&p.task.id),
                p.task.title,
                p.task.brief.trim()
            )
        }),
        if prose.trim().is_empty() {
            String::new()
        } else {
            format!(
                "## The plan's prose\n\nWhat the planner wrote about the approach. It is context for the split, and a promise the split must keep: any order it describes must be a dependency below.\n\n{}",
                prose.trim()
            )
        },
        format!(
            "## The split\n\nThe first section is the task being split; the ones below are its subtasks, nested by heading level. A subtask starts only when what it depends on is done and also everything the tasks above it depend on (\"waits with its parent for\"): that order is enforced, so do not ask for the same dependency on the subtask itself.\n\n{}",
            blocks.join("\n\n")
        ),
        look,
        if earlier.is_empty() {
            String::new()
        } else {
            format!(
                "## Already reported\n\nEarlier checks left these findings, still open (nobody has dealt with them yet). Do not report them again, even in other words; report only what they miss. If one no longer holds because the plan changed, say so in your summary.\n\n{}",
                earlier
                    .iter()
                    .map(|f| format!("- {} [{}] {}", short_id(&f.task_id), f.kind, squash_ws(&f.body)))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        },
        report,
    ];
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}
