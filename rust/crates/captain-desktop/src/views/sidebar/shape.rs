//! A task's status as a shape, not an emoji: red only for "needs you", green only for success
//! (DESKTOP-PLAN §4); everything else is a grey shape the eye tells apart.

use crate::store::model::{Data, Node};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Something on this task waits for the person: the red dot.
    NeedsYou,
    /// An agent works: the spinner.
    Running,
    /// A running leaf whose agent sits at its prompt.
    Idle,
    Draft,
    /// A plan option: a choice, never run.
    Option,
    Blocked,
    Verify,
    Failed,
    Done,
    Cancelled,
    Archived,
    /// Not started: the hollow circle.
    Todo,
}

/// What colour family a shape may use: the view maps it to `ui::tone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    NeedsYou,
    Success,
    Neutral,
}

impl Shape {
    #[must_use]
    pub fn of(d: &Data, n: &Node) -> Self {
        if d.asks().any(|a| a.task_id.as_deref() == Some(&n.id)) {
            return Self::NeedsYou;
        }
        if n.is_option && n.archived_at.is_none() {
            return Self::Option;
        }
        // A parent's leader idles while its children work, so only a leaf reads as idle.
        if n.display_state == "running"
            && n.child_count == 0
            && d.run_of(n).is_some_and(|r| r.state == "idle")
        {
            return Self::Idle;
        }
        match n.display_state.as_str() {
            "draft" => Self::Draft,
            "running" => Self::Running,
            "failed" => Self::Failed,
            "blocked" => Self::Blocked,
            "verify" => Self::Verify,
            "done" => Self::Done,
            "cancelled" => Self::Cancelled,
            "archived" => Self::Archived,
            _ => Self::Todo,
        }
    }

    /// A failed task is not red: red means the person has to act, and a failure that needs them
    /// raises an ask, which shows as [`Shape::NeedsYou`].
    #[must_use]
    pub const fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::NeedsYou,
            Self::Done => Tone::Success,
            _ => Tone::Neutral,
        }
    }

    /// The words beside the shape, for screen readers and the Home table.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "等你处理",
            Self::Running => "在跑",
            Self::Idle => "等输入",
            Self::Draft => "草稿",
            Self::Option => "备选",
            Self::Blocked => "阻塞",
            Self::Verify => "验收中",
            Self::Failed => "失败",
            Self::Done => "完成",
            Self::Cancelled => "已取消",
            Self::Archived => "已归档",
            Self::Todo => "没开始",
        }
    }
}
