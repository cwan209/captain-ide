//! The quiet marks at the places of a plan that changed (`marks.rs`): "new" or "changed" above them,
//! and a click shows the words that stood there before.

use std::collections::HashSet;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, TestSupportExt as _, div};

use super::changed::{Change, Read};
use super::document::Row;
use super::marks::{Place, Spot, blocks, spots};
use super::page::PlanPage;
use super::sections::decided_for;
use crate::t;
use crate::ui::tone::Tone;

#[derive(Debug, Clone, Default)]
pub(super) struct Marks {
    spots: Vec<Spot>,
    /// Those whose old words show.
    open: HashSet<Place>,
}

impl Marks {
    pub(super) fn at(&self, place: &Place) -> Option<(&Spot, bool)> {
        let spot = self.spots.iter().find(|s| s.place == *place)?;
        Some((spot, self.open.contains(place)))
    }

    #[cfg(test)]
    pub(super) fn spots(&self) -> &[Spot] {
        &self.spots
    }

    pub(super) fn toggle(&mut self, place: &Place) {
        if !self.open.remove(place) {
            self.open.insert(place.clone());
        }
    }
}

pub(super) trait Clickable:
    StatefulInteractiveElement + FluentBuilder + IntoElement
{
}
impl<E: StatefulInteractiveElement + FluentBuilder + IntoElement> Clickable for E {}

/// The word above what changed. It takes a click when there are old words to show.
pub(super) fn tag(id: SharedString, spot: &Spot, open: bool, cx: &App) -> impl Clickable + use<> {
    let muted = Tone::Muted.hsla(cx);
    let words = match (spot.new, spot.was.is_empty(), open) {
        (true, ..) => t!("新加的", "New"),
        (_, true, _) => t!("改过", "Changed"),
        (_, _, false) => t!("改过 · 看原来的", "Changed · show what it was"),
        (_, _, true) => t!("改过 · 收起原来的", "Changed · hide what it was"),
    };
    div()
        .id(id)
        .test_support()
        .aria_label(words)
        .flex_none()
        .px_1p5()
        .rounded_sm()
        .bg(Tone::Selected.hsla(cx))
        .text_xs()
        .text_color(muted)
        // One that opens something looks like the buttons in the row, not like a label.
        .when(!spot.was.is_empty(), |d| {
            d.cursor_pointer()
                .border_1()
                .border_color(Tone::Text.hsla(cx).opacity(0.3))
                .text_color(Tone::Text.hsla(cx))
        })
        .child(words)
}

/// What stood there before.
pub(super) fn old_words(id: &str, spot: &Spot, cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .id(SharedString::from(format!("{id}-was")))
        .test_support()
        .aria_label(SharedString::from(spot.was.join("\n")))
        .w_full()
        .pl_3()
        .border_l_2()
        .border_color(Tone::Border.hsla(cx))
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .children(spot.was.iter().map(|l| div().child(l.clone())))
}

impl PlanPage {
    /// Marks what changed. The marks stay when the person goes on to write a comment, until the
    /// next changes come.
    pub(super) fn mark_changes(
        &mut self,
        before: Option<&Read>,
        changes: &[Change],
        cx: &mut Context<Self>,
    ) {
        let spots = match before {
            _ if self.data.review().is_none() => Vec::new(),
            Some(read) if !changes.is_empty() => spots(&read.blocks, &blocks(&self.data), changes),
            _ => return,
        };
        if spots == self.marks.spots {
            return;
        }
        self.marks = Marks {
            spots,
            open: HashSet::new(),
        };
        let marks = self.marks.clone();
        self.table.update(cx, |t, cx| {
            t.marks = marks;
            cx.notify();
        });
        self.marks_moved(cx);
    }

    /// The rows with a mark have another height.
    fn marks_moved(&mut self, cx: &mut Context<Self>) {
        self.doc.list.remeasure_items(0..self.doc.rows.len());
        cx.notify();
    }

    fn place_of(&self, row: &Row) -> Option<Place> {
        Some(match row {
            Row::Goal => Place::Goal,
            Row::Opening => Place::Opening,
            Row::Decision(i) => Place::Decision(*i),
            Row::Risk(i) => Place::Risk(*i),
            Row::Piece(i) => {
                let words = self.shown.get(self.doc.range_at(*i)?)?;
                Place::Text(words.trim().to_owned())
            }
            _ => return None,
        })
    }

    /// The mark of a row, and its old words when they are open.
    pub(super) fn row_mark(
        &self,
        at: usize,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.marks.spots.is_empty() {
            return None;
        }
        let place = self.place_of(row)?;
        let (spot, open) = self.marks.at(&place)?;
        let name = match row {
            Row::Goal => "goal".to_owned(),
            Row::Opening => "opening".to_owned(),
            Row::Decision(i) => format!("decision-{i}"),
            Row::Risk(i) => format!("risk-{i}"),
            _ => format!("text-{at}"),
        };
        let has_old = !spot.was.is_empty();
        let id = format!("plan-mark-{name}");
        let tag = tag(id.clone().into(), spot, open, cx);
        let tag = tag.when(has_old, |d| {
            d.on_click(cx.listener(move |p, _, _, cx| {
                p.marks.toggle(&place);
                p.marks_moved(cx);
            }))
        });
        Some(
            v_flex()
                .w_full()
                .items_start()
                .gap_1()
                .pb_1()
                .child(tag)
                .children(open.then(|| old_words(&id, spot, cx)))
                .into_any_element(),
        )
    }

    /// How many places changed in a task, or outside of them all for the root.
    pub(super) fn marks_on(&self, task: &str) -> usize {
        let of = |place: &Place| match place {
            Place::Task(id) => id.clone(),
            Place::Decision(i) => self
                .parts()
                .and_then(|p| decided_for(&self.data, p, *i))
                .unwrap_or_else(|| self.data.root_id.clone()),
            _ => self.data.root_id.clone(),
        };
        let spots = self.marks.spots.iter();
        spots.filter(|s| of(&s.place) == *task).count()
    }
}
