//! What is worth a system notification: a new "needs you" ask, a main task that finished or
//! failed. Decided by comparing two store snapshots, so it is platform-free and testable; the
//! poster (`app::notify`) only shows what this returns.

use std::collections::HashSet;

use crate::store::model::Data;
use crate::store::picks;
use crate::{t, tf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Same tag replaces the earlier notification (`ask-<id>`, `task-<id>`).
    pub tag: String,
    pub title: String,
    pub body: String,
    /// Where a click on it goes.
    pub task_id: Option<String>,
}

/// Notes for what changed from `before` to `after`. Nothing for the first load (the person did
/// not miss those while the app was closed: the needs-you count shows them).
#[must_use]
pub fn changes(before: &Data, after: &Data) -> Vec<Note> {
    if !before.loaded || !after.loaded {
        return Vec::new();
    }
    let mut out = Vec::new();
    // All of them: one a failed check's card told already is no news once that card is answered.
    let known: HashSet<&str> = before.all_asks().map(|a| a.id.as_str()).collect();
    for ask in after.asks().filter(|a| !known.contains(a.id.as_str())) {
        let task = ask.task_id.as_deref().and_then(|t| after.node(t));
        out.push(Note {
            tag: format!("ask-{}", ask.id),
            title: task.map_or_else(
                || t!("等你处理", "Needs you").to_owned(),
                |n| tf!("等你处理：{}", "Needs you: {}", n.title),
            ),
            body: if ask.kind == picks::KIND {
                t!("评测跑完了，等你选", "Eval done, waits for your pick").to_owned()
            } else {
                first_line(&ask.body)
            },
            task_id: ask.task_id.clone(),
        });
    }
    for n in after.top_level() {
        let was = before.node(&n.id).map(|b| b.display_state.as_str());
        let word = match n.display_state.as_str() {
            "done" => t!("完成", "Done"),
            "failed" => t!("失败", "Failed"),
            _ => continue,
        };
        if was.is_some_and(|w| w != n.display_state) {
            out.push(Note {
                tag: format!("task-{}", n.id),
                title: tf!("{word}：{}", "{word}: {}", n.title),
                body: String::new(),
                task_id: Some(n.id.clone()),
            });
        }
    }
    out
}

fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut out: String = line.chars().take(140).collect();
    if line.chars().count() > 140 {
        out.push('…');
    }
    out
}

/// The Dock badge text: the needs-you count, nothing at zero.
#[must_use]
pub fn badge(data: &Data) -> Option<String> {
    let n = data.asks().count();
    (n > 0).then(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Node};

    fn data(asks: &[&str], root_state: &str) -> Data {
        Data {
            nodes: vec![Node {
                id: "t".into(),
                title: "登录".into(),
                display_state: root_state.into(),
                ..Node::default()
            }],
            loose_asks: asks
                .iter()
                .map(|id| Ask {
                    id: (*id).into(),
                    task_id: Some("t".into()),
                    body: "\n允许运行 cargo test？\n详情".into(),
                    ..Ask::default()
                })
                .collect(),
            loaded: true,
            ..Data::default()
        }
    }

    #[test]
    fn new_asks_and_finished_main_tasks_notify_once() {
        let a = data(&["a1"], "running");
        let b = data(&["a1", "a2"], "done");
        let notes = changes(&a, &b);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].title, "等你处理：登录");
        assert_eq!(notes[0].body, "允许运行 cargo test？");
        assert_eq!(notes[0].tag, "ask-a2");
        assert_eq!(notes[1].title, "完成：登录");
        assert!(changes(&b, &b).is_empty());
        assert!(changes(&Data::default(), &b).is_empty(), "first load");
        assert_eq!(badge(&b).as_deref(), Some("2"));
        assert_eq!(badge(&data(&[], "done")), None);
    }
}
