//! The same tasks as rows (Luke 12/25: "加个列表模式的toggle"): what is open, what is chosen and what a
//! click does are the picture's, so that the person can go from one to the other at any time.

use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FontWeight, ScrollStrategy, SharedString, TestSupportExt as _,
    Window, div, px, uniform_list,
};

use super::{Picture, TreeView, after};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::plan::split::Split;
use crate::views::standing::{held_by, no_one_at_it};
use crate::views::status::{Status, done_of};
use crate::views::status_mark::StatusMark;
use crate::views::tree::items::Item;
use crate::views::tree::shape::Rect;

/// How much further in the subtasks of a task stand.
const IN: f32 = 18.;
/// The room of the arrow, also where there is none: titles of one level start at one line.
const ARROW: f32 = 18.;

impl TreeView {
    /// Whether the tasks are rows. Only beside a plan, where the switch is.
    pub(super) fn lists(&self, cx: &gpui_kit::App) -> bool {
        self.beside_plan() && cx.try_global::<Split>().is_some_and(Split::list)
    }

    /// 图 | 列表.
    pub(super) fn look_switch(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = self.lists(cx);
        let options = [
            ("tree-as-picture", false, t!("图", "Picture")),
            ("tree-as-list", true, t!("列表", "List")),
        ];
        h_flex()
            .flex_none()
            .gap_1()
            .children(options.map(|(id, to, label)| {
                parts::choice(id, label, to == list, cx)
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.show_as(to, cx)))
            }))
    }

    fn show_as(&mut self, list: bool, cx: &mut Context<Self>) {
        if self.lists(cx) == list {
            return;
        }
        cx.default_global::<Split>().show_list(list);
        // Another width, so another picture: what is chosen comes into sight once that is known.
        self.area.set(Rect::default());
        self.drawn.clear();
        self.picture = None;
        if let Some(id) = self.selected.clone() {
            self.bring(&id, cx);
        }
        cx.notify();
    }

    pub(super) fn list(&self, p: &Picture, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("tree-list")
            .test_support()
            .relative()
            .size_full()
            // Measures the room, as under the picture.
            .child(self.measure(cx))
            .child(
                uniform_list(
                    "tree-rows",
                    p.items.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let p = this.picture();
                        range
                            .filter_map(|i| Some(this.row(&p, p.items.get(i)?, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.rows),
            )
    }

    fn row(&self, p: &Picture, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let note = self.note(&item.id);
        let part = note.and_then(|n| n.part).map_or(Tone::Muted, Tone::Part);
        let chosen = self.selected.as_deref() == Some(item.id.as_str());
        let mut depth = 0_u8;
        let mut at = item.parent;
        while let Some(i) = at {
            depth = depth.saturating_add(1);
            at = p.items[i].parent;
        }
        let row = h_flex()
            .id(SharedString::from(format!("node-{}", item.id)))
            .test_support()
            .aria_label(super::node::said(item))
            .aria_selected(chosen)
            .w_full()
            .py_1()
            .pr_2()
            .gap_2()
            .rounded_md()
            .border_l_2()
            .border_color(if chosen {
                part.hsla(cx)
            } else {
                gpui_kit::transparent_black()
            })
            .pl(px(6. + IN * f32::from(depth.saturating_sub(1))))
            .text_sm()
            .cursor_pointer()
            .when(chosen, |d| d.bg(Tone::Selected.hsla(cx)))
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(Self::arrow(item, cx))
            .when(item.status != Status::Draft, |d| {
                let id = SharedString::from(format!("tree-mark-{}", item.id));
                d.child(StatusMark::new(id, item.status).size(px(14.)))
            })
            .children(note.filter(|n| !n.number.is_empty()).map(|n| {
                div()
                    .flex_none()
                    .text_color(part.hsla(cx))
                    .child(n.number.clone())
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    // The upper levels stand out without a look at the indent (Luke 12/25: three
                    // levels looked alike in the contents list).
                    .when(depth < 2, |d| d.font_weight(FontWeight::MEDIUM))
                    // As in the sidebar; in a plan to approve nothing has begun, so it says nothing.
                    .when(
                        item.status.is_later() && item.status != Status::Draft,
                        |d| d.text_color(Tone::Muted.hsla(cx)),
                    )
                    .child(item.title.clone()),
            )
            .children(note.and_then(|n| n.talk_short.clone()).map(quiet(cx)))
            .children(self.says(item).map(|says| {
                quiet(cx)(says.clone())
                    .id(SharedString::from(format!("tree-says-{}", item.id)))
                    .test_support()
                    .aria_label(says)
            }));
        let row = Self::takes_rows(Self::press(row, item, cx), &item.id, cx);
        // A row is as wide as its words unless something holds it: its title would never shorten.
        div()
            .w_full()
            .px_2()
            .child(self.hang_menu(row, item))
            .into_any_element()
    }

    fn arrow(item: &Item, cx: &Context<Self>) -> AnyElement {
        let room = div().flex_none().w(px(ARROW));
        // The main task is always open.
        if item.kids == 0 || item.parent.is_none() {
            return room.into_any_element();
        }
        let id = item.id.clone();
        let name = if item.open { "shut" } else { "open" };
        room.id(SharedString::from(format!("{name}-{id}")))
            .test_support()
            .aria_label(if item.open {
                t!("收起", "Close")
            } else {
                t!("展开", "Open")
            })
            .rounded_sm()
            .text_color(Tone::Muted.hsla(cx))
            .hover(|d| d.text_color(Tone::Text.hsla(cx)))
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _: &mut Window, cx| {
                    cx.stop_propagation();
                    this.toggle(&id, cx);
                }),
            )
            .child(
                Icon::new(if item.open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .small(),
            )
            .into_any_element()
    }

    /// What a row says at its end: what the task waits for, or how much of it is done. The mark
    /// before the title already says how it stands.
    fn says(&self, item: &Item) -> Option<String> {
        // By its number in the plan: a name here cut the titles off. One in a group that waits says
        // nothing, since the group's own row does.
        if matches!(item.status, Status::Draft | Status::Blocked)
            && let Some(note) = self.note(&item.id)
        {
            let done = |id: &str| {
                let n = self.data.node(id);
                n.is_some_and(|n| Status::of(&self.data, n) == Status::Done)
            };
            let open = note.after.iter().filter(|(id, _)| !done(id));
            return after(open.map(|(_, number)| number.as_str()));
        }
        let n = self.data.node(&item.id)?;
        let held = match item.status {
            Status::Blocked => held_by(&self.data, n),
            Status::Idle => no_one_at_it(&self.data, n),
            _ => None,
        };
        held.or_else(|| done_of(&self.data, n).map(|(done, of)| format!("{done}/{of}")))
    }

    pub(super) fn scroll_to_row(&self, id: &str, p: &Picture) {
        if let Some(i) = p.items.iter().position(|x| x.id == id) {
            self.rows.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    /// The keys of a list: up and down go by rows, right opens or goes in, left shuts or goes out.
    pub(super) fn list_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let p = self.picture();
        let chosen = self.selected.as_deref();
        let at = p.items.iter().position(|x| Some(x.id.as_str()) == chosen);
        let Some(at) = at else {
            let first = p.items.first().map(|x| x.id.clone());
            let ours = matches!(key, "up" | "down" | "left" | "right");
            if let Some(first) = first.filter(|_| ours) {
                self.select(&first, cx);
            }
            return ours;
        };
        let item = &p.items[at];
        let next = match key {
            "up" => at.checked_sub(1),
            "down" => Some(at + 1),
            "right" if item.kids > 0 && !item.open && item.parent.is_some() => {
                self.toggle(&item.id, cx);
                None
            }
            "right" => (item.kids > 0).then_some(at + 1),
            "left" if item.open => {
                self.toggle(&item.id, cx);
                None
            }
            "left" => item.parent,
            "+" | "=" | "-" | "f" => None,
            _ => return false,
        };
        if let Some(next) = next.and_then(|i| p.items.get(i)) {
            self.select(&next.id, cx);
        }
        true
    }
}

fn quiet<T: IntoElement>(cx: &gpui_kit::App) -> impl Fn(T) -> gpui_kit::Div + use<T> {
    let muted = Tone::Muted.hsla(cx);
    move |words| {
        div()
            .flex_none()
            .max_w(px(150.))
            .truncate()
            .text_xs()
            .text_color(muted)
            .child(words)
    }
}
