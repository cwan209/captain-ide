//! Which checks a task had, newest first: one for each verifier, and one for check commands that
//! failed, after which no verifier starts, or that finished the task without one.

use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::Value;

use crate::store::model::{Data, Node, Run, ago, unix_seconds};
use crate::views::score;
use crate::views::task::menu::is_live;
use crate::{t, tf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    id: String,
    stage: String,
    pub result: String,
    pub passed: Option<u32>,
    pub total: Option<u32>,
    pub summary: String,
    /// Of check commands: the worker's.
    pub run_id: Option<String>,
    verifier_run_id: Option<String>,
    created_at: String,
}

impl Verdict {
    /// The person took the result as it was: no check of its own.
    fn is_check(&self) -> bool {
        !score::accepted(&self.result, self.passed, self.total)
    }

    #[must_use]
    pub fn words(&self) -> String {
        score::words(&self.result, self.passed, self.total)
    }

    /// `检查命令`, or `测试` where the worker's own finished the task.
    #[must_use]
    pub fn commands_name(&self) -> &'static str {
        if self.summary.starts_with(score::TESTS_PASSED) {
            t!("测试", "tests")
        } else {
            t!("检查命令", "check commands")
        }
    }

    /// They finished the task: no verifier looks at a subtask that its tests show to work.
    #[must_use]
    pub fn finished_by_commands(&self) -> bool {
        self.stage == "commands" && self.result == "pass"
    }
}

/// `verdict.list`'s answer.
#[must_use]
pub fn verdicts(answer: &Result<Value, CaptainError>) -> Option<Vec<Verdict>> {
    let items = answer.as_ref().ok()?.get("items")?;
    serde_json::from_value(items.clone()).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its verifier's run, or the verdict of the commands.
    pub key: String,
    pub run: Option<String>,
    /// `haiku · 没过 1/3`.
    pub label: String,
    pub live: bool,
    /// The verifier's, once it gave one.
    pub verdict: Option<Verdict>,
    /// What the check commands before it said.
    pub commands: Option<Verdict>,
    began: String,
    over: String,
}

impl Entry {
    /// `3 分钟前`, once it is over.
    #[must_use]
    pub fn ago(&self, now_s: i64) -> Option<String> {
        let at = unix_seconds(&self.over).filter(|_| !self.live)?;
        Some(ago(now_s - at))
    }
}

/// A verifier of finished work: not one that reads a plan, nor one of an eval's versions.
fn judges(r: &Run, task: &str) -> bool {
    r.role == "verifier"
        && r.task_id.as_deref() == Some(task)
        && r.purpose.as_deref() != Some("plan_check")
        && r.variant.is_none()
}

/// Whether a verifier is at work on `task` now.
#[must_use]
pub fn going_on(d: &Data, task: &str) -> bool {
    verifier_of(d, task).is_some()
}

/// The verifier at work on `task`; the first of several.
#[must_use]
pub fn verifier_of<'a>(d: &'a Data, task: &str) -> Option<&'a Run> {
    let live = d.runs.values().filter(|r| judges(r, task) && is_live(r));
    live.min_by_key(|r| (&r.created_at, &r.id))
}

impl Entry {
    /// The check commands that run now: no verifier has started yet.
    #[must_use]
    pub fn commands_now() -> Self {
        Self {
            key: "now".into(),
            run: None,
            label: t!("检查命令 · 运行中", "check commands · running").into(),
            live: true,
            verdict: None,
            commands: None,
            began: String::new(),
            over: String::new(),
        }
    }
}

/// Whether there is a check to show for `n`: one at work, or an earlier one.
#[must_use]
pub fn any(d: &Data, n: &Node) -> bool {
    d.runs.values().any(|r| judges(r, &n.id))
        || n.verdict.as_ref().is_some_and(|v| v.stage == "commands")
}

#[must_use]
pub fn entries(d: &Data, task: &str, verdicts: &[Verdict]) -> Vec<Entry> {
    let commands = |v: &&Verdict| v.stage == "commands";
    let mut out: Vec<Entry> = d
        .runs
        .values()
        .filter(|r| judges(r, task))
        .map(|r| {
            let at = r.created_at.clone().unwrap_or_default();
            let mine = |v: &&Verdict| v.verifier_run_id.as_deref() == Some(r.id.as_str());
            let verdict = verdicts.iter().find(mine).cloned();
            let live = is_live(r);
            let how = match &verdict {
                Some(v) => v.words(),
                None if live => t!("验收中", "Verifying").to_owned(),
                None => t!("没有结论", "no verdict").to_owned(),
            };
            // Those of an earlier round are not this one's: a verdict stands between.
            let before = verdicts
                .iter()
                .filter(|v| v.is_check() && v.created_at <= at)
                .max_by(|a, b| a.created_at.cmp(&b.created_at));
            Entry {
                key: r.id.clone(),
                run: Some(r.id.clone()),
                label: format!("{} · {how}", r.model),
                live,
                commands: before.filter(commands).cloned(),
                verdict,
                over: r.ended_at.clone().unwrap_or_default(),
                began: at,
            }
        })
        .collect();
    let done = d.node(task).is_some_and(|n| n.intent == "done");
    // Those that passed stand by themselves only where nobody looked after them.
    let last = verdicts.first().filter(|v| {
        let after = |e: &Entry| e.began >= v.created_at;
        done && v.finished_by_commands() && !out.iter().any(after)
    });
    let failed = |v: &&Verdict| commands(v) && v.result != "pass";
    out.extend(verdicts.iter().filter(failed).chain(last).map(|v| Entry {
        key: v.id.clone(),
        run: None,
        label: format!("{} · {}", v.commands_name(), v.words()),
        live: false,
        verdict: None,
        commands: Some(v.clone()),
        began: v.created_at.clone(),
        over: v.created_at.clone(),
    }));
    // By their start: those of one panel keep their places while they end one after another.
    out.sort_by(|a, b| b.began.cmp(&a.began).then_with(|| a.key.cmp(&b.key)));
    out
}

/// `验到第 2 条，共 5 条：测试都通过`; `None` when the verifier did not say.
#[must_use]
pub fn progress(at: &[usize], acceptance: &str) -> Option<String> {
    let lines = crate::views::plan::table::rows::lines(acceptance);
    let of = lines.len();
    match at {
        [] => None,
        [n] => {
            let text = &lines.get(n - 1)?.text;
            Some(tf!(
                "验到第 {n} 条，共 {of} 条：{text}",
                "At criterion {n} of {of}: {text}"
            ))
        }
        several => {
            let all = several.iter().all(|n| *n <= of).then(|| numbers(several))?;
            Some(tf!(
                "同时验第 {all} 条，共 {of} 条",
                "At criteria {all} of {of}"
            ))
        }
    }
}

/// `1、2、3`.
#[must_use]
pub fn numbers(of: &[usize]) -> String {
    let all: Vec<String> = of.iter().map(ToString::to_string).collect();
    all.join(t!("、", ", "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(id: &str, created: &str, ended: Option<&str>) -> Run {
        Run {
            id: id.into(),
            task_id: Some("t_1".into()),
            role: "verifier".into(),
            model: "haiku".into(),
            state: if ended.is_some() { "exited" } else { "working" }.into(),
            created_at: Some(created.into()),
            ended_at: ended.map(Into::into),
            ..Run::default()
        }
    }

    fn data(runs: Vec<Run>) -> Data {
        Data {
            runs: runs.into_iter().map(|r| (r.id.clone(), r)).collect(),
            ..Data::default()
        }
    }

    #[test]
    fn each_check_has_its_verdict_and_the_commands_before_it() {
        let mut plan = run("r_p", "2026-12-24T06:30:00Z", None);
        plan.purpose = Some("plan_check".into());
        let mut eval = run("r_e", "2026-12-24T06:30:00Z", None);
        eval.variant = Some(1);
        let d = data(vec![
            run("r_1", "2026-12-24T06:01:00Z", Some("2026-12-24T06:02:00Z")),
            run("r_2", "2026-12-24T06:20:00Z", None),
            plan,
            eval,
        ]);
        let answer = Ok(json!({"items": [
            {"id": "v_3", "stage": "commands", "result": "pass", "summary": "ok",
             "createdAt": "2026-12-24T06:19:00Z"},
            {"id": "v_2", "stage": "commands", "result": "fail", "summary": "`make` failed",
             "createdAt": "2026-12-24T06:10:00Z"},
            {"id": "v_1", "stage": "verifier", "result": "fail", "passed": 1, "total": 3,
             "summary": "s", "verifierRunId": "r_1", "createdAt": "2026-12-24T06:01:50Z"}
        ]}));
        let v = verdicts(&answer).unwrap();
        let e = entries(&d, "t_1", &v);
        let seen: Vec<_> = e
            .iter()
            .map(|e| (e.key.as_str(), e.label.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("r_2", "haiku · 验收中"),
                ("v_2", "检查命令 · 没过"),
                ("r_1", "haiku · 没过 1/3"),
            ]
        );
        assert_eq!(e[0].commands.as_ref().map(|v| v.id.as_str()), Some("v_3"));
        assert_eq!(e[2].commands, None, "nothing ran before the first one");
        assert_eq!(e[0].ago(0), None);
        let now = unix_seconds("2026-12-24T06:22:00Z").unwrap();
        assert_eq!(e[2].ago(now).as_deref(), Some("20 分钟前"));
        assert!(going_on(&d, "t_1") && !going_on(&d, "t_2"));
    }

    /// "Nothing is being checked now", said of a subtask that was finished by its tests.
    #[test]
    fn tests_that_finished_the_task_are_a_check_of_their_own() {
        let answer = Ok(json!({"items": [
            {"id": "v_1", "stage": "commands", "result": "pass", "summary": "tests passed: `make`",
             "createdAt": "2026-12-24T06:10:00Z"}]}));
        let v = verdicts(&answer).unwrap();
        let seen = |intent: &str, runs: Vec<Run>| -> Vec<String> {
            let mut d = data(runs);
            d.nodes.push(Node {
                id: "t_1".into(),
                intent: intent.into(),
                ..Node::default()
            });
            let all = entries(&d, "t_1", &v);
            all.into_iter().map(|e| e.label).collect()
        };
        assert_eq!(seen("done", vec![]), ["测试 · 通过"]);
        // Its verifier is about to start, or did.
        assert!(seen("verify", vec![]).is_empty());
        let later = run("r_1", "2026-12-24T06:11:00Z", None);
        assert_eq!(seen("done", vec![later]), ["haiku · 验收中"]);
    }

    #[test]
    fn an_earlier_rounds_commands_are_not_this_ones() {
        let d = data(vec![run("r_2", "2026-12-24T06:20:00Z", None)]);
        let answer = Ok(json!({"items": [
            {"id": "v_2", "stage": "verifier", "result": "fail", "verifierRunId": "r_1",
             "createdAt": "2026-12-24T06:02:00Z"},
            {"id": "v_1", "stage": "commands", "result": "pass", "createdAt": "2026-12-24T06:01:00Z"}
        ]}));
        let e = entries(&d, "t_1", &verdicts(&answer).unwrap());
        assert_eq!(e[0].commands, None);
    }

    #[test]
    fn the_criterion_it_is_at_is_named_only_when_the_task_has_it() {
        let two = "1. It builds\n2. Tests pass";
        assert_eq!(
            progress(&[2], two).as_deref(),
            Some("验到第 2 条，共 2 条：Tests pass")
        );
        assert_eq!(
            progress(&[1, 2], two).as_deref(),
            Some("同时验第 1、2 条，共 2 条")
        );
        assert_eq!(progress(&[3], two), None);
        assert_eq!(progress(&[1, 3], two), None);
        assert_eq!(progress(&[], two), None);
    }
}
