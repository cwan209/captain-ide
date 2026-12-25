//! A task's state on screen: its mark ([`StatusMark`]) and the bar of its subtasks ([`steps`]).

use gpui_kit::{App, ElementId, IntoElement, Pixels, RenderOnce, Window};

use super::status::{Status, counting, done_of};
use crate::store::model::{Data, Node};
use crate::ui::progress::Segment;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;

/// How strongly a task that is being archived still shows: its grey words must stay readable.
pub const FADED: f32 = 0.65;

/// The mark of a task's state, as large as the text beside it unless told otherwise. `id` names one mark on the page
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

/// One mark for all that work goes on in and one for all whose turn has not come: the words beside
/// them say which.
fn ring(status: Status) -> Ring {
    match status {
        Status::NeedsYou => Ring::NeedsYou,
        Status::Running | Status::Verifying | Status::PlanCheck | Status::Planning => Ring::Running,
        Status::Blocked | Status::Draft | Status::Todo => Ring::Later,
        // Someone was at it and stopped.
        Status::Idle => Ring::Todo,
        Status::Failed => Ring::Failed,
        Status::Paused => Ring::Paused,
        Status::Done => Ring::Done,
        Status::Cancelled => Ring::Cancelled,
        Status::Option => Ring::Option,
        Status::Archived | Status::Archiving => Ring::Archived,
    }
}

/// One part per subtask of `id`, for `ui::progress::segments`; the task itself when it has none.
/// Cancelled subtasks and options not taken are no part of the work, so they are left out.
#[must_use]
pub fn steps(d: &Data, id: &str) -> Vec<Segment> {
    let part = |n: &Node| counting(d, n).map(|status| step(status, share(d, n)));
    let kids: Vec<Segment> = d.children(id).filter_map(part).collect();
    if kids.is_empty() {
        d.node(id).and_then(part).into_iter().collect()
    } else {
        kids
    }
}

/// The share of a task's own subtasks that is done, when it has any.
#[allow(clippy::cast_precision_loss)] // subtask counts are far below f32's exact range.
fn share(d: &Data, n: &Node) -> Option<f32> {
    done_of(d, n).map(|(done, total)| done as f32 / total as f32)
}

/// Nobody knows how far an agent has come, so a task without subtasks fills by stage: at work
/// half, being checked most, done all.
fn step(status: Status, share: Option<f32>) -> Segment {
    match status {
        Status::Done => Segment::new(Tone::Success, 1.),
        Status::NeedsYou => Segment::new(Tone::Waiting, 1.),
        Status::Failed => Segment::new(Tone::Failed, 1.),
        Status::Verifying => Segment::new(Tone::Running, 0.85),
        // A little even before the first subtask is done, so that it shows as begun.
        Status::Running => Segment::new(Tone::Running, share.map_or(0.5, |s| s.max(0.12))),
        // As far as it came, but not in the colour of work: nobody is at it.
        Status::Idle => Segment::new(Tone::Muted, share.map_or(0.5, |s| s.max(0.12))),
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
    fn what_has_a_quiet_name_has_the_dot_and_what_stopped_has_not() {
        for s in [Status::Blocked, Status::Draft, Status::Todo] {
            assert!(s.is_later() && ring(s) == Ring::Later, "{s:?}");
        }
        for s in [
            Status::Idle,
            Status::Paused,
            Status::Failed,
            Status::NeedsYou,
        ] {
            assert!(!s.is_later() && ring(s) != Ring::Later, "{s:?}");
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
        assert_eq!(step(Status::Idle, None), part(Tone::Muted, 0.5));
    }

    #[test]
    fn the_count_is_of_the_bars_parts_not_of_every_level() {
        let mut d = Data {
            nodes: vec![
                node("t", None, "running"),
                node("a", Some("t"), "done"),
                node("a1", Some("a"), "done"),
                node("b", Some("t"), "running"),
                node("c", Some("t"), "cancelled"),
            ],
            ..Data::default()
        };
        // As the daemon counts: a, a1, b and c.
        (d.nodes[0].badges.done, d.nodes[0].badges.total) = (2, 4);
        (d.nodes[1].badges.done, d.nodes[1].badges.total) = (1, 1);
        assert_eq!(done_of(&d, &d.nodes[0]), Some((1, 2)));
        assert_eq!(steps(&d, "t").len(), 2);
        assert_eq!(done_of(&d, &d.nodes[1]), Some((1, 1)));
        assert_eq!(done_of(&d, &d.nodes[3]), None);
    }
}
