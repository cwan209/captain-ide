//! In-place plan editing: field steps, moves, dependencies, delete or archive, and the answers
//! to the calls and prompts they make.

use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

use super::super::{Cx, Effect};
use super::helpers::{delete_summary, dep_refusal, from_line, is_under, live_run, subtree};
use super::{Field, Item, Mark, MarkKind, TreeView, Written, next_in};
use crate::panel::model::{Data, Node};
use crate::panel::sidebar::error_lines;

impl TreeView {
    /// `task:model`.
    fn rerun_start(rest: &str) -> Effect {
        let (task, model) = rest.split_once(':').unwrap_or((rest, ""));
        Effect::Call {
            label: format!("用 {model} 重跑"),
            method: "run.start",
            params: json!({"taskId": task, "model": model}),
            confirmed: false,
            then: Some(format!("rerunstarted:{task}:{model}")),
        }
    }

    /// Forced: uncommitted work in the subtree's worktrees goes with them (#253).
    pub(super) fn archive_call(n: &Node, force: bool) -> Effect {
        let title = &n.title;
        Effect::Call {
            label: format!("归档「{title}」"),
            method: "task.archive",
            params: if force {
                json!({"id": n.id, "stopRuns": true, "force": true})
            } else {
                json!({"id": n.id, "stopRuns": true})
            },
            confirmed: force,
            then: Some(format!("done:已归档「{title}」（侧边栏 h 能恢复）")),
        }
    }

    /// The version to write against: the one this view just wrote, when newer than the screen.
    pub(super) fn latest(&self, n: &Node) -> Written {
        match self.written.get(&n.id) {
            Some(w) if w.version > n.version => w.clone(),
            _ => Written {
                version: n.version,
                model: n.model.clone(),
                effort: n.effort.clone(),
                size: n.size.clone(),
            },
        }
    }

    pub(super) fn cycle(&mut self, cx: &Cx<'_>, id: &str, field: Field) -> Effect {
        if self.inflight {
            self.queue.push_back((id.to_owned(), field));
            return Effect::None;
        }
        let Some(n) = cx.data.node(id) else {
            return Effect::None;
        };
        let cur = self.latest(n);
        let now = match field {
            Field::Model => cur.model.as_deref(),
            Field::Effort => cur.effort.as_deref(),
            Field::Size => cur.size.as_deref(),
        };
        let next = next_in(field.cycle(), now);
        self.inflight = true;
        Effect::Call {
            label: format!("改「{}」的{}", n.title, field.name()),
            method: "task.update",
            params: json!({"id": n.id, "expectVersion": cur.version,
                "patch": {field.key(): next}}),
            confirmed: false,
            then: Some(format!(
                "edit:「{}」{} → {}",
                n.title,
                field.name(),
                next.unwrap_or("默认")
            )),
        }
    }

    pub(super) fn update(n: &Node, version: u64, patch: &Value, ok: &str) -> Effect {
        Effect::Call {
            label: format!("改「{}」", n.title),
            method: "task.update",
            params: json!({"id": n.id, "expectVersion": version, "patch": patch}),
            confirmed: false,
            then: Some(format!("save:{ok}")),
        }
    }

    pub(super) fn intent(&self, d: &Data, n: &Node, to: &str, ok: &str) -> Effect {
        // The daemon stops a done or cancelled task's runs; say so, it surprised on the Mac mini.
        let stops = if live_run(d, n).is_some() && matches!(to, "done" | "cancelled") {
            "，正在跑的 run 会被停掉"
        } else {
            ""
        };
        Self::update(
            n,
            self.latest(n).version,
            &json!({"intent": to}),
            &format!("「{}」{ok}{stops}", n.title),
        )
    }

    /// `d` twice: a plan still being written goes for good; anything approved or ever run is
    /// archived, so its history stays.
    pub(super) fn remove(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let sub = subtree(cx.data, &n.id);
        let ran = |id: &str| {
            cx.data
                .runs
                .values()
                .any(|r| r.task_id.as_deref() == Some(id))
        };
        let delete = sub.iter().all(|x| x.phase == "draft" && !ran(&x.id));
        let key = format!("{}:{}", if delete { "delete" } else { "archive" }, n.id);
        let kids = sub.len().saturating_sub(1);
        let what = if kids > 0 {
            format!("「{}」和下面 {kids} 个子任务", n.title)
        } else {
            format!("「{}」", n.title)
        };
        if self.armed.as_deref() != Some(key.as_str()) {
            self.armed = Some(key);
            return Effect::error(vec![if delete {
                format!("再按一次 d 删掉{what}（草稿，不能恢复）")
            } else {
                format!("再按一次 d 归档{what}（已批准或跑过，侧边栏 h 能恢复）")
            }]);
        }
        self.armed = None;
        if self
            .mark
            .as_ref()
            .is_some_and(|m| sub.iter().any(|x| x.id == m.id))
        {
            self.mark = None;
        }
        if delete {
            Effect::Call {
                label: format!("删掉{what}"),
                method: "task.delete",
                params: json!({"id": n.id}),
                confirmed: true,
                then: Some(format!("done:已删掉{what}")),
            }
        } else {
            Effect::Call {
                label: format!("归档{what}"),
                method: "task.archive",
                params: json!({"id": n.id, "stopRuns": true}),
                confirmed: false,
                then: Some(format!("done:已归档{what}（侧边栏 h 能恢复）")),
            }
        }
    }

    /// `M`: mark a node, then `M` on its new parent.
    pub(super) fn mark_or_move(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let Some(mark) = self.mark.clone().filter(|m| m.kind == MarkKind::Move) else {
            self.mark = Some(Mark {
                kind: MarkKind::Move,
                id: n.id.clone(),
            });
            return Effect::info(format!(
                "📌 已标记「{}」：选新的上级再按 M，Esc 取消",
                n.title
            ));
        };
        if mark.id == n.id {
            self.mark = None;
            return Effect::info("已取消标记");
        }
        let Some(moving) = cx.data.node(&mark.id) else {
            self.mark = None;
            return Effect::None;
        };
        if is_under(cx.data, &n.id, &moving.id) {
            return Effect::error(vec![format!("不能把「{}」移到它自己下面", moving.title)]);
        }
        if moving.parent_id.as_deref() == Some(n.id.as_str()) {
            return Effect::error(vec![format!(
                "「{}」已经在「{}」下面了",
                moving.title, n.title
            )]);
        }
        self.mark = None;
        Effect::Call {
            label: "移动".into(),
            method: "task.move",
            params: json!({"id": moving.id, "expectVersion": self.latest(moving).version,
                "newParentId": n.id}),
            confirmed: false,
            then: Some(format!(
                "move:已把「{}」移到「{}」下面",
                moving.title, n.title
            )),
        }
    }

    /// `b`: mark the task that goes first, then `b` on the one that waits (again = undo).
    pub(super) fn mark_or_block(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let Some(mark) = self.mark.clone().filter(|m| m.kind == MarkKind::Dep) else {
            self.mark = Some(Mark {
                kind: MarkKind::Dep,
                id: n.id.clone(),
            });
            return Effect::info(format!(
                "📌 「{}」先做：选要等它的任务再按 b，Esc 取消",
                n.title
            ));
        };
        if mark.id == n.id {
            self.mark = None;
            return Effect::info("已取消标记");
        }
        let Some(blocker) = cx.data.node(&mark.id) else {
            self.mark = None;
            return Effect::None;
        };
        let ids = json!({"blockerId": blocker.id, "blockedId": n.id});
        if cx
            .data
            .deps
            .iter()
            .any(|x| x.blocker_id == blocker.id && x.blocked_id == n.id)
        {
            self.mark = None;
            return Effect::Call {
                label: "去掉依赖".into(),
                method: "task.removeDep",
                params: ids,
                confirmed: false,
                then: Some(format!(
                    "done:已去掉：「{}」不再等「{}」",
                    n.title, blocker.title
                )),
            };
        }
        // Like M: a refused target keeps the mark, so another target can be tried.
        Effect::Call {
            label: "加依赖".into(),
            method: "task.addDep",
            params: ids,
            confirmed: false,
            then: Some(format!(
                "dep:「{}」现在等「{}」做完",
                n.title, blocker.title
            )),
        }
    }

    /// The plan-editing keys on the selected node: `s` `o` `E` `+` `d` `M` `b` `t` and Esc (drops a
    /// mark). None when the key is not one of them. The plan tab calls this for its own tree.
    pub fn edit_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Option<Effect> {
        // A second d (or t) confirms only when nothing else was pressed in between.
        if !matches!(k.code, KeyCode::Char('d' | 't' | 'g')) {
            self.armed = None;
        }
        let n = cx.sel_node()?.clone();
        Some(match k.code {
            KeyCode::Esc if self.mark.is_some() => {
                self.mark = None;
                Effect::info("已取消标记")
            }
            KeyCode::Char('s') => self.cycle(cx, &n.id, Field::Size),
            KeyCode::Char('o') => self.cycle(cx, &n.id, Field::Model),
            KeyCode::Char('E') => self.cycle(cx, &n.id, Field::Effort),
            KeyCode::Char('+') => Effect::Prompt {
                label: format!("「{}」下加子任务", n.title),
                tag: format!("child:{}", n.id),
                initial: String::new(),
            },
            KeyCode::Char('d') => self.remove(cx, &n),
            KeyCode::Char('M') => self.mark_or_move(cx, &n),
            KeyCode::Char('b') => self.mark_or_block(cx, &n),
            KeyCode::Char('g') => self.start_key(&n),
            KeyCode::Char('?') => super::keys::help(),
            KeyCode::Char('t') if n.phase == "draft" => {
                Effect::error(vec!["草稿还没批准：按 2 到 plan 页，y 按两次批准".into()])
            }
            // A verifier is a run that costs money: a stray `t` only asks.
            KeyCode::Char('t') if self.armed.as_deref() != Some(&format!("verify:{}", n.id)) => {
                self.armed = Some(format!("verify:{}", n.id));
                Effect::info(format!(
                    "再按一次 t 让 verifier 验收「{}」（会起一个 run）",
                    n.title
                ))
            }
            KeyCode::Char('t') => {
                self.armed = None;
                Effect::call(
                    format!("验收「{}」", n.title),
                    "task.verify",
                    json!({"id": n.id}),
                )
            }
            _ => return None,
        })
    }

    /// After a field step: the queued press goes next, from what this one wrote.
    pub(super) fn after_edit(&mut self, cx: &Cx<'_>, shown: Effect) -> Effect {
        self.inflight = false;
        match self.queue.pop_front() {
            Some((id, field)) => Effect::Many(vec![shown, self.cycle(cx, &id, field)]),
            None => shown,
        }
    }

    pub(super) fn remember(&mut self, v: &Value) {
        let Some(t) = v.get("task") else {
            return;
        };
        let s = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
        if let (Some(id), Some(version)) = (s("id"), t.get("version").and_then(Value::as_u64)) {
            self.written.insert(
                id,
                Written {
                    version,
                    model: s("model"),
                    effort: s("effort"),
                    size: s("size"),
                },
            );
        }
    }

    pub(super) fn conflict(&mut self) -> Effect {
        self.written.clear();
        self.queue.clear();
        self.inflight = false;
        Effect::error(vec![
            "这个节点刚被别处改过，已刷新成最新的，再按一次".into(),
        ])
    }

    /// The answer to a call this view made. The plan tab forwards its own here too.
    pub fn answer(&mut self, tag: &str, r: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        let (kind, rest) = tag.split_once(':').unwrap_or((tag, ""));
        match (kind, r) {
            (super::super::asks::TAKEN_OVER, Ok(_)) => Effect::FocusAgent,
            (super::super::asks::TAKEN_OVER, Err(e)) => Effect::error(error_lines("接管终端", &e)),
            ("edit", Ok(v)) => {
                self.remember(&v);
                self.after_edit(cx, Effect::info(rest))
            }
            ("save" | "move", Ok(v)) => {
                self.remember(&v);
                Effect::info(rest)
            }
            ("edit" | "save" | "move", Err(e)) if e.body.code == ErrorCode::Conflict => {
                self.conflict()
            }
            ("edit", Err(e)) => self.after_edit(cx, Effect::error(vec![dep_refusal(&e, "改不了")])),
            ("save", Err(e)) => Effect::error(error_lines("保存", &e)),
            ("move", Err(e)) => Effect::error(vec![dep_refusal(&e, "移不了")]),
            ("dep", Ok(_)) => {
                self.mark = None;
                Effect::info(rest)
            }
            ("dep", Err(e)) => Effect::error(vec![dep_refusal(&e, "加不了")]),
            ("preview", Ok(v)) => {
                if self
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.armed == Some(Item::Delete))
                {
                    Effect::error(vec![
                        format!("{}，不能恢复。", delete_summary(&v)),
                        "再按 enter 确认彻底删除，Esc 取消".to_owned(),
                    ])
                } else {
                    Effect::None
                }
            }
            ("delstop", r) => {
                let left = self
                    .stopping
                    .get(rest)
                    .copied()
                    .unwrap_or(1)
                    .saturating_sub(1);
                if left > 0 {
                    self.stopping.insert(rest.to_owned(), left);
                    return Effect::None;
                }
                self.stopping.remove(rest);
                match (r, cx.data.node(rest)) {
                    (Err(e), _) => Effect::error(vec![format!("停不下 run：{}", e.body.message)]),
                    (Ok(_), Some(n)) => Self::delete_now(n),
                    (Ok(_), None) => Effect::None,
                }
            }
            ("rerun", Ok(_)) => Self::rerun_start(rest),
            ("rerunstarted", Ok(_)) => {
                let (_, model) = rest.split_once(':').unwrap_or((rest, ""));
                Effect::info(format!("用 {model} 重跑：好了"))
            }
            // A reopened task is the scheduler's to start too: it may have been first, with the
            // model the task now names.
            ("rerunstarted", Err(e)) if e.body.message.contains("already has a worker running") => {
                let (_, model) = rest.split_once(':').unwrap_or((rest, ""));
                Effect::info(format!("已重新打开，用 {model} 重跑：好了"))
            }
            ("done", Ok(_)) => Effect::info(rest),
            (_, Err(e)) => Effect::error(error_lines("操作", &e)),
            _ => Effect::None,
        }
    }

    /// A prompt this view asked for. The plan tab forwards its own here too.
    pub fn answer_prompt(&mut self, tag: &str, text: &str, cx: &Cx<'_>) -> Effect {
        let text = text.trim().to_owned();
        let mut parts = tag.splitn(3, ':');
        let (kind, a, b) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        match kind {
            "child" if !text.is_empty() => Effect::Call {
                label: format!("加子任务「{text}」"),
                method: "task.create",
                params: json!({"title": text, "parentId": a}),
                confirmed: false,
                then: Some(format!("done:已加子任务「{text}」")),
            },
            "rerun" if !text.is_empty() => {
                let Some(n) = cx.data.node(a) else {
                    return Effect::None;
                };
                // A finished task is reopened first (#265): a worker on a ✅ task idled forever,
                // since finished-task cleanup only fires on the change to done. Done again, its
                // worker is stopped as usual. The model goes on the task so the scheduler, which
                // may start the reopened task first, uses it too.
                if matches!(n.intent.as_str(), "done" | "cancelled") {
                    return Effect::Call {
                        label: format!("重新打开「{}」", n.title),
                        method: "task.update",
                        params: json!({"id": n.id, "expectVersion": self.latest(n).version,
                            "patch": {"intent": "todo", "model": text}}),
                        confirmed: false,
                        then: Some(format!("rerun:{a}:{text}")),
                    };
                }
                match live_run(cx.data, n) {
                    Some(r) => Effect::Call {
                        label: "停掉现在的 run".into(),
                        method: "run.stop",
                        params: json!({"id": r.id}),
                        confirmed: true,
                        then: Some(format!("rerun:{a}:{text}")),
                    },
                    None => Self::rerun_start(&format!("{a}:{text}")),
                }
            }
            "title" | "brief" | "acceptance" | "model" => {
                // a = the version the prompt was opened on, b = the node.
                let version = a.parse::<u64>().unwrap_or(0);
                let Some(n) = cx.data.node(b) else {
                    return Effect::None;
                };
                // Clearing the model means "use the default"; an empty title is not allowed.
                if text.is_empty() && kind != "model" {
                    return Effect::None;
                }
                let patch = match kind {
                    "model" if text.is_empty() => json!({"model": null}),
                    "brief" | "acceptance" => json!({kind: from_line(&text)}),
                    _ => json!({kind: text}),
                };
                Self::update(n, version, &patch, "已保存")
            }
            _ => Effect::None,
        }
    }
}
