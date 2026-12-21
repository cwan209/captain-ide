//! What a menu entry does: the question it asks first, then the daemon calls (the TUI's
//! `choose`, `arm` and `delete_subtree`), or the form or picker it opens.

use serde_json::{Value, json};

use super::{Item, live_run, subtree, subtree_live_runs};
use crate::store::model::{Data, Node};
use crate::ui::menu::Menu as UiMenu;

/// One daemon call. `ok` is the notice on success.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub params: Value,
    /// The daemon wants `confirmed` for calls that stop work or lose it.
    pub confirmed: bool,
    pub dry_run: bool,
    pub ok: String,
    /// An error whose message contains this counts as success (a reopened task's worker may
    /// already have been started by the scheduler).
    pub tolerate: Option<&'static str>,
}

impl Call {
    pub(crate) fn new(method: &'static str, params: Value, ok: impl Into<String>) -> Self {
        Self {
            method,
            params,
            confirmed: false,
            dry_run: false,
            ok: ok.into(),
            tolerate: None,
        }
    }

    pub(crate) const fn confirmed(mut self) -> Self {
        self.confirmed = true;
        self
    }
}

/// What a first click on an entry that stops or throws away work asks before doing it.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    pub text: String,
    pub button: &'static str,
    /// A dry run whose answer the dialog shows (what a delete would take: branches, PRs).
    pub preview: Option<Call>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Rerun,
    Child,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// The new parent.
    Move,
    /// The task that must finish first.
    Dep,
}

/// What choosing an entry does once confirmed.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// In order; stop at the first failure.
    Calls(Vec<Call>),
    Form(Form),
    Pick(Pick),
    /// The trial tab's preset chooser on this task (E's tab).
    OpenTrial,
    /// The task tree's Chrome (`views::settings::browser::open`).
    OpenBrowser,
    Nothing,
}

/// The question to ask before `item` runs, or None to run it straight away.
#[must_use]
pub fn confirm(d: &Data, n: &Node, item: Item) -> Option<Confirm> {
    let t = &n.title;
    let live = live_run(d, n).is_some();
    let ask = |text: String, button| {
        Some(Confirm {
            text,
            button,
            preview: None,
        })
    };
    // Name what goes (#604): the task, and how many subtasks go with it.
    let kids = subtree(d, &n.id).len().saturating_sub(1);
    let what = if kids > 0 {
        format!("「{t}」和它的 {kids} 个子任务")
    } else {
        format!("「{t}」")
    };
    let lives = subtree_live_runs(d, n).len();
    let stops = if lives > 0 {
        format!("，先停掉 {lives} 个运行")
    } else {
        String::new()
    };
    match item {
        Item::Stop => ask(format!("停掉「{t}」的运行？agent 会被打断。"), "停止"),
        Item::Cancel => ask(
            format!(
                "取消{what}？{}{}",
                if lives > 0 {
                    format!("正在进行的 {lives} 个运行会被停掉。")
                } else {
                    String::new()
                },
                waiting(d, n)
            ),
            "取消任务",
        ),
        Item::Done if live => ask(
            format!("把「{t}」标为完成？正在进行的运行会被停掉。"),
            "标为完成",
        ),
        Item::Archive => ask(format!("归档{what}{stops}？以后能从归档页恢复。"), "归档"),
        Item::ArchiveForce => ask(
            format!("归档{what}{stops}？工作区里没提交的改动会删掉，不能恢复（任务能恢复）。"),
            "归档并丢弃改动",
        ),
        Item::Delete => Some(Confirm {
            text: format!("彻底删除{what}{stops}？不能恢复。"),
            button: "彻底删除",
            // With live runs the daemon refuses the dry run; the runs are stopped first anyway.
            preview: (lives == 0).then(|| Call {
                dry_run: true,
                ..Call::new("task.delete", json!({"id": n.id}), "")
            }),
        }),
        _ => None,
    }
}

/// Tasks that wait on `n` (#670): cancelling it lets them start without it, so say so.
fn waiting(d: &Data, n: &Node) -> String {
    let names: Vec<String> = d
        .deps
        .iter()
        .filter(|x| x.blocker_id == n.id)
        .filter_map(|x| d.node(&x.blocked_id))
        .filter(|b| !matches!(b.intent.as_str(), "done" | "cancelled"))
        .map(|b| format!("「{}」", b.title))
        .collect();
    if names.is_empty() {
        return String::new();
    }
    format!("{} 在等它：取消后不再等它，直接开始。", names.join("、"))
}

/// What `item` does on `n`, once confirmed.
#[must_use]
pub fn action(d: &Data, n: &Node, item: Item) -> Action {
    let t = &n.title;
    let update = |patch: Value, ok: String| {
        Action::Calls(vec![Call::new(
            "task.update",
            json!({"id": n.id, "expectVersion": n.version, "patch": patch}),
            ok,
        )])
    };
    let intent = |to: &str, ok: &str| {
        // The daemon stops a done or cancelled task's runs; say so, it surprised on the Mac mini.
        let stops = if live_run(d, n).is_some() && matches!(to, "done" | "cancelled") {
            "，正在进行的运行会被停掉"
        } else {
            ""
        };
        update(json!({"intent": to}), format!("「{t}」{ok}{stops}"))
    };
    match item {
        Item::Start => Action::Calls(vec![Call::new(
            "run.start",
            json!({"taskId": n.id}),
            format!("已启动「{t}」"),
        )]),
        Item::Stop => live_run(d, n).map_or(Action::Nothing, |r| {
            Action::Calls(vec![
                Call::new(
                    "run.stop",
                    json!({"id": r.id}),
                    format!("已停止「{t}」的运行"),
                )
                .confirmed(),
            ])
        }),
        Item::Verify => Action::Calls(vec![Call::new(
            "task.verify",
            json!({"id": n.id}),
            format!("开始验收「{t}」，结果进树和等你处理"),
        )]),
        Item::Rerun => Action::Form(Form::Rerun),
        Item::Child => Action::Form(Form::Child),
        Item::Edit => Action::Form(Form::Edit),
        Item::Eval => Action::OpenTrial,
        Item::Browser => Action::OpenBrowser,
        Item::Move => Action::Pick(Pick::Move),
        Item::Dep => Action::Pick(Pick::Dep),
        Item::Done => intent("done", "标为完成"),
        Item::Blocked => intent("blocked", "标为卡住"),
        Item::Cancel => intent("cancelled", "已取消"),
        Item::Reopen => intent("todo", "重新打开"),
        Item::Archive => archive(n, false),
        Item::ArchiveForce => archive(n, true),
        Item::Delete => {
            // The daemon refuses to delete a subtree with live runs: stop them, then delete.
            let mut calls: Vec<Call> = subtree_live_runs(d, n)
                .into_iter()
                .map(|r| Call::new("run.stop", json!({"id": r.id, "force": true}), "").confirmed())
                .collect();
            calls.push(
                Call::new(
                    "task.delete",
                    json!({"id": n.id, "force": true}),
                    format!("已彻底删除「{t}」"),
                )
                .confirmed(),
            );
            Action::Calls(calls)
        }
    }
}

/// The menu as `ui::menu` draws it: separators between groups, greyed entries, and the confirm
/// question on entries that stop or throw away work (the dialog runs before the pick).
#[must_use]
pub fn ui_menu(d: &Data, n: &Node) -> UiMenu {
    let mut m = UiMenu::new();
    let mut group = None;
    for e in super::entries(d, n) {
        if group.is_some_and(|g| g != e.item.group()) {
            m = m.separator();
        }
        group = Some(e.item.group());
        m = m
            .item(e.item.id(), e.item.label(), Some(e.item.key()))
            .disabled(e.disabled.is_some());
        if let Some(c) = confirm(d, n, e.item) {
            m = m.confirm_with(c.text, c.button);
        }
    }
    m
}

/// Forced: uncommitted work in the subtree's worktrees goes with them (#253).
fn archive(n: &Node, force: bool) -> Action {
    let params = if force {
        json!({"id": n.id, "stopRuns": true, "force": true})
    } else {
        json!({"id": n.id, "stopRuns": true})
    };
    let call = Call::new(
        "task.archive",
        params,
        format!("已归档「{}」（归档页能恢复）", n.title),
    );
    Action::Calls(vec![if force { call.confirmed() } else { call }])
}

#[cfg(test)]
mod tests;
