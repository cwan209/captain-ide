//! The plan's text on the page: PLAN.md in pieces (`pieces.rs`), each a Markdown view in a list
//! that lays out only what is on screen. Everything here speaks in offsets of the file; how a
//! piece reads on the page (`labels.rs`) stays inside.

use std::ops::Range;

use gpui_kit::base::text::TextView;
use gpui_kit::component::text::{CaretAffinity, RangeHighlight, TextViewState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, FocusHandle, Hsla, ListAlignment, ListOffset, ListState, Pixels,
    Point, px,
};

use super::anchor::spans;
use super::data::{Field, PlanData};
use super::labels::{Shown, plan_heading, shown_plain};
use super::page::PlanPage;
use super::parts::{Cell, What, diff_lines, pieces};
use crate::ui::tone::Tone;

/// Laid out beyond the window's edges, so a scroll step finds the next lines ready.
const AHEAD: f32 = 400.;

#[derive(Debug)]
struct Piece {
    what: What,
    range: Range<usize>,
    shown: Shown,
    view: Entity<TextViewState>,
}

/// One row of the page's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Row {
    /// "This task ran straight away", over a page with no plan.
    NoPlan,
    /// The button that opens the task's own brief.
    Brief,
    Piece(usize),
    /// The top of a plan in parts: what it is for.
    Goal,
    /// How it works today and after, and the way there.
    Opening,
    Decisions,
    Decision(usize),
    Risks,
    Risk(usize),
    Notes,
    /// PLAN.md as it is in the file.
    Source,
    /// The heading of the tasks and the picture of what waits for what.
    TasksHead,
    Tasks,
}

/// The text and the list it scrolls in.
#[derive(Debug)]
pub struct Document {
    pieces: Vec<Piece>,
    pub(super) rows: Vec<Row>,
    pub(super) list: ListState,
    /// Keeps the task table alive off screen while the person types in it.
    pub(super) in_table: FocusHandle,
}

impl Document {
    pub(super) fn new(cx: &mut Context<PlanPage>) -> Self {
        Self {
            pieces: Vec::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(AHEAD)),
            in_table: cx.focus_handle(),
        }
    }

    /// Takes the file's text, less what is folded. A piece that reads the same keeps its view, and
    /// so its selection and its height.
    pub(super) fn set(
        &mut self,
        d: &PlanData,
        folded: Option<&Range<usize>>,
        no_plan: bool,
        cx: &mut Context<PlanPage>,
    ) {
        let md = d.doc.as_ref().map_or("", |d| d.markdown.as_str());
        // Titles, briefs and acceptance are plain words; only the plan's prose is Markdown.
        let mut plain: Vec<Range<usize>> = d
            .doc
            .as_ref()
            .map(|doc| spans(d, doc))
            .unwrap_or_default()
            .into_iter()
            .filter(|s| matches!(s.field, Field::Title | Field::Brief | Field::Acceptance))
            .map(|s| s.range)
            .collect();
        plain.sort_by_key(|r| r.start);
        let mut old = std::mem::take(&mut self.pieces);
        for (what, range) in pieces(d, folded) {
            let within: Vec<Range<usize>> = plain
                .iter()
                .filter(|p| p.start < range.end && p.end > range.start)
                .map(|p| p.start.max(range.start) - range.start..p.end.min(range.end) - range.start)
                .collect();
            let shown = shown_plain(md.get(range.clone()).unwrap_or_default(), &within);
            // No plan to show: the note above says so, "no plan prose yet" said it was missing.
            if no_plan && shown.text.starts_with(plan_heading()) {
                break;
            }
            let view = match old.iter().position(|p| p.shown.text == shown.text) {
                Some(i) => old.swap_remove(i).view,
                None => cx.new(|cx| TextViewState::markdown(&shown.text, cx).hit_testable(true)),
            };
            self.pieces.push(Piece {
                what,
                range,
                shown,
                view,
            });
        }
    }

    /// The rows the list draws. Only what changed is laid out again, so the page stays where the
    /// person scrolled it.
    pub(super) fn set_rows(&mut self, rows: Vec<Row>, changed: &[usize]) {
        let start = self
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(a, b)| a == b)
            .count();
        let end = self.rows[start..]
            .iter()
            .rev()
            .zip(rows[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let new = start..rows.len() - end;
        if self.rows.len() - end > start || !new.is_empty() {
            let focus: Vec<Option<FocusHandle>> = rows[new]
                .iter()
                .map(|r| (*r == Row::Tasks).then(|| self.in_table.clone()))
                .collect();
            // The list holds on to the row at its top: rows that came in above it, or into a list
            // drawn while empty, left the page at its end (Mac mini 12/23).
            let top = self.list.logical_scroll_top();
            let at_top = top.item_ix == 0 && top.offset_in_item <= px(0.);
            self.list
                .splice_focusable(start..self.rows.len() - end, focus);
            if at_top {
                self.list.scroll_to(ListOffset::default());
            }
        }
        self.rows = rows;
        for i in changed {
            if let Some(row) = self.row_of(*i) {
                self.list.remeasure_items(row..row + 1);
            }
        }
    }

    pub(super) fn count(&self) -> usize {
        self.pieces.len()
    }

    /// The piece that is `what`, if the plan has it.
    pub(super) fn find(&self, what: What) -> Option<usize> {
        self.pieces.iter().position(|p| p.what == what)
    }

    /// Where piece `i` is in the file.
    pub(super) fn range_at(&self, i: usize) -> Option<Range<usize>> {
        Some(self.pieces.get(i)?.range.clone())
    }

    /// Where it is in the file.
    pub(super) fn range_of(&self, what: What) -> Option<Range<usize>> {
        Some(self.pieces.get(self.find(what)?)?.range.clone())
    }

    pub(super) fn all(&self, what: What) -> impl Iterator<Item = usize> {
        let mine = move |(i, p): (usize, &Piece)| (p.what == what).then_some(i);
        self.pieces.iter().enumerate().filter_map(mine)
    }

    /// The row that shows the file's offset.
    pub(super) fn row_at(&self, at: usize) -> Option<usize> {
        self.row_of(self.holding(at)?)
    }

    /// What the file's offset is a part of.
    pub(super) fn what_at(&self, at: usize) -> Option<What> {
        Some(self.pieces.get(self.holding(at)?)?.what)
    }

    /// Whether the file's offset is in the person's own brief.
    pub(super) fn in_brief(&self, at: usize) -> bool {
        self.what_at(at) == Some(What::Brief)
    }

    /// The row that shows piece `i`.
    fn row_of(&self, i: usize) -> Option<usize> {
        let what = self.pieces.get(i)?.what;
        let holds = |r: &Row| match what {
            What::Text | What::Notes | What::Brief => *r == Row::Piece(i),
            What::Title | What::Goal | What::Background | What::Facts | What::Problem => {
                *r == Row::Goal
            }
            What::Today
            | What::TodayDrawing
            | What::After
            | What::AfterDrawing
            | What::Approach
            | What::LeftOut(_) => *r == Row::Opening,
            What::Question(n) | What::About(n) | What::Why(n) | What::Side(n, ..) => {
                *r == Row::Decision(n)
            }
            What::Risk(n) | What::Consequence(n) | What::Guard(n) => *r == Row::Risk(n),
        };
        self.rows.iter().position(holds)
    }

    /// What each piece reads as, to tell which changed.
    pub(super) fn texts(&self) -> Vec<String> {
        self.pieces.iter().map(|p| p.shown.text.clone()).collect()
    }

    pub(super) fn view(&self, i: usize) -> Option<TextView> {
        self.pieces.get(i).map(|p| TextView::new(&p.view))
    }

    fn holding(&self, at: usize) -> Option<usize> {
        let i = self.pieces.partition_point(|p| p.range.end < at);
        self.pieces
            .get(i)
            .is_some_and(|p| p.range.start <= at)
            .then_some(i)
    }

    /// The words selected, in the file. A selection over several pieces is one stretch of it.
    #[must_use]
    pub fn selected(&self, cx: &App) -> Option<Range<usize>> {
        self.pieces
            .iter()
            .filter_map(|p| {
                let r = p.view.read(cx).selected_source_range()?;
                let r = p.shown.range_to_source(&r);
                (!r.is_empty()).then(|| p.range.start + r.start..p.range.start + r.end)
            })
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
    }

    /// The file's offset under a point of the window.
    #[must_use]
    pub fn source_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        self.pieces.iter().enumerate().find_map(|(i, p)| {
            // On a section that is not shown, a piece still says where it was last painted.
            self.row_of(i)?;
            let view = p.view.read(cx);
            // Any point has a nearest word in every piece; only the piece under it counts.
            let hit = view
                .bounds()
                .contains(&at)
                .then(|| view.source_offset_for_point(at))??;
            Some(p.range.start + p.shown.to_source(hit.offset()))
        })
    }

    /// Where the file's offset was last painted; `None` off screen.
    #[must_use]
    pub fn bounds_at(&self, at: usize, side: CaretAffinity, cx: &App) -> Option<Bounds<Pixels>> {
        // Between two pieces the offset is the end of one and the start of the next.
        let last = self.holding(at)?;
        self.row_of(last)?;
        let next = self.pieces.get(last + 1).filter(|p| p.range.start == at);
        let p = match side {
            CaretAffinity::Downstream => next.unwrap_or(&self.pieces[last]),
            CaretAffinity::Upstream => &self.pieces[last],
        };
        let shown = p.shown.to_shown(at - p.range.start);
        p.view.read(cx).bounds_for_source_offset(shown, side)
    }

    /// Everything the page shows, for tests and driver scripts.
    #[must_use]
    pub fn rendered(&self, cx: &App) -> String {
        self.pieces
            .iter()
            .map(|p| p.view.read(cx).rendered_text().as_str().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Scrolls to the words at `range`. The piece comes first: only a row on screen can scroll the
    /// list to one of its lines.
    pub(super) fn reveal(&self, range: &Range<usize>, cx: &mut App) {
        let Some(i) = self.holding(range.start) else {
            return;
        };
        let p = &self.pieces[i];
        let seen = self
            .bounds_at(range.start, CaretAffinity::Downstream, cx)
            .is_some_and(|b| {
                let window = self.list.viewport_bounds();
                b.top() >= window.top() && b.bottom() <= window.bottom()
            });
        if seen {
            return;
        }
        if let Some(row) = self.row_of(i) {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
        let end = range.end.min(p.range.end) - p.range.start;
        let shown = p.shown.range_to_shown(&(range.start - p.range.start..end));
        p.view.update(cx, |v, cx| {
            if let Some(r) = v.rendered_text().range_for_source(shown) {
                // Best effort: the piece is on screen either way.
                let _ = v.reveal_range(r, cx);
            }
        });
    }

    /// Scrolls to the tasks, unless some of them show.
    pub(super) fn reveal_tasks(&self) {
        let window = self.list.viewport_bounds();
        let seen = |what: &Row| {
            self.rows
                .iter()
                .position(|r| r == what)
                .and_then(|row| self.list.bounds_for_item(row))
                .is_some_and(|b| b.top() < window.bottom() && b.bottom() > window.top())
        };
        if !seen(&Row::TasksHead) && !seen(&Row::Tasks) {
            self.go_to(&Row::TasksHead, px(0.));
        }
    }

    /// Scrolls to near `down` from the top of the task table.
    pub(super) fn go_to_task(&self, down: Pixels) {
        // Some of what stands above stays in view, to show that the page moved.
        self.go_to(&Row::Tasks, (down - px(48.)).max(px(0.)));
    }

    pub(super) fn go_to(&self, what: &Row, offset_in_item: Pixels) {
        if let Some(item_ix) = self.rows.iter().position(|r| r == what) {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item,
            });
        }
    }

    /// Paints `marks` (file offsets); `false` while a piece still parses and it must be done again.
    pub(super) fn highlight(&self, marks: &[(Range<usize>, Hsla)], cx: &mut App) -> bool {
        let mut done = true;
        for p in &self.pieces {
            let mut mine: Vec<(Range<usize>, Hsla)> = marks
                .iter()
                .filter(|(r, _)| r.start < p.range.end && r.end > p.range.start)
                .map(|(r, c)| {
                    let r = r.start.max(p.range.start) - p.range.start
                        ..r.end.min(p.range.end) - p.range.start;
                    (p.shown.range_to_shown(&r), *c)
                })
                .collect();
            if matches!(p.what, What::Side(_, _, Cell::Code)) {
                let diff = diff_lines(&p.shown.text).into_iter().map(|(r, added)| {
                    let tone = if added {
                        Tone::DiffAdd
                    } else {
                        Tone::DiffDelete
                    };
                    (r, tone.hsla(cx))
                });
                // Marks may not overlap: a line with a comment shows the comment's.
                let free: Vec<_> = diff
                    .filter(|(r, _)| !mine.iter().any(|(m, _)| m.start < r.end && m.end > r.start))
                    .collect();
                mine.extend(free);
            }
            done &= p.view.update(cx, |v, cx| {
                if v.is_parsing() {
                    return false;
                }
                if mine.is_empty() {
                    v.clear_range_highlights(cx);
                    return true;
                }
                let text = v.rendered_text();
                let marks = mine
                    .into_iter()
                    .filter_map(|(r, c)| Some(RangeHighlight::new(text.range_for_source(r)?, c)))
                    .collect::<Vec<_>>();
                v.set_range_highlights(marks, cx).is_ok()
            });
        }
        done
    }

    /// How wide the text's area was when last drawn; 0 before that.
    pub(super) fn width(&self) -> Pixels {
        self.list.viewport_bounds().size.width
    }

    /// The top left corner of the text's area.
    pub(super) fn origin(&self) -> Point<Pixels> {
        self.list.viewport_bounds().origin
    }
}
