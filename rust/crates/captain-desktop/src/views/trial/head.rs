//! What the page says first: the outcome in one line and what follows from it. Platform-free.

use super::labels::{best, model_effort, own_is_best};
use super::model::TrialView;
use crate::views::status::Status;
use crate::{t, tf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub title: String,
    pub why: String,
}

fn head(title: impl Into<String>, why: impl Into<String>) -> Head {
    Head {
        title: title.into(),
        why: why.into(),
    }
}

fn who(t: &TrialView, n: u32) -> String {
    let model = t.variants.iter().find(|v| v.variant == n).map(model_effort);
    format!("#{n} {}", model.unwrap_or_default())
}

/// `task`: the task's state now. A pick does not always finish it: when its done-when changed
/// after the eval began, the picked work is checked once more. `own_cost`: what #0 cost.
#[must_use]
pub fn of(t: &TrialView, task: Option<Status>, own_cost: Option<f64>) -> Head {
    if let Some(p) = t.picked_variant {
        let now = match task {
            None | Some(Status::Done) => {
                t!("任务现在用这一份改动。", "The task now uses this version.").into()
            }
            Some(s) => tf!(
                "任务现在用这一份改动，状态：{}。",
                "The task now uses this version. Its state: {}.",
                s.label()
            ),
        };
        let why = match t.pick_reason.as_deref().map(str::trim) {
            Some(r) if !r.is_empty() => tf!("{now}理由：{r}", "{now} Reason: {r}"),
            _ => now,
        };
        return head(tf!("★ 已选 {}", "★ Picked {}", who(t, p)), why);
    }
    if t.state == "running" {
        return head(
            tf!(
                "同一个任务，{} 份同时在做",
                "One task, {} versions in the works",
                t.variants.len()
            ),
            t!(
                "做完会自动验收，然后告诉你选哪份。",
                "Each is checked when it is done; then this page says which to pick."
            ),
        );
    }
    let best = best(t).map(|n| who(t, n));
    match (best, t.baseline.is_some()) {
        (_, true) if own_is_best(t, own_cost) => head(
            t!(
                "全过的里面，#0 原来的最便宜",
                "#0 original is the cheapest that passed"
            ),
            only_compares(),
        ),
        (Some(who), true) => head(
            tf!(
                "全过的里面，{who} 最便宜",
                "{who} is the cheapest that passed"
            ),
            only_compares(),
        ),
        (None, true) => head(
            t!("没有一份全过", "None passed everything"),
            only_compares(),
        ),
        (Some(who), false) => head(
            tf!("☆ 建议选 {who}", "☆ Suggested: {who}"),
            t!(
                "验收全过的里面，它最便宜。",
                "The cheapest of those that passed everything."
            ),
        ),
        (None, false) if t.state == "stopped" => head(
            t!("评测停了", "The eval was stopped"),
            t!(
                "没做完的不算数，已经花的钱不退。",
                "Unfinished versions do not count; what was spent is spent."
            ),
        ),
        (None, false) => head(
            t!("没有一份全过", "None passed everything"),
            t!(
                "可以换几个模型再跑一次，或者直接正常开工。",
                "Run it again with other models, or start the task the normal way."
            ),
        ),
    }
}

fn only_compares() -> &'static str {
    t!(
        "这个任务已有自己的改动，所以只能比较，不能选。想用其中一份，就新建一个任务，让它合并那份的分支。",
        "This task has its own work, so this only compares: nothing can be picked. To use a version, start a new task and have it merge that version's branch."
    )
}
