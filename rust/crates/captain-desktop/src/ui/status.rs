//! A task's status as a shape and a meaning, the same in the sidebar, the home table, the tree and
//! the task page (DESKTOP-PLAN §4: shapes plus grey, red only for "needs you", green only for
//! done). Replaces the TUI's emoji (`icon_of`). Platform-free.

use crate::store::model::{Data, Node};
use crate::ui::tone::Tone;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// Waiting on the person (an open ask on this task).
    NeedsYou,
    /// An agent is working.
    Running,
    /// Running, but its agent sits at its prompt.
    Idle,
    /// Being verified.
    Verifying,
    Done,
    Failed,
    /// Waiting on another task.
    Blocked,
    /// Not started (todo, draft, a plan option).
    NotStarted,
    /// Cancelled or archived.
    Gone,
}

impl Shape {
    /// The glyph drawn for it (one cell wide in every font we ship).
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::NeedsYou => "●",
            Self::Running => "◐",
            Self::Idle => "◑",
            Self::Verifying => "◎",
            Self::Done => "✓",
            Self::Failed => "✕",
            Self::Blocked => "⧗",
            Self::NotStarted => "○",
            Self::Gone => "–",
        }
    }

    /// Failed is grey with its own shape: it needs the person only when an ask says so.
    #[must_use]
    pub const fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::NeedsYou,
            Self::Done => Tone::Success,
            Self::Running | Self::Idle | Self::Verifying => Tone::Text,
            Self::Failed | Self::Blocked | Self::NotStarted | Self::Gone => Tone::Muted,
        }
    }

    /// Words for screen readers and driver scripts.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "等你处理",
            Self::Running => "在跑",
            Self::Idle => "在等输入",
            Self::Verifying => "验证中",
            Self::Done => "完成",
            Self::Failed => "失败",
            Self::Blocked => "被阻塞",
            Self::NotStarted => "没开始",
            Self::Gone => "已取消",
        }
    }
}

/// The shape of `n`, by the same rules as the TUI's `icon_of`.
#[must_use]
pub fn shape_of(d: &Data, n: &Node) -> Shape {
    if d.asks().any(|a| a.task_id.as_deref() == Some(&n.id)) {
        return Shape::NeedsYou;
    }
    if n.is_option && n.archived_at.is_none() {
        return Shape::NotStarted;
    }
    // A parent's leader idles while its children work: it stays Running.
    if n.display_state == "running"
        && n.child_count == 0
        && d.run_of(n).is_some_and(|r| r.state == "idle")
    {
        return Shape::Idle;
    }
    match n.display_state.as_str() {
        "running" => Shape::Running,
        "verify" => Shape::Verifying,
        "done" => Shape::Done,
        "failed" => Shape::Failed,
        "blocked" => Shape::Blocked,
        "cancelled" | "archived" => Shape::Gone,
        _ => Shape::NotStarted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Run};

    #[test]
    fn asks_win_then_idle_agents_and_only_two_shapes_have_colour() {
        let mut d = Data {
            nodes: vec![Node {
                id: "t".into(),
                display_state: "running".into(),
                current_run_id: Some("r".into()),
                ..Node::default()
            }],
            ..Data::default()
        };
        d.runs.insert(
            "r".into(),
            Run {
                state: "idle".into(),
                ..Run::default()
            },
        );
        assert_eq!(shape_of(&d, &d.nodes[0]), Shape::Idle);
        d.nodes[0].child_count = 2;
        assert_eq!(shape_of(&d, &d.nodes[0]), Shape::Running);
        d.loose_asks.push(Ask {
            task_id: Some("t".into()),
            ..Ask::default()
        });
        assert_eq!(shape_of(&d, &d.nodes[0]), Shape::NeedsYou);
        let all = [
            Shape::NeedsYou,
            Shape::Running,
            Shape::Idle,
            Shape::Verifying,
            Shape::Done,
            Shape::Failed,
            Shape::Blocked,
            Shape::NotStarted,
            Shape::Gone,
        ];
        let coloured: Vec<_> = all.iter().filter(|s| s.tone().is_status()).collect();
        assert_eq!(coloured, [&Shape::NeedsYou, &Shape::Done]);
    }
}
