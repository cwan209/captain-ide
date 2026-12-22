//! A task's state on screen: its mark ([`StatusMark`]) and the bar of its subtasks ([`steps`]).

use gpui_kit::{App, ElementId, IntoElement, Pixels, RenderOnce, Window};

use super::status::Status;
use crate::store::model::{Data, Node};
use crate::ui::progress::Segment;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;

/// The mark of a task's state, 14 px wide unless told otherwise. `id` names one mark on the page
/// (`("sidebar-mark", task)`), so that its ✓ bounces when the task becomes done.
#[derive(Debug, IntoElement)]
pub struct StatusMark(StatusRing);

impl StatusMark {
    pub fn new(id: impl Into<ElementId>, status: Status) -> Self {
        Self(StatusRing::new(id, ring(status)))
    }

    #[must_use]
    pub fn size(self, size: Pixels) -> Self {
        Self(self.0.size(size))
    }
}

impl RenderOnce for StatusMark {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.0
    }
}

fn ring(status: Status) -> Ring {
    match status {
        Status::NeedsYou => Ring::NeedsYou,
        Status::Running => Ring::Running,
        Status::Idle => Ring::Idle,
        Status::Verifying | Status::PlanCheck => Ring::Verifying,
        Status::Planning => Ring::Planning,
        Status::Failed => Ring::Failed,
        Status::Blocked => Ring::Waiting,
        Status::Paused => Ring::Stopped,
        Status::Draft => Ring::Draft,
        Status::Todo => Ring::Todo,
        Status::Done => Ring::Done,
        Status::Cancelled => Ring::Cancelled,
        Status::Option => Ring::Option,
        Status::Archived => Ring::Archived,
    }
}

/// One part per subtask of `id`, for `ui::progress::segments`; the task itself when it has none.
/// Cancelled subtasks and options not taken are no part of the work, so they are left out.
#[must_use]
pub fn steps(d: &Data, id: &str) -> Vec<Segment> {
    let part = |n: &Node| {
        let status = Status::of(d, n);
        let gone = matches!(
            status,
            Status::Cancelled | Status::Option | Status::Archived
        );
        (!gone).then(|| step(status, share(n)))
    };
    let kids: Vec<Segment> = d.children(id).filter_map(part).collect();
    if kids.is_empty() {
        d.node(id).and_then(part).into_iter().collect()
    } else {
        kids
    }
}

/// The share of a task's own subtasks that is done, when it has any.
#[allow(clippy::cast_precision_loss)] // subtask counts are far below f32's exact range.
fn share(n: &Node) -> Option<f32> {
    (n.badges.total > 0).then(|| n.badges.done as f32 / n.badges.total as f32)
}

/// Nobody knows how far an agent has come, so a task without subtasks fills by stage: at work
/// half, being checked most, done all.
fn step(status: Status, share: Option<f32>) -> Segment {
    match status {
        Status::Done => Segment::new(Tone::Success, 1.),
        Status::NeedsYou => Segment::new(Tone::NeedsYou, 1.),
        Status::Failed => Segment::new(Tone::Caution, 1.),
        Status::Verifying => Segment::new(Tone::Running, 0.85),
        // A little even before the first subtask is done, so that it shows as begun.
        Status::Running | Status::Idle => {
            Segment::new(Tone::Running, share.map_or(0.5, |s| s.max(0.12)))
        }
        Status::Planning | Status::PlanCheck => Segment::new(Tone::Running, 0.12),
        _ => Segment::new(Tone::Running, share.unwrap_or(0.)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
        Node {
            id: id.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        }
    }

    #[test]
    fn a_bar_has_one_part_per_subtask_that_counts() {
        let d = Data {
            nodes: vec![
                node("t", None, "running"),
                node("a", Some("t"), "done"),
                node("b", Some("t"), "running"),
                node("c", Some("t"), "cancelled"),
                node("d", Some("t"), "todo"),
            ],
            ..Data::default()
        };
        let part = Segment::new;
        assert_eq!(
            steps(&d, "t"),
            [
                part(Tone::Success, 1.),
                part(Tone::Running, 0.5),
                part(Tone::Running, 0.)
            ]
        );
        assert_eq!(steps(&d, "a"), [part(Tone::Success, 1.)]);
        assert!(steps(&d, "gone").is_empty());
    }
}
