//! What a menu entry does: the question it asks first, then the daemon calls (the TUI's
//! `choose`, `arm` and `delete_subtree`), or the form or picker it opens.

use serde_json::{Value, json};

use super::{Item, live_run, subtree, subtree_live_runs};
use crate::store::model::{Data, Node};
use crate::ui::menu::Menu as UiMenu;
use crate::{t, tf};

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
    /// The task's code in the editor (`views::task::editor::open`).
    OpenEditor,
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
        tf!(
            "「{t}」和它的 {kids} 个子任务",
            "“{t}” and its {kids} subtasks"
        )
    } else {
        tf!("「{t}」", "“{t}”")
    };
    let lives = subtree_live_runs(d, n).len();
    let stops = if lives > 0 {
        tf!("，先停掉 {lives} 个运行", ", stopping {lives} runs first")
    } else {
        String::new()
    };
    match item {
        Item::Stop => ask(
            tf!(
                "停掉「{t}」的运行？agent 会被打断。",
                "Stop the run of “{t}”? The agent will be interrupted."
            ),
            t!("停止", "Stop"),
        ),
        Item::Cancel => ask(
            tf!(
                "取消{what}？{}{}",
                "Cancel {what}? {}{}",
                if lives > 0 {
                    tf!(
                        "正在进行的 {lives} 个运行会被停掉。",
                        "{lives} running runs will be stopped. "
                    )
                } else {
                    String::new()
                },
                waiting(d, n)
            ),
            t!("取消任务", "Cancel task"),
        ),
        Item::Done if live => ask(
            tf!(
                "把「{t}」标为完成？正在进行的运行会被停掉。",
                "Mark “{t}” done? Its running run will be stopped."
            ),
            t!("标为完成", "Mark done"),
        ),
        Item::Archive => ask(
            tf!(
                "归档{what}{stops}？以后能从归档页恢复。",
                "Archive {what}{stops}? You can restore it from the Archive page."
            ),
            t!("归档", "Archive"),
        ),
        Item::ArchiveForce => ask(
            tf!(
                "归档{what}{stops}？工作区里没提交的改动会删掉，不能恢复（任务能恢复）。",
                "Archive {what}{stops}? Uncommitted changes in the worktree are deleted for good (the task can be restored)."
            ),
            t!("归档并丢弃改动", "Archive and discard changes"),
        ),
        Item::Delete => Some(Confirm {
            text: tf!(
                "彻底删除{what}{stops}？不能恢复。",
                "Delete {what}{stops} for good? This cannot be undone."
            ),
            button: t!("彻底删除", "Delete for good"),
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
        .map(|b| tf!("「{}」", "“{}”", b.title))
        .collect();
    if names.is_empty() {
        return String::new();
    }
    tf!(
        "{} 在等它：取消后不再等它，直接开始。",
        "{} wait for it: once it is cancelled they stop waiting and start.",
        names.join(t!("、", ", "))
    )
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
            t!(
                "，正在进行的运行会被停掉",
                "; its running run will be stopped"
            )
        } else {
            ""
        };
        update(
            json!({"intent": to}),
            tf!("「{t}」{ok}{stops}", "“{t}”: {ok}{stops}"),
        )
    };
    match item {
        Item::Start => Action::Calls(vec![Call::new(
            "run.start",
            json!({"taskId": n.id}),
            tf!("已启动「{t}」", "Started “{t}”"),
        )]),
        Item::Stop => live_run(d, n).map_or(Action::Nothing, |r| {
            Action::Calls(vec![
                Call::new(
                    "run.stop",
                    json!({"id": r.id}),
                    tf!("已停止「{t}」的运行", "Stopped the run of “{t}”"),
                )
                .confirmed(),
            ])
        }),
        Item::Verify => Action::Calls(vec![Call::new(
            "task.verify",
            json!({"id": n.id}),
            tf!(
                "开始验收「{t}」，结果进树和等你处理",
                "Verifying “{t}”; the result goes to the tree and Needs you"
            ),
        )]),
        Item::Rerun => Action::Form(Form::Rerun),
        Item::Child => Action::Form(Form::Child),
        Item::Edit => Action::Form(Form::Edit),
        Item::Eval => Action::OpenTrial,
        Item::Browser => Action::OpenBrowser,
        Item::Editor => Action::OpenEditor,
        Item::Move => Action::Pick(Pick::Move),
        Item::Dep => Action::Pick(Pick::Dep),
        Item::Done => intent("done", t!("标为完成", "marked done")),
        Item::Blocked => intent("blocked", t!("标为卡住", "marked blocked")),
        Item::Cancel => intent("cancelled", t!("已取消", "cancelled")),
        Item::Reopen => intent("todo", t!("重新打开", "reopened")),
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
                    tf!("已彻底删除「{t}」", "Deleted “{t}” for good"),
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
            .disabled_because(e.disabled.map(str::to_owned));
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
        tf!(
            "已归档「{}」（归档页能恢复）",
            "Archived “{}” (restore it from the Archive page)",
            n.title
        ),
    );
    Action::Calls(vec![if force { call.confirmed() } else { call }])
}

#[cfg(test)]
mod tests;
