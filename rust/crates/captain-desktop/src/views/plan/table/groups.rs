//! Groups in the task table: a click folds the tasks of one away, so a plan of several layers can
//! be read group by group (12/24: real leaders write 4 groups with 10 tasks).

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Pixels, SharedString, TestSupportExt as _, div};

use super::super::sections::{Section, of_task};
use super::rows::TaskRow;
use super::view::{Target, TaskTable};
use crate::tf;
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
            && of_task(&self.data, &r.id) != *only
        {
            return true;
        }
        let edited = self.editing.as_ref().map(Target::task) == Some(r.id.as_str());
        !edited && self.groups_of(&r.id).iter().any(|g| self.shut.contains(g))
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
            if self.shut.remove(&g) {
                self.starts.borrow_mut().clear();
            }
        }
        Some(*self.starts.borrow().get(id)? - self.top.get())
    }

    /// Folds the tasks of a group away, or shows them again.
    pub(super) fn group_fold(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The part that the page is about has nothing to fold away.
        if r.leaf || self.heads(r) {
            return None;
        }
        let n = self
            .rows
            .iter()
            .filter(|x| x.leaf && self.groups_of(&x.id).contains(&r.id))
            .count();
        let tid = r.id.clone();
        Some(
            div()
                .id(SharedString::from(format!("table-group-{}", r.id)))
                .test_support()
                .flex_none()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .cursor_pointer()
                .hover(Styled::underline)
                .child(if self.shut.contains(&r.id) {
                    tf!("展开 {n} 个任务", "Show {n} tasks")
                } else {
                    tf!("收起 {n} 个任务", "Hide {n} tasks")
                })
                .on_click(cx.listener(move |t, _, _, cx| {
                    if !t.shut.remove(&tid) {
                        t.shut.insert(tid.clone());
                    }
                    t.starts.borrow_mut().clear();
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// That a task waits because the group it is in does; the group's own row names for what.
    pub(super) fn waits_with(r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let g = r.with.as_ref()?;
        let name = format!("{} {}", g.number, g.title);
        Some(
            h_flex()
                .min_w_0()
                .text_color(Tone::Muted.hsla(cx))
                .child(tf!(
                    "跟整组「{name}」一起等",
                    "Waits with its group, {name}"
                ))
                .into_any_element(),
        )
    }
}
