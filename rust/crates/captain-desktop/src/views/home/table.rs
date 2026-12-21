//! The main-task table on Home: one row per main task with its progress, status, spend and when
//! anything in its tree last moved. Double-clicking a row opens the task page.

use crate::store::model::{Data, Node, ago, unix_seconds, usd};
use crate::tf;
use crate::views::status::Status;

#[derive(Debug, Clone, PartialEq)]
pub struct TaskRow {
    pub id: String,
    pub title: String,
    pub state: Status,
    /// `进行中 · 2 个在跑 · 1 个失败`.
    pub status: String,
    /// Finished subtasks of all, for the progress bar; `None` for a task without subtasks.
    pub progress: Option<(u32, u32)>,
    /// `$1.25`, `~$0.042`; empty when nothing was spent.
    pub cost: String,
    /// `3 分钟前`; empty when the daemon gave no time.
    pub activity: String,
    /// For sorting by activity: seconds since 1970 of the newest change.
    pub activity_at: Option<i64>,
}

/// One row per main task, in the daemon's order; archived ones are not on Home.
#[must_use]
pub fn rows(d: &Data, now_s: i64) -> Vec<TaskRow> {
    d.top_level().map(|n| row(d, n, now_s)).collect()
}

fn row(d: &Data, n: &Node, now_s: i64) -> TaskRow {
    let state = Status::of(d, n);
    let b = &n.badges;
    let mut status = vec![state.label().to_owned()];
    if b.asks_for_user > 0 && state != Status::NeedsYou {
        status.push(tf!("{} 件等你", "{} need you", b.asks_for_user));
    }
    if b.running > 0 {
        status.push(tf!("{} 个在跑", "{} running", b.running));
    }
    if b.failed > 0 {
        status.push(tf!("{} 个失败", "{} failed", b.failed));
    }
    let activity_at = latest(d, n);
    TaskRow {
        id: n.id.clone(),
        title: n.title.clone(),
        state,
        status: status.join(" · "),
        progress: (b.total > 0).then_some((b.done, b.total)),
        cost: if b.cost_usd > 0.0 {
            usd(b.cost_usd, b.cost_is_estimate)
        } else {
            String::new()
        },
        activity: activity_at.map(|t| ago(now_s - t)).unwrap_or_default(),
        activity_at,
    }
}

/// The newest change in the tree: a node's update or an agent's last signal.
fn latest(d: &Data, root: &Node) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut see = |t: Option<&str>| {
        if let Some(s) = t.and_then(unix_seconds) {
            best = Some(best.map_or(s, |b| b.max(s)));
        }
    };
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        see(n.updated_at.as_deref());
        for id in [&n.current_run_id, &n.leader_run_id].into_iter().flatten() {
            see(d.runs.get(id).and_then(|r| r.last_signal_at.as_deref()));
        }
        stack.extend(d.children(&n.id));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Badges, Run};

    #[test]
    fn a_row_sums_up_its_tree() {
        let mut main = Node {
            id: "t_1".into(),
            title: "写示例".into(),
            display_state: "running".into(),
            updated_at: Some("2026-12-20T01:00:00Z".into()),
            badges: Badges {
                done: 2,
                total: 5,
                running: 2,
                failed: 1,
                asks_for_user: 1,
                cost_usd: 1.254,
                ..Badges::default()
            },
            ..Node::default()
        };
        let child = Node {
            id: "t_2".into(),
            parent_id: Some("t_1".into()),
            current_run_id: Some("r_1".into()),
            updated_at: Some("2026-12-20T01:05:00Z".into()),
            ..Node::default()
        };
        main.child_count = 1;
        let mut d = Data {
            nodes: vec![main, child],
            ..Data::default()
        };
        d.runs.insert(
            "r_1".into(),
            Run {
                id: "r_1".into(),
                last_signal_at: Some("2026-12-20T01:10:00Z".into()),
                ..Run::default()
            },
        );
        let now = unix_seconds("2026-12-20T01:13:00Z").unwrap_or_default();
        let rows = rows(&d, now);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.status, "进行中 · 1 件等你 · 2 个在跑 · 1 个失败");
        assert_eq!((r.progress, r.cost.as_str()), (Some((2, 5)), "$1.25"));
        assert_eq!(r.activity, "3 分钟前");

        // The ask on the main task itself turns its shape red and says so once.
        d.loose_asks.push(Ask {
            task_id: Some("t_1".into()),
            ..Ask::default()
        });
        d.nodes[0].badges = Badges::default();
        d.runs.clear();
        let r = &super::rows(&d, now)[0];
        assert_eq!((r.state, r.status.as_str()), (Status::NeedsYou, "等你处理"));
        assert_eq!((r.progress, r.cost.as_str()), (None, ""));
        assert_eq!(r.activity, "8 分钟前");
    }
}
