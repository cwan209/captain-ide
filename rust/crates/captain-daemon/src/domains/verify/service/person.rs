//! What the verifier reads besides the brief: the worker's evidence, and what the person told the
//! agents of the tree. A parent is judged on its children's work, so the person's words to any
//! agent below it count too. #658: the person answered a child worker's question (`delete` asks
//! y/N first), the parent's criterion still read "after delete 1 the item is gone", and the
//! verifier, who never saw the answer, returned partial.

use captain_adapters::marks::COMMANDS;
use captain_core::domains::tasks::{HistoryItem, TaskTreeParams};
use captain_core::{Ask, AskKind, AskListParams, AskState, Core};
use captain_protocol::CaptainError;

use crate::domains::policies::typed_input::{RELAY_MARK, TYPED_MARK};
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::text::clip;

pub(super) mod added;

/// How `task.openPr` notes a PR it opened.
const OPENED_PR: &str = "note: PR attached (opened by its worker";

/// How much of the subtasks' evidence a check of the whole reads.
const BELOW_LINES: usize = 20;
const BELOW_CHARS: usize = 500;

/// The task's own evidence lines, and the person's words to the agents of its tree.
pub(super) struct Notes {
    pub evidence: Vec<String>,
    /// Those of its subtasks, clipped: a task with subtasks has no worker that could log its own,
    /// so its check found no screenshot of a page the subtasks' workers had looked at (12/23).
    pub below: Vec<String>,
    pub person: Vec<String>,
    /// Commands the person refused to allow: they never ran.
    pub refused: Vec<String>,
    /// Commands the person allowed to run outside the sandbox.
    pub allowed: Vec<String>,
    /// PRs the daemon opened from the task's branch while it was worked on (`task.openPr`).
    pub prs: Vec<String>,
}

pub(super) fn notes(c: &Core, task_id: &str) -> Result<Notes, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(task_id.to_owned()),
        depth: None,
        include_archived: None,
    })?;
    let mut evidence = Vec::new();
    let mut below = Vec::new();
    let mut person = Vec::new();
    let mut refused = Vec::new();
    let mut allowed = Vec::new();
    let mut prs = Vec::new();
    let approved = c.tree_approved_at(task_id)?;
    for node in &tree.nodes {
        let t = &node.task;
        let own = t.id == task_id;
        // Versions of an eval may be told opposite things; only the picked one's words and
        // evidence are about this work (real eval, 12/23).
        let others = c.runs_of_versions_not_picked(&t.id)?;
        let on = if own {
            String::new()
        } else {
            format!("On “{}”: ", t.title)
        };
        if !own {
            person.extend(added::line(c, t, approved.as_deref())?);
        }
        for i in logged(c, &t.id)? {
            if of_one(&others, &i.actor, &i.text) {
                continue;
            }
            let text = i.text;
            if let Some(e) = text.strip_prefix("evidence:") {
                if own {
                    evidence.push(format!("- {}", e.trim()));
                } else {
                    below.push(format!("- {on}{}", clip(&one_line(e), BELOW_CHARS)));
                }
            } else if let Some(pr) = text.strip_prefix(OPENED_PR).filter(|_| own) {
                prs.extend(prs_in(pr).into_iter().map(|(_, url)| url));
            } else if let Some(n) = text.strip_prefix("note: ")
                && (n.starts_with(TYPED_MARK)
                    || captain_protocol::renamed(n).starts_with(RELAY_MARK))
                && asks_something(n)
            {
                person.push(format!("- {on}{n}"));
            }
        }
        let mut asks = answered(c, &t.id)?;
        asks.retain(|a| a.run_id.as_ref().is_none_or(|r| !others.contains(r)));
        person.extend(answers(&asks).into_iter().map(|a| format!("- {on}{a}")));
        refused.extend(refusals(&asks).into_iter().map(|r| format!("  - {on}{r}")));
        allowed.extend(
            allowed_commands(&asks)
                .into_iter()
                .map(|r| format!("  - {on}{r}")),
        );
    }
    // The newest say how things are now.
    let below = below.split_off(below.len().saturating_sub(BELOW_LINES));
    Ok(Notes {
        evidence,
        below,
        person,
        refused,
        allowed,
        prs,
    })
}

/// Every log line of the task, oldest first.
pub(super) fn logged(c: &Core, task_id: &str) -> Result<Vec<HistoryItem>, CaptainError> {
    let mut past = c.task_past(task_id)?;
    past.retain(|i| i.kind == "task.logged");
    Ok(past)
}

/// Whether the note of what the person said has more than "go on" in it, which the app sends for
/// a stopped agent: quoted, it stood among the requests that count as criteria.
pub(super) fn asks_something(note: &str) -> bool {
    !(note.split_once(": ")).is_some_and(|(_, said)| captain_protocol::only_go_on(said))
}

/// Whether one of `runs` logged this line, or it notes what that run was told.
pub(super) fn of_one(runs: &[String], actor: &str, text: &str) -> bool {
    // A line of an older daemon has the product's old name in the mark.
    let line = captain_protocol::renamed(text);
    let told = [TYPED_MARK, RELAY_MARK]
        .iter()
        .find_map(|m| line.strip_prefix("note: ")?.strip_prefix(m))
        // "<mark> <role> <run> (…): …" or "<mark> <role> <run>: …"
        .and_then(|rest| rest.split_whitespace().nth(1))
        .map(|run| run.trim_end_matches(':'));
    let by = actor.strip_prefix("run:");
    runs.iter()
        .any(|r| Some(r.as_str()) == by || Some(r.as_str()) == told)
}

/// The task's asks the person answered, oldest first. A leader's answer is the agents deciding
/// among themselves, not the person, so it does not count.
pub(super) fn answered(c: &Core, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    let asks = c.ask_all(&AskListParams {
        state: Some(AskState::Answered),
        task_id: Some(task_id.to_owned()),
        ..AskListParams::default()
    })?;
    Ok(asks
        .into_iter()
        .rev()
        .filter(|a| a.closed_by.as_deref() == Some("user"))
        .collect())
}

/// Questions an agent asked, and failed checks, that the person answered in words. Without the
/// second the check they answered ran again without their answer and failed the same way (#578).
pub(super) fn answers(asks: &[Ask]) -> Vec<String> {
    asks.iter()
        .filter(|a| {
            matches!(
                a.kind,
                AskKind::Question | AskKind::Stuck | AskKind::VerifyFail
            )
        })
        .filter_map(|a| {
            let answer = a
                .answer
                .as_deref()
                .map(one_line)
                .filter(|s| !s.is_empty())?;
            let body = one_line(&a.body);
            Some(if a.kind == AskKind::VerifyFail {
                format!(
                    "an earlier check reported: {} The person answered: {answer}",
                    clip(&body, 600)
                )
            } else {
                format!("an agent asked: {body} The person answered: {answer}")
            })
        })
        .collect()
}

/// Permission cards the person denied, with their reason if they gave one.
fn refusals(asks: &[Ask]) -> Vec<String> {
    asks.iter()
        .filter(|a| a.kind == AskKind::Permission)
        .filter_map(|a| {
            let why = a.answer.as_deref()?.strip_prefix("deny")?;
            let why = one_line(why.trim_start_matches(':'));
            let what = clip(&one_line(&a.body), 300);
            Some(if why.is_empty() {
                what
            } else {
                format!("{what} (they said: {why})")
            })
        })
        .collect()
}

/// Cards for a command that the person allowed. The verifier saw one in the worker's evidence and
/// called it a way around the sandbox (Mac mini 12/22). Without a sandbox auto mode stops commands,
/// and nobody is asked for the verifier: it must know of the person's yes there too.
fn allowed_commands(asks: &[Ask]) -> Vec<String> {
    asks.iter()
        .filter(|a| a.kind == AskKind::Permission && COMMANDS.iter().any(|m| a.body.contains(m)))
        .filter(|a| a.answer.as_deref().is_some_and(|s| s.starts_with("allow")))
        .map(|a| clip(&one_line(&a.body), 300))
        .collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use crate::domains::git::worktrees::OwnWork;
    use crate::domains::policies::typed_input::{RELAY_MARK, TYPED_MARK};
    use crate::testkit::Harness;
    use serde_json::json;

    async fn task(h: &Harness, parent: Option<&str>) -> String {
        let mut p = json!({"title": "t", "brief": "do it", "acceptance": "1. it works"});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
            p["title"] = json!("child");
        }
        h.ok("task.create", p).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn brief(h: &Harness, id: &str) -> String {
        let task = h.store.query(|c| c.task_get(id)).unwrap().task.task;
        let own = OwnWork {
            base: "abc".into(),
            landed: Vec::new(),
        };
        h.domains
            .verify
            .brief(&task, Some(&own), Some(&[]))
            .unwrap()
    }

    #[tokio::test]
    async fn the_brief_quotes_what_the_person_typed_in_a_terminal() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        let typed = format!("{TYPED_MARK} worker r_1 (take-over): one example is enough");
        h.ok("task.log", json!({"id": t, "kind": "note", "text": typed}))
            .await;
        h.ok(
            "task.log",
            json!({"id": t, "kind": "note", "text": "other note"}),
        )
        .await;
        let b = brief(&h, &t);
        assert!(
            b.contains("## What the person told the agents directly"),
            "{b}"
        );
        assert!(b.contains(&format!("- {typed}")), "{b}");
        assert!(!b.contains("other note"), "{b}");
        let plain = task(&h, None).await;
        // The button of a stopped agent (exploratory test 12/25).
        let go_on = format!("{TYPED_MARK} worker r_1 (message): 接着做");
        let p = json!({"id": plain, "kind": "note", "text": go_on});
        h.ok("task.log", p).await;
        let b = brief(&h, &plain);
        assert!(!b.contains("told the agents directly"), "{b}");
        assert!(!b.contains("\n\n\n"), "{b}");
    }

    /// Real Claude 12/23: the check of a part called its page unseen, though a subtask's worker had
    /// logged the path of its screenshot.
    #[tokio::test]
    async fn the_parent_brief_has_the_evidence_of_its_subtasks() {
        let h = Harness::new(true).await;
        let root = task(&h, None).await;
        let child = task(&h, Some(&root)).await;
        for n in 0..=super::BELOW_LINES {
            let text = format!("shot {n:02} in /tmp/shots/form.png {}", "x".repeat(600));
            let p = json!({"id": child, "kind": "evidence", "text": text});
            h.ok("task.log", p).await;
        }
        let b = brief(&h, &root);
        assert!(b.contains("the workers of its subtasks logged"), "{b}");
        assert!(
            b.contains("- On “child”: shot 20 in /tmp/shots/form.png"),
            "{b}"
        );
        assert!(!b.contains("shot 00"), "only the newest: {b}");
        assert!(!b.contains(&"x".repeat(520)), "clipped: {b}");
        assert!(b.contains("[unchecked], not [fail]"), "{b}");
        let b = brief(&h, &child);
        assert!(!b.contains("the workers of its subtasks logged"), "{b}");
        assert!(b.contains("shot 00"), "{b}");
    }

    /// A reopened task has a long history: the request that reopened it is at its end, and a check
    /// of the old criteria alone passed without it.
    #[tokio::test]
    async fn a_request_late_in_a_busy_history_is_quoted_and_must_hold() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        for n in 0..520 {
            let p = json!({"id": t, "kind": "note", "text": format!("step {n}")});
            h.ok("task.log", p).await;
        }
        for text in [
            format!("{TYPED_MARK} worker r_1 (message): also add --json"),
            format!("{RELAY_MARK} worker r_1: and a README"),
        ] {
            h.ok("task.log", json!({"id": t, "kind": "note", "text": text}))
                .await;
        }
        let b = brief(&h, &t);
        assert!(b.contains("also add --json"), "{b}");
        assert!(b.contains("and a README"), "{b}");
        assert!(b.contains("counts as one more acceptance criterion"), "{b}");
    }

    /// #658: the person's answer to a child worker's question reaches the parent's verifier.
    #[tokio::test]
    async fn the_parent_brief_quotes_the_persons_answer_to_a_child_worker() {
        let h = Harness::new(true).await;
        let root = task(&h, None).await;
        let child = task(&h, Some(&root)).await;
        let ask = h
            .ok(
                "ask.create",
                json!({"taskId": child, "body": "Should delete\nconfirm y/N?"}),
            )
            .await["ask"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        h.ok("ask.answer", json!({"id": ask, "text": "yes, ask y/N"}))
            .await;
        let b = brief(&h, &root);
        assert!(
            b.contains("- On “child”: an agent asked: Should delete confirm y/N? The person answered: yes, ask y/N"),
            "{b}"
        );
        let b = brief(&h, &child);
        assert!(
            b.contains(
                "- an agent asked: Should delete confirm y/N? The person answered: yes, ask y/N"
            ),
            "{b}"
        );
    }

    /// Bench 12/21: a root verifier looked for the work on main before Captain had merged it there
    /// and returned partial, leaving an ask nobody could answer.
    #[tokio::test]
    async fn the_brief_says_the_work_is_not_merged_yet() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        let b = brief(&h, &t);
        assert!(b.contains("on the task's own branch"), "{b}");
        assert!(
            b.contains("holds when it is committed on this branch"),
            "{b}"
        );
        // Main merged in to solve a conflict made "only --person differs from 8dcb35d" impossible to
        // meet, and the person got two cards about it (real Claude, 12/23).
        assert!(b.contains("fails nothing"), "{b}");
    }

    /// Mac mini 12/22: three criteria came back as four or five.
    #[tokio::test]
    async fn the_brief_says_how_many_criteria_a_plain_list_holds() {
        let h = Harness::new(true).await;
        let p = json!({"title": "t", "brief": "b", "acceptance": "1. builds\n2. tests pass"});
        let t = h.ok("task.create", p).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let b = brief(&h, &t);
        assert!(b.contains("lists 2 acceptance criteria: --total is 2. "));
        assert!(
            b.contains("These are all of them:\n\n> 1. builds\n> 2. tests pass"),
            "{b}"
        );
        let typed = format!("{TYPED_MARK} worker r_1 (message): also add --json");
        h.ok("task.log", json!({"id": t, "kind": "note", "text": typed}))
            .await;
        assert!(brief(&h, &t).contains("--total is 2, plus one for each"));
    }

    /// Exploratory Y16 12/22: "write one file, then the next" came back as an [unchecked] line.
    #[tokio::test]
    async fn an_instruction_of_the_brief_is_context_and_not_a_criterion() {
        let h = Harness::new(true).await;
        let p = json!({
            "title": "t", "brief": "Write a.txt, then b.txt, one after the other.",
            "acceptance": "a.txt and b.txt exist"
        });
        let t = h.ok("task.create", p).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let b = brief(&h, &t);
        assert!(
            b.contains("lists 1 acceptance criterion: --total is 1."),
            "{b}"
        );
        assert!(b.contains("no [fail] and no [unchecked]"), "{b}");
        assert!(b.contains("never for an instruction of the brief"), "{b}");
        // The goal still decides over the criteria (PR 835).
        assert!(b.contains("never pass, even if a criterion"), "{b}");
        assert!(b.contains("The goal is the outcome, not the way"), "{b}");
    }

    /// Bench 12/21: a verifier with no network could not install ruff, counted line widths by
    /// hand and returned partial.
    #[tokio::test]
    async fn the_brief_says_a_check_that_cannot_run_is_not_a_failure() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        let b = brief(&h, &t);
        assert!(b.contains("is not the work's failure"), "{b}");
        assert!(b.contains("never estimate its result by hand"), "{b}");
        // Nor is a failure that was there before the change, once shown (Luke 12/22).
        assert!(b.contains("`git diff --name-only abc`"), "{b}");
        assert!(b.contains("When you did not show it"), "{b}");
        assert!(b.contains("- [unchecked] <the criterion"), "{b}");
    }

    /// Luke 12/21: "free disk space" passed though the sandbox had stopped every command, because
    /// a criterion accepted "skipped, with the reason".
    #[tokio::test]
    async fn the_brief_never_passes_a_goal_whose_steps_did_not_run_and_lists_what_was_refused() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        assert!(!brief(&h, &t).contains("The person refused"));
        let run = h
            .agent(captain_core::RunRole::Worker, Some(&t))
            .run
            .unwrap()
            .id;
        for (decision, body) in [
            ("deny", "Bash: go clean -modcache"),
            ("allow", "Bash: uv cache clean"),
            ("allow", "Bash: ⚠ OUTSIDE SANDBOX · rm -rf /tmp/old"),
            ("allow", "⚠ NEEDS YOUR YES · Bash: gh pr comment 12"),
        ] {
            let p = captain_core::CreateAskParams {
                body: body.into(),
                task_id: Some(t.clone()),
                run_id: Some(run.clone()),
                kind: Some(captain_core::AskKind::Permission),
                route_to: Some("user".into()),
                ..Default::default()
            };
            let ask = h
                .store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))
                .unwrap()
                .ask;
            let d = serde_json::from_value(json!({"id": ask.id, "decision": decision})).unwrap();
            h.store
                .command_as("user", |c, ctx| c.ask_decide(ctx, &d))
                .unwrap();
        }
        let b = brief(&h, &t);
        assert!(
            b.contains("the result is never pass, even if a criterion"),
            "{b}"
        );
        assert!(
            b.contains("refused these commands, so they never ran:\n  - Bash: go clean -modcache"),
            "{b}"
        );
        assert!(!b.contains("uv cache clean"), "{b}");
        assert!(
            b.contains("the worker recorded no output of it.\n  - Bash: ⚠ OUTSIDE SANDBOX · rm -rf /tmp/old\n  - ⚠ NEEDS YOUR YES · Bash: gh pr comment 12"),
            "{b}"
        );
    }

    /// Luke 12/22: `gh` failed in the verifier's sandbox and it took the PR for missing.
    #[tokio::test]
    async fn the_brief_names_the_pr_the_daemon_opened() {
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        assert!(!brief(&h, &t).contains("pull request"), "auto PR is off");
        for why in ["opened by its worker, draft", "named by its agent"] {
            let n = if why.starts_with("opened") { 7 } else { 8 };
            let text = format!("PR attached ({why}): https://github.com/a/b/pull/{n}");
            h.ok("task.log", json!({"id": t, "kind": "note", "text": text}))
                .await;
        }
        let b = brief(&h, &t);
        assert!(
            b.contains("so it exists: https://github.com/a/b/pull/7."),
            "{b}"
        );
        assert!(
            !b.contains("pull/8"),
            "an agent's own claim is no proof: {b}"
        );
    }

    /// Real Claude, 12/25: "a draft PR is open" could not be checked, as the PR opens only after the
    /// check; the PR that the brief named had been merged.
    #[tokio::test]
    async fn a_pr_that_opens_after_the_check_is_no_open_question() {
        let h = Harness::with_vars(&[("CAPTAIN_AUTO_PR", "1")]).await;
        let later = "opens after this check";
        let root = task(&h, None).await;
        let part = task(&h, Some(&root)).await;
        assert!(!brief(&h, &part).contains(later), "goes out with its tree");
        let p = json!({"title": "r", "prPerSubtask": true, "acceptance": "ok"});
        let root = h.ok("task.create", p).await["task"]["id"].clone();
        let t = task(&h, root.as_str()).await;
        assert!(brief(&h, &t).contains(later));

        let text = "PR attached (opened by its worker, draft): https://github.com/a/b/pull/7";
        let note = json!({"id": t, "kind": "note", "text": text});
        h.ok("task.log", note).await;
        let there = "so it exists: https://github.com/a/b/pull/7.";
        assert!(brief(&h, &t).contains(there));
        let p = serde_json::from_value(json!({"name": "gh", "kind": "github-pr"})).unwrap();
        let added = h.store.command_as("user", |c, ctx| c.source_add(ctx, &p));
        let source = added.unwrap().source.id;
        for (state, open) in [("OPEN", true), ("MERGED", false)] {
            let p = serde_json::from_value(json!({
                "source": source, "changes": [], "keep": [],
                "items": [{"key": "a/b#7", "snapshot": {"state": state}}],
            }))
            .unwrap();
            h.store
                .command_as(&format!("source:{source}"), |c, ctx| {
                    c.source_observe(ctx, &p)
                })
                .unwrap();
            let b = brief(&h, &t);
            assert_eq!((b.contains(there), b.contains(later)), (open, !open), "{b}");
        }
    }

    /// Luke 12/24: GitHub was out of reach for Captain, and the check failed finished work for it.
    #[tokio::test]
    async fn the_brief_leaves_the_push_to_captain() {
        let says = "holds when it is committed on this branch. A push of this branch";
        let off = Harness::new(true).await;
        let t = task(&off, None).await;
        assert!(!brief(&off, &t).contains(says), "Quoll pushes nothing");
        let h = Harness::with_vars(&[("CAPTAIN_AUTO_PR", "1")]).await;
        let t = task(&h, None).await;
        let sub = task(&h, Some(&t)).await;
        for id in [&t, &sub] {
            let b = brief(&h, id);
            assert!(b.contains(says), "{b}");
        }
    }

    #[test]
    fn a_line_of_an_older_daemon_is_still_known_as_that_runs() {
        let old = RELAY_MARK.replacen("Quoll", concat!("Cap", "tain"), 1);
        let line = format!("note: {old} worker r_1: do it again");
        assert!(super::of_one(&["r_1".to_owned()], "daemon", &line));
        assert!(!super::of_one(&["r_2".to_owned()], "daemon", &line));
    }
}
