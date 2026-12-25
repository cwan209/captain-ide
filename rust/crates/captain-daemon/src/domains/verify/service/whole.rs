//! The check of a whole tree at its end. Most subtasks were finished by their tests alone
//! (`by_tests.rs`), so this is the first look anyone takes at them, and the last one before the person
//! has the result (Luke 12/25). The brief names them with their criteria, and asks to use the thing.

use captain_core::{
    Core, Task, TaskIntent, TaskNode, TaskVerify, Verdict, VerdictResult, VerdictStage,
};
use captain_protocol::CaptainError;

use super::Verify;

/// Of one subtask's criteria.
const CHARS: usize = 700;

const RULES: &str = "Quoll saw the tests of the subtasks below pass, but no verifier looked at them, and after you comes only the person. So do not judge from the code and the evidence alone: start what was built the way the person would, go through it once from beginning to end, and see on the way that what is listed here holds, above all where one subtask's work meets another's (a value one writes and another reads, a link, who may do what). Look at the code only for what does not show that way. Group it: a few walks through the program, not one check per line. Stop what you started.\n\nThese lines are not criteria of this task: they get no line of their own in the summary and no place in --total. Where one does not hold, a criterion of this task that rests on it is [fail]; when none does, record at most partial and say it in the first sentence, naming the subtask. Name everything you find now: another round costs as much as this one.";

/// The check of a sign-in took 22 seconds and only read the code (real Claude, 12/25).
const TRY_IT: &str = "## Why this task is checked by itself\n\nMost subtasks are finished by their tests. This one was marked because a mistake in it costs a lot, so reading the code and seeing its tests pass is not enough. Start it and try it: the way it is meant to be used, and the ways somebody could get around it or lose something by it (not signed in, a wrong password, another person's data, the same thing sent twice, a step that breaks off half-way), as far as they fit the task. Use made-up data only, in a copy of any database, and nothing outside this computer.";

/// A test that failed on Python 3.11 reached main while every check had run on the machine's 3.9
/// (real Claude, 12/25).
const VERSIONS: &str = "## Which versions this holds for\n\nWhere the project promises versions of its language or runtime (README, `requires-python`, `engines`, a CI matrix), compare them with the one the tests ran on. Is another promised version installed on this computer already, run the tests once with the oldest and the newest of those too; install nothing for it. Under Details name the versions the tests ran on, and the promised ones that this final code was not run on. A version that is not installed never lowers the result; a test that fails on a promised one does.";

fn newest(all: &[Verdict]) -> Option<&Verdict> {
    all.iter().find(|v| v.stage == VerdictStage::Verifier)
}

/// The finished work under `task` that no verifier passed. After an earlier check of `task` only what
/// changed since: the rest was looked at then.
pub(super) fn unseen(c: &Core, task: &Task) -> Result<Vec<Task>, CaptainError> {
    let nodes = c.task_nodes()?;
    let before = c.verdict_list(&task.id)?;
    let before = newest(&before).map(|v| v.created_at.as_str());
    let kids = |id: &str| {
        let mut kids: Vec<&TaskNode> = nodes
            .values()
            .filter(|n| n.task.parent_id.as_deref() == Some(id) && n.task.archived_at.is_none())
            .collect();
        kids.sort_by(|a, b| b.task.created_at.cmp(&a.task.created_at));
        kids
    };
    let mut out = Vec::new();
    let mut open = kids(&task.id);
    while let Some(n) = open.pop() {
        // Its own PR is out already, with a check of its own.
        if c.is_pr_unit(&n.task)? {
            continue;
        }
        open.extend(kids(&n.task.id));
        let seen = c.verdict_list(&n.task.id)?;
        let passed = newest(&seen).is_some_and(|v| v.result == VerdictResult::Pass);
        let old = before.is_some_and(|b| n.task.updated_at.as_str() <= b);
        if n.task.intent == TaskIntent::Done && !passed && !old {
            out.push(n.task.clone());
        }
    }
    Ok(out)
}

fn told(t: &Task) -> String {
    let all = t.acceptance.trim();
    let mut text: String = all.chars().take(CHARS).collect();
    if text.len() < all.len() {
        text.push('…');
    }
    let lines: Vec<String> = text.lines().map(|l| format!("  {l}")).collect();
    format!("- {}\n{}", t.title, lines.join("\n"))
}

impl Verify {
    /// For the check of a main task, whose work goes out next, and of one marked for its own.
    pub(super) fn deeper(task: &Task) -> String {
        if task.parent_id.is_some() && task.verify == Some(TaskVerify::Own) {
            TRY_IT.to_owned()
        } else if task.parent_id.is_none() && !task.no_repo {
            VERSIONS.to_owned()
        } else {
            String::new()
        }
    }

    /// For the brief of `task`; empty when nothing under it is left to look at.
    pub(super) fn whole(&self, task: &Task) -> Result<String, CaptainError> {
        let unseen = self.store.query(|c| unseen(c, task))?;
        if unseen.is_empty() {
            return Ok(String::new());
        }
        let all: Vec<String> = unseen.iter().map(told).collect();
        Ok(format!(
            "## Nobody has looked at these yet\n\n{RULES}\n\n{}",
            all.join("\n")
        ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::{record, started};
    use crate::testkit::Harness;

    async fn new(h: &Harness, title: &str, parent: Option<&str>) -> String {
        let mut p =
            json!({"title": title, "brief": "b", "acceptance": format!("1. {title} holds")});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
        }
        let id = h.ok("task.create", p).await["task"]["id"].clone();
        id.as_str().unwrap().to_owned()
    }

    async fn done(h: &Harness, id: &str) {
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        let p = json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}});
        h.ok("task.update", p).await;
    }

    async fn check(h: &Harness, id: &str) -> (String, String) {
        let out: Value = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        (run, started(h).pop().unwrap().brief)
    }

    #[tokio::test]
    async fn the_last_check_hears_of_what_no_verifier_saw() {
        let h = Harness::new(true).await;
        let root = new(&h, "site", None).await;
        let part = new(&h, "part", Some(&root)).await;
        let (login, page) = (
            new(&h, "login", Some(&part)).await,
            new(&h, "page", Some(&part)).await,
        );
        let v = h.ok("task.get", json!({"id": login})).await["task"]["version"].clone();
        let own = json!({"id": login, "expectVersion": v, "patch": {"verify": "own"}});
        h.ok("task.update", own).await;
        let (run, brief) = check(&h, &login).await;
        assert!(brief.contains(super::TRY_IT) && !brief.contains(super::VERSIONS));
        let pass =
            json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"});
        record(&h, &run, &login, pass).await;
        for id in [&login, &page, &part] {
            done(&h, id).await;
        }
        let (run, brief) = check(&h, &root).await;
        let list = brief.split("## Nobody has looked").nth(1).unwrap();
        assert!(list.contains("- page\n  1. page holds"), "{list}");
        assert!(!list.contains("login holds"), "{list}");
        assert!(brief.contains(super::VERSIONS), "{brief}");

        // The next one looks at what came after.
        let partial =
            json!({"result": "partial", "passed": 0, "total": 1, "summary": "1. [fail] no"});
        record(&h, &run, &root, partial).await;
        h.rt.clock.advance(1_000);
        let fix = new(&h, "fix", Some(&root)).await;
        done(&h, &fix).await;
        let (_, brief) = check(&h, &root).await;
        let list = brief.split("## Nobody has looked").nth(1).unwrap();
        assert!(
            list.contains("fix holds") && !list.contains("page holds"),
            "{list}"
        );
    }

    #[tokio::test]
    async fn a_task_without_subtasks_has_no_such_list() {
        let h = Harness::new(true).await;
        let id = new(&h, "alone", None).await;
        assert!(!check(&h, &id).await.1.contains("Nobody has looked"));
    }
}
