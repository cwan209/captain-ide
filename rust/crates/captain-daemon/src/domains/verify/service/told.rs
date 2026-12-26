//! What the person told the agents, as a verifier reads it: the task's own, and that of one version
//! of an eval.

use captain_core::Core;
use captain_core::domains::runs::{RunListParams, RunTrial};
use captain_protocol::CaptainError;

use super::person::{added, answered, answers, asks_something, logged, of_one};

/// The brief's section for `lines`, or nothing.
pub(super) fn section(lines: &[String]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "## What the person told the agents directly\n\nThe person typed this into an agent's terminal, sent it a message (themselves or through Quoll), answered an agent's question, or added a subtask, about the task or one of its subtasks. Where it narrows or changes the brief or a criterion, judge against the person's words. Each thing they ask the result to have or do counts as one more acceptance criterion, also when the list below the task does not name it: a request made after the task was first done is what this round is about. A later request replaces an earlier one it contradicts. When something could not be looked at (no browser, no network) and they answered to take it as it is or to leave that out, do not ask them a second time: the criterion is `- [pass] <the criterion>: not looked at, the person said \"<their words, copied>\"`, and it counts as met. Questions, answers to a \"may I\", and remarks on how to work are not criteria. {}\n{}",
        added::COUNTS,
        lines.join("\n")
    )
}

/// What the person told one version of an eval.
#[derive(Debug, Default)]
pub(crate) struct Told {
    /// The brief's section, or empty.
    pub section: String,
    /// Messages sent to it or typed in its terminal, without its answered questions.
    pub messages: usize,
}

/// The words for one version of an eval: only what that version was told. Its verifier read the
/// frozen task alone, so a version that did what the person had answered it could lose a criterion
/// for it (12/23).
pub(crate) fn to_version(
    c: &Core,
    task_id: &str,
    version: &RunTrial,
) -> Result<Told, CaptainError> {
    let mut runs = Vec::new();
    let mut cursor = None;
    loop {
        let page = c.run_list(&RunListParams {
            task_id: Some(task_id.to_owned()),
            limit: Some(200),
            cursor,
            ..RunListParams::default()
        })?;
        runs.extend(
            page.items
                .into_iter()
                .filter(|r| {
                    r.trial_id.as_deref() == Some(version.trial_id.as_str())
                        && r.variant == Some(version.variant)
                })
                .map(|r| r.id),
        );
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let mut lines: Vec<String> = logged(c, task_id)?
        .into_iter()
        .filter(|i| of_one(&runs, "", &i.text))
        .filter_map(|i| Some(i.text.strip_prefix("note: ")?.to_owned()))
        .filter(|n| asks_something(n))
        .map(|n| format!("- {n}"))
        .collect();
    let messages = lines.len();
    let mut asks = answered(c, task_id)?;
    asks.retain(|a| a.run_id.as_ref().is_some_and(|r| runs.contains(r)));
    lines.extend(answers(&asks).into_iter().map(|a| format!("- {a}")));
    Ok(Told {
        section: section(&lines),
        messages,
    })
}

#[cfg(test)]
mod tests {
    use captain_core::domains::runs::RunTrial;
    use serde_json::json;

    use super::to_version;
    use crate::domains::git::worktrees::OwnWork;
    use crate::domains::policies::typed_input::{RELAY_MARK, TYPED_MARK};
    use crate::testkit::Harness;

    async fn task(h: &Harness) -> String {
        let p = json!({"title": "t", "brief": "do it", "acceptance": "1. it works"});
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

    /// A version of the eval `trial` that asks, is told `said`, and logs what it did.
    fn version(h: &Harness, t: &str, trial: &str, variant: i64, said: &str) {
        use captain_core::domains::asks::AnswerParams;
        use captain_core::domains::runs::CreateRunParams;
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
    async fn a_verifier_reads_what_its_version_was_told_and_the_task_only_the_picked_one() {
        use captain_core::domains::trials::{
            CreateTrialParams, NewTrialVariant, PickParams, StopTrialParams,
        };
        let h = Harness::new(true).await;
        let t = task(&h).await;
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

        for (variant, said, other) in [(1, "Greek", "Latin"), (2, "Latin", "Greek")] {
            let one = RunTrial {
                trial_id: trial.clone(),
                variant,
            };
            let told = h.store.query(|c| to_version(c, &t, &one)).unwrap();
            assert_eq!(told.messages, 2);
            let told = told.section;
            assert!(!told.contains(other), "{told}");
            assert!(told.contains(&format!("only {said}")), "{told}");
            assert!(told.contains(&format!("really {said}")), "{told}");
            assert!(told.contains(&format!("answered: {said}")), "{told}");
            assert!(!told.contains("wrote it"), "evidence is no request: {told}");
        }
        let nobody = RunTrial {
            trial_id: trial.clone(),
            variant: 3,
        };
        let none = h.store.query(|c| to_version(c, &t, &nobody)).unwrap();
        assert_eq!((none.section.as_str(), none.messages), ("", 0));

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
}
