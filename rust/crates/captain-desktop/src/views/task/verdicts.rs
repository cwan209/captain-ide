//! What the detail panel shows when its verdict line is clicked: the task's verdicts from
//! `verdict.list` (newest first), each with who gave it and what it said. Platform-free.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::model::{Data, ago, unix_seconds};
use crate::{t, tf};

/// At most this many verdicts are listed: older ones were overruled by the newer.
pub const SHOWN: usize = 5;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
struct Item {
    stage: String,
    result: String,
    passed: Option<u32>,
    total: Option<u32>,
    summary: String,
    verifier_run_id: Option<String>,
    created_at: String,
}

/// One verdict as the panel draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictRow {
    /// `PASS 6/6 · 验收者 opus · 3 分钟前`.
    pub head: String,
    pub pass: bool,
    /// What the verifier (or the failing command) said.
    pub summary: String,
}

/// The call that lists `task`'s verdicts.
#[must_use]
pub fn fetch(task: &str) -> (&'static str, Value) {
    ("verdict.list", json!({ "taskId": task }))
}

/// `verdict.list`'s result as rows; `now_s` dates them.
#[must_use]
pub fn rows(v: &Value, d: &Data, now_s: i64) -> Vec<VerdictRow> {
    let items: Vec<Item> = v
        .get("items")
        .cloned()
        .and_then(|x| serde_json::from_value(x).ok())
        .unwrap_or_default();
    let mut first_who: Option<String> = None;
    items
        .into_iter()
        .take(SHOWN)
        .map(|i| {
            let score = match (i.passed, i.total) {
                (Some(p), Some(n)) => format!(" {p}/{n}"),
                _ => String::new(),
            };
            let who = who_judged(&i, d);
            let mut head = format!("{}{score}", i.result.to_uppercase());
            // The newest is the badge above, which already names its judge; an older row names
            // its own only when another one judged it (coordinator 12/21: say it once).
            match &first_who {
                None => first_who = Some(who),
                Some(first) if *first != who => {
                    head.push_str(" · ");
                    head.push_str(&who);
                }
                Some(_) => {}
            }
            if let Some(at) = unix_seconds(&i.created_at) {
                head.push_str(" · ");
                head.push_str(&ago(now_s - at));
            }
            VerdictRow {
                head,
                pass: i.result == "pass",
                summary: i.summary.trim().to_owned(),
            }
        })
        .collect()
}

/// `检查命令`, or `验收者 opus` from the verifier run's model.
fn who_judged(i: &Item, d: &Data) -> String {
    if i.stage == "commands" {
        return t!("检查命令", "check commands").to_owned();
    }
    let model = i
        .verifier_run_id
        .as_deref()
        .and_then(|id| d.runs.get(id))
        .map(|r| r.model.clone());
    match model {
        // Lower case in English, as the verdict line's "(by verifier opus)".
        Some(m) => tf!("验收者 {m}", "verifier {m}"),
        None => t!("验收者", "verifier").to_owned(),
    }
}

/// The line under the rows when the list is empty or failed to load.
#[must_use]
pub fn none_text(failed: bool) -> String {
    if failed {
        t!("验收记录读取失败", "Could not load the verdicts").into()
    } else {
        t!("还没有验收记录", "No verdicts yet").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Run;

    #[test]
    fn rows_name_who_judged_and_when() {
        let mut d = Data::default();
        d.runs.insert(
            "r_v".into(),
            Run {
                id: "r_v".into(),
                model: "opus".into(),
                ..Run::default()
            },
        );
        let v = json!({"items": [
            {"id": "v_1", "taskId": "t_1", "runId": null, "verifierRunId": "r_v", "stage": "verifier",
             "result": "pass", "passed": 6, "total": 6, "summary": " all 6 criteria hold\n",
             "createdAt": "2026-12-21T06:00:00Z"},
            {"id": "v_0", "taskId": "t_1", "runId": null, "verifierRunId": null, "stage": "commands",
             "result": "fail", "passed": null, "total": null, "summary": "`cargo test` failed",
             "createdAt": "2026-12-21T05:00:00Z"}
        ]});
        let now = unix_seconds("2026-12-21T06:03:00Z").unwrap_or_default();
        let r = rows(&v, &d, now);
        // The newest is the badge, which names its judge; an older one by another judge says so.
        assert_eq!(r[0].head, "PASS 6/6 · 3 分钟前");
        assert!(r[0].pass);
        assert_eq!(r[0].summary, "all 6 criteria hold");
        assert_eq!(r[1].head, "FAIL · 检查命令 · 1 小时前");
        assert!(rows(&json!({}), &d, now).is_empty());
    }
}
