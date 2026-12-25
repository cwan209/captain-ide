//! Groups in the task table: a click folds the tasks of one away, so a plan of several layers can
//! be read group by group (12/24: real leaders write 4 groups with 10 tasks).

use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Pixels, SharedString, TestSupportExt as _, div, px};

use super::super::marks::Place;
use super::super::sections::{Section, holds};
use super::rows::TaskRow;
use super::view::{Target, TaskTable};
use crate::tf;
use crate::ui::parts;
use crate::ui::tone::Tone;

impl TaskTable {
    /// The groups a task is in, from the inside out.
    fn groups_of(&self, id: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut at = id;
        while let Some(r) = self.rows.iter().find(|r| r.id == at) {
            // Bad data with a cycle must not hang a render.
            if out.contains(&r.parent_id) {
                break;
            }
            out.push(r.parent_id.clone());
            at = &r.parent_id;
        }
        out
    }

    /// Whether a task is folded away. One that is being typed in stays.
    pub(super) fn hidden(&self, r: &TaskRow) -> bool {
        if let Some(only) = &self.only
            && !holds(&self.data, only, &r.id)
        {
            return true;
        }
        let edited = self.editing.as_ref().map(Target::task) == Some(r.id.as_str());
        // What is above the page's own task has no say in what the page shows.
        let on_page = |g: &&String| !self.rows.iter().any(|x| x.id == **g && self.heads(x));
        !edited
            && self
                .groups_of(&r.id)
                .iter()
                .take_while(on_page)
                .any(|g| self.folded(g))
    }

    /// Shows the tasks of one section, or all of them.
    pub(in crate::views::plan) fn show_only(
        &mut self,
        only: Option<Section>,
        cx: &mut Context<Self>,
    ) {
        if self.only != only {
            self.only = only;
            self.starts.borrow_mut().clear();
            cx.notify();
        }
    }

    /// Whether `r` is the part this table is about: its row is the head of the page.
    pub(super) fn heads(&self, r: &TaskRow) -> bool {
        matches!(&self.only, Some(Section::Part(id)) if *id == r.id)
    }

    /// Whether the page is about this one task, which has none under it: all of it shows.
    pub(super) fn alone(&self, id: &str) -> bool {
        matches!(&self.only, Some(Section::Part(p)) if p == id)
            && self.rows.iter().any(|r| r.id == id && r.leaf)
    }

    /// Shades the row of a task, unfolds the groups it is in, and says how far down the table it
    /// starts, if it was drawn there yet.
    pub(in crate::views::plan) fn point_at(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Pixels> {
        self.menu_row = Some(id.to_owned());
        cx.notify();
        for g in self.groups_of(id) {
            self.unfold(&g);
        }
        Some(*self.starts.borrow().get(id)? - self.top.get())
    }

    /// How deep a task is, counted from the task that the page is about.
    pub(super) fn level(&self, r: &TaskRow) -> usize {
        let head = self.rows.iter().find(|x| self.heads(x));
        r.depth.saturating_sub(head.map_or(0, |h| h.depth))
    }

    /// Whether the tasks of a group are away. One below the first level starts that way: with all
    /// of them open, a plan of four levels was one long list where only the numbers told the
    /// levels apart (Luke 12/25).
    pub(super) fn folded(&self, id: &str) -> bool {
        let Some(r) = self.rows.iter().find(|r| r.id == id) else {
            return false;
        };
        let chosen = self.folds.get(id).copied();
        !self.heads(r) && chosen.unwrap_or_else(|| self.level(r) > 0)
    }

    fn fold_group(&mut self, id: &str, folded: bool) {
        self.folds.insert(id.to_owned(), folded);
        self.starts.borrow_mut().clear();
    }

    /// Shows what is in a group, or will be once this task becomes one.
    pub(super) fn unfold(&mut self, id: &str) {
        if self.folded(id) {
            self.fold_group(id, false);
        }
    }

    /// The tasks under a group, at any depth.
    fn inside(&self, id: &str) -> Vec<&TaskRow> {
        self.rows
            .iter()
            .filter(|x| x.id != id && self.groups_of(&x.id).iter().any(|g| g == id))
            .collect()
    }

    /// Folds the tasks of a group away, or shows them again.
    pub(super) fn group_fold(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The part that the page is about has nothing to fold away.
        if r.leaf || self.heads(r) {
            return None;
        }
        let n = self.inside(&r.id).iter().filter(|x| x.leaf).count();
        let tid = r.id.clone();
        let label = if self.folded(&r.id) {
            tf!("展开 {n} 个任务", "Show {n} tasks")
        } else {
            tf!("收起 {n} 个任务", "Hide {n} tasks")
        };
        let id = SharedString::from(format!("table-group-{}", r.id));
        Some(
            parts::secondary(id, label, cx)
                .xsmall()
                .flex_none()
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.fold_group(&tid, !t.folded(&tid));
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// What a folded group holds, so that nothing which needs the person is out of sight: its
    /// tasks by name, how many of them changed, and their open comments.
    pub(super) fn folded_away(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        if r.leaf || self.heads(r) || !self.folded(&r.id) {
            return None;
        }
        let inside = self.inside(&r.id);
        let names: Vec<String> = inside
            .iter()
            .filter(|x| x.parent_id == r.id)
            .map(|x| format!("{} {}", x.number, x.title))
            .collect();
        let changed = inside
            .iter()
            .filter(|x| self.marks.at(&Place::Task(x.id.clone())).is_some())
            .count();
        let talks: usize = inside.iter().map(|x| x.open_comments).sum();
        let mut news = Vec::new();
        if changed > 0 {
            news.push(tf!("里面改过 {changed} 处", "{changed} changed inside"));
        }
        if talks > 0 {
            news.push(tf!(
                "里面 {talks} 条评论没解决",
                "{talks} open comments inside"
            ));
        }
        Some(
            v_flex()
                .id(SharedString::from(format!("table-inside-{}", r.id)))
                .test_support()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(names.join(" · "))
                .children((!news.is_empty()).then(|| {
                    div()
                        .text_color(Tone::Text.hsla(cx))
                        .child(news.join(" · "))
                }))
                .into_any_element(),
        )
    }

    /// A group and its tasks in one frame, the same at every level (Luke 12/25: "recursive"), the
    /// tasks further in along a line in the part's colour.
    pub(super) fn framed(
        &self,
        r: &TaskRow,
        own: AnyElement,
        tasks: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = r.part.map_or(Tone::Border, Tone::Part).hsla(cx);
        v_flex()
            .id(SharedString::from(format!("table-frame-{}", r.id)))
            .test_support()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .child(own)
            .children((!tasks.is_empty()).then(|| {
                v_flex()
                    // Deep down the frames alone tell the levels apart: the text keeps its room.
                    .ml(px(if self.level(r) < 3 { 24. } else { 6. }))
                    .mb_2()
                    .pl_1()
                    .border_l_2()
                    .border_color(line.opacity(0.5))
                    .children(tasks)
            }))
            .into_any_element()
    }
}
