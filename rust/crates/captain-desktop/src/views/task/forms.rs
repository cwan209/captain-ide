//! The menu's forms (rerun with a model, add a child, edit a task) turned into daemon calls. The TUI
//! asks one field at a time in its prompt line; the desktop edits title, brief, acceptance, model and
//! effort in one form and writes only what changed, in one `task.update`.

use serde_json::{Map, Value, json};

use super::menu::calls::{Call, start_params};
use super::menu::{led, live_run, open_below};
use crate::store::model::{Data, Node};
use crate::{t, tf};

/// Short names: Claude's, and the other programs with their own default model. A full model id typed
/// by hand is kept as is.
pub const MODELS: [&str; 5] = ["haiku", "sonnet", "opus", "codex", "gemini"];
/// What `claude --effort` takes.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The rerun form starts on the model that ran last, else the task's own.
#[must_use]
pub fn rerun_default(d: &Data, n: &Node) -> String {
    n.current_run_id
        .as_ref()
        .and_then(|r| d.runs.get(r))
        .map(|r| r.model.clone())
        .or_else(|| n.model.clone())
        .unwrap_or_default()
}

/// The form's heading: what the rerun will do to the work in hand.
#[must_use]
pub fn rerun_title(d: &Data, n: &Node) -> &'static str {
    if matches!(n.intent.as_str(), "done" | "cancelled") {
        t!(
            "重新打开，用这个模型重跑",
            "Reopen and rerun with this model"
        )
    } else if live_run(d, n).is_some() {
        t!(
            "停掉现在的运行，用这个模型重跑",
            "Stop the current run and rerun with this model"
        )
    } else {
        t!("用这个模型重跑", "Rerun with this model")
    }
}

/// Rerun `n` on `model`, in order. A finished task is reopened first (#265: a worker on a done task
/// idled forever) with the model on the task, so the scheduler, which may start it first, uses it
/// too; then `run.start` finding a worker already running is fine.
#[must_use]
pub fn rerun(d: &Data, n: &Node, model: &str) -> Vec<Call> {
    let model = model.trim();
    if model.is_empty() {
        return Vec::new();
    }
    let tree = led(d, n);
    let mut params = start_params(d, n);
    params["model"] = json!(model);
    let start = Call::new(
        "run.start",
        params,
        tf!("用 {model} 重跑：好了", "Rerunning with {model}"),
    );
    let ended = matches!(n.intent.as_str(), "done" | "cancelled");
    if ended || (tree && n.intent == "blocked") {
        let ok = tf!(
            "已重新打开，用 {model} 重跑：好了",
            "Reopened; rerunning with {model}"
        );
        let reopen = Call::new(
            "task.update",
            json!({"id": n.id, "expectVersion": n.version,
                "patch": {"intent": "todo", "model": model}}),
            "",
        );
        // The scheduler gives a reopened tree with work left its leader; asked for here too, it
        // could get two.
        if tree && open_below(d, n) {
            return vec![Call { ok, ..reopen }];
        }
        return vec![
            reopen,
            Call {
                tolerate: Some("already has a worker running"),
                ok,
                ..start
            },
        ];
    }
    match live_run(d, n) {
        Some(r) => vec![
            Call::new("run.stop", json!({"id": r.id}), "").confirmed(),
            start,
        ],
        None => vec![start],
    }
}

/// A new child under `parent`; None for an empty title.
#[must_use]
pub fn child(parent: &Node, title: &str) -> Option<Call> {
    let title = title.trim();
    (!title.is_empty()).then(|| {
        Call::new(
            "task.create",
            json!({"title": title, "parentId": parent.id}),
            match parent.intent.as_str() {
                "blocked" => tf!(
                    "已加子任务「{title}」，「{}」继续后才会开始",
                    "Added subtask “{title}”; it starts once “{}” is resumed",
                    parent.title
                ),
                "cancelled" => tf!(
                    "已加子任务「{title}」，重新打开「{}」后才会开始",
                    "Added subtask “{title}”; it starts once “{}” is reopened",
                    parent.title
                ),
                // Open work reopens what is above it, and an agent starts on it.
                "done" => tf!(
                    "已加子任务「{title}」，「{}」因此重新打开，做完会再验收",
                    "Added subtask “{title}”; “{}” is open again and is verified once more when it's done",
                    parent.title
                ),
                _ => tf!("已加子任务「{title}」", "Added subtask “{title}”"),
            },
        )
    })
}

/// The edit form's fields. Empty model or effort = the default (config or the parent's).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub title: String,
    pub brief: String,
    pub acceptance: String,
    pub model: String,
    pub effort: String,
}

impl Edit {
    /// The form as it opens on `n`.
    #[must_use]
    pub fn of(n: &Node) -> Self {
        Self {
            title: n.title.clone(),
            brief: n.brief.clone(),
            acceptance: n.acceptance.clone(),
            model: n.model.clone().unwrap_or_default(),
            effort: n.effort.clone().unwrap_or_default(),
        }
    }

    /// Everything in it as one text, to see whether it is still the same.
    #[must_use]
    pub fn all(&self) -> String {
        [
            &self.title,
            &self.brief,
            &self.acceptance,
            &self.model,
            &self.effort,
        ]
        .map(String::as_str)
        .join("\0")
    }
}

/// Why the form can't be saved, if it can't.
#[must_use]
pub fn edit_problem(e: &Edit) -> Option<&'static str> {
    if e.title.trim().is_empty() {
        return Some(t!("标题不能空", "The title can't be empty"));
    }
    if e.title.trim().chars().count() > 200 {
        return Some(t!(
            "标题最多 200 个字",
            "The title is at most 200 characters"
        ));
    }
    let effort = e.effort.trim();
    if !effort.is_empty() && !EFFORTS.contains(&effort) {
        return Some(t!(
            "思考力度只能是 low / medium / high / xhigh / max，或留空用默认",
            "effort must be low / medium / high / xhigh / max, or empty for the default"
        ));
    }
    None
}

/// One `task.update` with the fields that changed since the form opened on version `opened`
/// (the daemon refuses it if someone else wrote the task since). None when nothing changed or the
/// form has a problem. `running`: an agent is at the task; it keeps the model it started with, so
/// a new one says when it counts.
#[must_use]
pub fn save(n: &Node, opened: u64, e: &Edit, running: bool) -> Option<Call> {
    if edit_problem(e).is_some() {
        return None;
    }
    let was = Edit::of(n);
    let mut patch = Map::new();
    let text = |s: &str| s.replace("\r\n", "\n").trim().to_owned();
    let optional = |s: &str| {
        let s = s.trim();
        if s.is_empty() {
            Value::Null
        } else {
            Value::String(s.to_owned())
        }
    };
    if e.title.trim() != was.title.trim() {
        patch.insert("title".into(), Value::String(e.title.trim().to_owned()));
    }
    if text(&e.brief) != text(&was.brief) {
        patch.insert("brief".into(), Value::String(text(&e.brief)));
    }
    if text(&e.acceptance) != text(&was.acceptance) {
        patch.insert("acceptance".into(), Value::String(text(&e.acceptance)));
    }
    if e.model.trim() != was.model.trim() {
        patch.insert("model".into(), optional(&e.model));
    }
    if e.effort.trim() != was.effort.trim() {
        patch.insert("effort".into(), optional(&e.effort));
    }
    let later = running && (patch.contains_key("model") || patch.contains_key("effort"));
    let title = e.title.trim();
    let ok = if later {
        tf!(
            "已保存「{title}」。正在跑的 agent 还用原来的模型和思考力度，重跑才换",
            "Saved “{title}”. The agent at work keeps its model and effort; a rerun uses the new ones"
        )
    } else {
        tf!("已保存「{title}」", "Saved “{title}”")
    };
    (!patch.is_empty()).then(|| {
        Call::new(
            "task.update",
            json!({"id": n.id, "expectVersion": opened, "patch": patch}),
            ok,
        )
    })
}

#[cfg(test)]
mod tests;
