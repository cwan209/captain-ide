//! What the verifier reads besides the brief: the worker's evidence, and what the person told the
//! agents of the tree. A parent is judged on its children's work, so the person's words to any
//! agent below it count too. #658: the person answered a child worker's question (`delete` asks
//! y/N first), the parent's criterion still read "after delete 1 the item is gone", and the
//! verifier, who never saw the answer, returned partial.

use captain_adapters::claude_code::approval::OUTSIDE_SANDBOX_MARK;
use captain_core::domains::tasks::{HistoryParams, TaskTreeParams};
use captain_core::{Ask, AskKind, AskListParams, AskState, Core};
use captain_protocol::CaptainError;

use crate::domains::policies::typed_input::{RELAY_MARK, TYPED_MARK};
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::text::clip;

/// How `task.openPr` notes a PR it opened.
const OPENED_PR: &str = "note: PR attached (opened by its worker";

/// The task's own evidence lines, and the person's words to the agents of its tree.
pub(super) struct Notes {
    pub evidence: Vec<String>,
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
    let mut person = Vec::new();
    let mut refused = Vec::new();
    let mut allowed = Vec::new();
    let mut prs = Vec::new();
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
        for text in logged(c, &t.id, &others)? {
            if let Some(e) = text.strip_prefix("evidence:").filter(|_| own) {
                evidence.push(format!("- {}", e.trim()));
            } else if let Some(pr) = text.strip_prefix(OPENED_PR).filter(|_| own) {
                prs.extend(prs_in(pr).into_iter().map(|(_, url)| url));
            } else if let Some(n) = text.strip_prefix("note: ")
                && (n.starts_with(TYPED_MARK) || n.starts_with(RELAY_MARK))
            {
                person.push(format!("- {on}{n}"));
            }
        }
        let asks = answered(c, &t.id, &others)?;
        person.extend(answers(&asks).into_iter().map(|a| format!("- {on}{a}")));
        refused.extend(refusals(&asks).into_iter().map(|r| format!("  - {on}{r}")));
        allowed.extend(
            allowed_outside(&asks)
                .into_iter()
                .map(|r| format!("  - {on}{r}")),
        );
    }
    Ok(Notes {
        evidence,
        person,
        refused,
        allowed,
        prs,
    })
}

/// Every log line of the task. All pages: they come oldest first, so one page of a busy task
/// ended before the message that reopened it. Without what the runs in `others` logged or were told.
fn logged(c: &Core, task_id: &str, others: &[String]) -> Result<Vec<String>, CaptainError> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let page = c.task_history(&HistoryParams {
            id: task_id.to_owned(),
            limit: Some(500),
            cursor,
        })?;
        out.extend(
            page.items
                .into_iter()
                .filter(|i| i.kind == "task.logged" && !of_one(others, &i.actor, &i.text))
                .map(|i| i.text),
        );
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(out);
        }
    }
}

/// Whether one of `runs` logged this line, or it notes what that run was told.
fn of_one(runs: &[String], actor: &str, text: &str) -> bool {
    let told = [TYPED_MARK, RELAY_MARK]
        .iter()
        .find_map(|m| text.strip_prefix("note: ")?.strip_prefix(m))
        // "<mark> <role> <run> (…): …" or "<mark> <role> <run>: …"
        .and_then(|rest| rest.split_whitespace().nth(1))
        .map(|run| run.trim_end_matches(':'));
    let by = actor.strip_prefix("run:");
    runs.iter()
        .any(|r| Some(r.as_str()) == by || Some(r.as_str()) == told)
}

/// The task's asks the person answered, oldest first. A leader's answer is the agents deciding
/// among themselves, not the person, so it does not count.
fn answered(c: &Core, task_id: &str, others: &[String]) -> Result<Vec<Ask>, CaptainError> {
    let page = c.ask_list(&AskListParams {
        state: Some(AskState::Answered),
        task_id: Some(task_id.to_owned()),
        limit: Some(100),
        ..AskListParams::default()
    })?;
    Ok(page
        .items
        .into_iter()
        .rev()
        .filter(|a| a.closed_by.as_deref() == Some("user"))
        .filter(|a| a.run_id.as_ref().is_none_or(|r| !others.contains(r)))
        .collect())
}

/// Questions an agent asked, and failed checks, that the person answered in words. Without the
/// second the check they answered ran again without their answer and failed the same way (#578).
fn answers(asks: &[Ask]) -> Vec<String> {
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

/// Cards for a command outside the sandbox that the person allowed. The verifier saw such a command
/// in the worker's evidence and called it a way around the sandbox (Mac mini 12/22).
fn allowed_outside(asks: &[Ask]) -> Vec<String> {
    asks.iter()
        .filter(|a| a.kind == AskKind::Permission && a.body.contains(OUTSIDE_SANDBOX_MARK))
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
        h.domains.verify.brief(&task, Some(&own), &[]).unwrap()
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
        let b = brief(&h, &plain);
        assert!(!b.contains("told the agents directly"), "{b}");
        assert!(!b.contains("\n\n\n"), "{b}");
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

    /// A version of the eval `trial` that asks, is told `said`, and logs what it did.
    fn version(h: &Harness, t: &str, trial: &str, variant: i64, said: &str) {
        use captain_core::domains::asks::AnswerParams;
        use captain_core::domains::runs::{CreateRunParams, RunTrial};
        use captain_core::domains::tasks::LogParams;
        use captain_core::domains::trials::VariantRunParams;
        let p = CreateRunParams {
            task_id: Some(t.to_owned()),
            role: captain_core::RunRole::Worker,
            purpose: None,
            adapter: "claude-code".into(),
            model: "opus".into(),
            effort: None,
            cwd: "/wt".into(),
            session_ref: None,
            resumed_from: None,
            run_token: format!("0123456789abcdef-{variant}"),
            log_path: "/l".into(),
            id: None,
            trial: Some(RunTrial {
                trial_id: trial.to_owned(),
                variant,
            }),
        };
        let run = h
            .store
            .command_as("user", |c, ctx| c.run_create(ctx, &p))
            .unwrap()
            .run
            .run
            .id;
        let p = VariantRunParams {
            trial_id: trial.to_owned(),
            variant,
            run_id: run.clone(),
        };
        h.store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &p))
            .unwrap();
        let by = format!("run:{run}");
        let p = captain_core::CreateAskParams {
            body: "Which language?".into(),
            task_id: Some(t.to_owned()),
            run_id: Some(run.clone()),
            route_to: Some("user".into()),
            ..Default::default()
        };
        let ask = h
            .store
            .command_as(&by, |c, ctx| c.ask_create(ctx, &p))
            .unwrap()
            .ask;
        let p = AnswerParams {
            id: ask.id,
            text: said.into(),
        };
        h.store
            .command_as("user", |c, ctx| c.ask_answer_recording(ctx, &p))
            .unwrap();
        for (actor, kind, text) in [
            (by.as_str(), "evidence", format!("wrote it in {said}")),
            (
                "user",
                "note",
                format!("{TYPED_MARK} worker {run} (message): only {said}"),
            ),
            (
                "system",
                "note",
                format!("{RELAY_MARK} worker {run}: really {said}"),
            ),
        ] {
            let p = LogParams {
                id: t.to_owned(),
                kind: kind.into(),
                text,
            };
            h.store
                .command_as(actor, |c, ctx| c.task_log(ctx, &p))
                .unwrap();
        }
    }

    /// Real eval 12/23: two versions were told opposite things, and the verifier of the picked work
    /// read both.
    #[tokio::test]
    async fn the_brief_leaves_out_what_versions_not_picked_were_told_and_logged() {
        use captain_core::domains::trials::{
            CreateTrialParams, NewTrialVariant, PickParams, StopTrialParams,
        };
        let h = Harness::new(true).await;
        let t = task(&h, None).await;
        let p = CreateTrialParams {
            task_id: t.clone(),
            brief_snapshot: "do it".into(),
            brief_hash: "h".into(),
            base_sha: "abc".into(),
            budget_usd: 4.0,
            verifier_model: "sonnet".into(),
            variants: (1..=2)
                .map(|k| NewTrialVariant {
                    model: "opus".into(),
                    effort: None,
                    branch: format!("b{k}"),
                    worktree_path: format!("/wt/{k}"),
                })
                .collect(),
            id: None,
        };
        let trial = h
            .store
            .command_as("user", |c, ctx| c.trial_create(ctx, &p))
            .unwrap()
            .trial
            .trial
            .id;
        version(&h, &t, &trial, 1, "Greek");
        version(&h, &t, &trial, 2, "Latin");
        let b = brief(&h, &t);
        assert!(!b.contains("Greek") && !b.contains("Latin"), "{b}");

        let stop = StopTrialParams {
            trial_id: trial.clone(),
            ..StopTrialParams::default()
        };
        h.store
            .command_as("user", |c, ctx| c.trial_stop(ctx, &stop))
            .unwrap();
        let pick = PickParams {
            trial_id: trial,
            variant: 2,
            reason: "better".into(),
        };
        h.store
            .command_as("user", |c, ctx| c.trial_pick(ctx, &pick))
            .unwrap();
        let b = brief(&h, &t);
        assert!(!b.contains("Greek"), "{b}");
        for said in [
            "wrote it in Latin",
            "only Latin",
            "really Latin",
            "The person answered: Latin",
        ] {
            assert!(b.contains(said), "{said}: {b}");
        }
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
            b.contains("not a way around it:\n  - Bash: ⚠ OUTSIDE SANDBOX · rm -rf /tmp/old"),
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
}
