//! `task.improve`'s answer, parsed leniently, and the few words the page says about it.

use serde::Deserialize;
use serde_json::Value;

use crate::views::report::fmt::money;
use crate::{t, tf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Counted {
    pub called_back: u64,
    pub ms: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Evidence {
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Point {
    pub saves: String,
    pub title: String,
    pub problem: String,
    pub change: String,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub now: Counted,
    pub share: f64,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CalledBack {
    pub times: u64,
    pub closed_by_themselves: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Found {
    pub generated_at: String,
    pub tasks: Vec<Value>,
    pub called_back: CalledBack,
    pub points: Vec<Point>,
}

/// `None`: nobody has asked for it yet.
#[must_use]
pub fn parse(v: &Value) -> Option<Found> {
    serde_json::from_value(v.get("improvements")?.clone()).ok()?
}

impl Found {
    /// The number to compare from one version to the next: calls back for each task.
    #[must_use]
    pub fn headline(&self) -> String {
        if self.called_back.times == 0 {
            return t!(
                "批准计划以后，没再叫你回来过",
                "After you approved a plan, you were never called back"
            )
            .into();
        }
        #[allow(clippy::cast_precision_loss)]
        let each = self.called_back.times as f64 / self.tasks.len().max(1) as f64;
        tf!(
            "批准计划以后，平均每个任务还叫你回来 {each:.1} 次",
            "After you approved a plan, each task called you back {each:.1} times"
        )
    }

    /// What the headline was counted from.
    #[must_use]
    pub fn counted(&self) -> String {
        let (n, times) = (self.tasks.len(), self.called_back.times);
        let mut out = tf!("看了这个仓库的 {n} 个任务", "{n} tasks of this repository");
        if times > 0 {
            out += &tf!("，共 {times} 次", ", {times} times in all");
        }
        let gone = self.called_back.closed_by_themselves;
        if gone > 0 {
            out += &tf!(
                "，其中 {gone} 次没等你处理就自己关了",
                ", {gone} closed before you did anything"
            );
        }
        out
    }
}

impl Point {
    /// Whether an agent can do it in the repository. What only Quoll's own program could change
    /// starts so (`report::improve::judge`), and a task for it would find nothing to change.
    #[must_use]
    pub fn doable(&self) -> bool {
        let change = self.change.trim_start();
        let own = change.starts_with("Quoll 自己"); // lang: as-is
        !own && !change.starts_with("Quoll itself")
    }

    /// What Quoll is told when the person wants it. Not as a new task: some of it is about how the
    /// work is split, and Quoll knows which it is.
    #[must_use]
    pub fn words(&self, task: &str) -> String {
        tf!(
            "照这条改进来做：{}\n{}\n\n原因：{}\n（来自任务 {task} 的报告，改的是它所在的仓库：脚本，或 AGENTS.md 里给 agent 的要求）",
            "Make this improvement: {}\n{}\n\nWhy: {}\n(From the report of task {task}; change that task's repository: a script, or what AGENTS.md asks of agents.)",
            self.title,
            self.change,
            self.problem
        )
    }

    /// What it could save, in the one thing that counts most for it. An estimate, and it says so.
    #[must_use]
    pub fn saving(&self) -> String {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let part = |n: u64| (n as f64 * self.share.clamp(0.0, 1.0)).round() as u64;
        let back = part(self.now.called_back);
        if self.saves == "attention" && back > 0 {
            return tf!("约少叫你 {back} 次", "about {back} fewer calls");
        }
        let usd = self.now.usd * self.share;
        let cash = money(usd, false);
        if self.saves == "tokens" {
            return tf!("约省 {cash}", "about {cash} less");
        }
        // Seconds would claim more than an estimate knows.
        let min = ((part(self.now.ms) + 30_000) / 60_000).max(1);
        if usd < 0.01 {
            tf!("约省 {min} 分钟", "about {min} minutes less")
        } else {
            tf!(
                "约省 {min} 分钟，{cash}",
                "about {min} minutes and {cash} less"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_calls_back_are_told_for_each_task() {
        assert_eq!(parse(&json!({"improvements": null})), None);
        let f = parse(&json!({"improvements": {"tasks": [{}, {}, {}, {}],
            "calledBack": {"times": 13, "closedByThemselves": 2}, "points": [], "new": 1}}))
        .unwrap();
        assert_eq!(f.headline(), "批准计划以后，平均每个任务还叫你回来 3.2 次");
        assert_eq!(
            f.counted(),
            "看了这个仓库的 4 个任务，共 13 次，其中 2 次没等你处理就自己关了"
        );
        let none = Found::default();
        assert_eq!(none.headline(), "批准计划以后，没再叫你回来过");
    }

    #[test]
    fn a_point_says_what_it_saves_first() {
        let mut p = Point {
            saves: "attention".into(),
            now: Counted {
                called_back: 7,
                ms: 600_000,
                usd: 4.0,
            },
            share: 0.8,
            ..Point::default()
        };
        assert_eq!(p.saving(), "约少叫你 6 次");
        p.saves = "time".into();
        assert_eq!(p.saving(), "约省 8 分钟，$3.20");
        p.now.usd = 0.0;
        assert_eq!(p.saving(), "约省 8 分钟");
        // Rounded as in the evidence: 49 minutes there were 48 here.
        (p.now.ms, p.share) = (2_935_000, 1.0);
        assert_eq!(p.saving(), "约省 49 分钟");
        (p.now.ms, p.share) = (600_000, 0.8);
        p.now.usd = 4.0;
        p.saves = "tokens".into();
        assert_eq!(p.saving(), "约省 $3.20");
    }

    #[test]
    fn what_only_quoll_itself_could_change_is_not_a_task() {
        let point = |change: &str| Point {
            change: change.into(),
            ..Point::default()
        };
        assert!(point("在 AGENTS.md 写清楚：自己启动的程序直接关。").doable());
        assert!(!point("Quoll 自己：验收时允许开浏览器。").doable());
        assert!(!point("Quoll itself: let the check open a browser.").doable());
    }
}
