//! The boxes of the picture: a card for a task, a frame around the subtasks of an opened one.
//! Colour comes only from the status.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FontWeight, SharedString, TestSupportExt as _, div, px,
};

use super::TreeView;
use super::scene::Look;
use crate::ui::menu::{MenuExt as _, Pick};
use crate::ui::progress;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu;
use crate::views::status::Status;
use crate::views::status_mark::{StatusMark, steps};
use crate::views::task::menu::Item as Entry;
use crate::views::tree::items::Item;
use crate::views::tree::shape::HEAD;
use crate::{t, tf};

/// Below this scale only marks and titles can be read.
const LINES_FROM: f32 = 0.42;

impl TreeView {
    pub(super) fn card(&self, item: &Item, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let s = look.scale;
        let (tone, strength) = edge(item);
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let bar = (item.kids > 0 && item.parent.is_some()).then(|| {
            progress::segments(
                SharedString::from(format!("tree-bar-{}", item.id)),
                steps(&self.data, &item.id),
                px((4. * s).max(2.)),
            )
        });
        let el = v_flex()
            .id(SharedString::from(format!("node-{}", item.id)))
            .test_support()
            .aria_label(said(item))
            .absolute()
            .left(px(look.r.x))
            .top(px(look.r.y))
            .w(px(look.r.w))
            .h(px(look.r.h))
            .px(px(12. * s))
            .py(px(10. * s))
            .justify_between()
            .overflow_hidden()
            .rounded(px(10. * s))
            .opacity(look.opacity())
            .bg(Tone::Surface.hsla(cx))
            .border_1()
            .border_color(tone.hsla(cx).opacity(strength))
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .when(item.status == Status::Draft, Styled::border_dashed)
            .when(selected, |d| {
                d.border_2()
                    .border_color(Tone::Focus.hsla(cx))
                    .bg(Tone::Selected.hsla(cx))
            })
            .child(
                h_flex()
                    .items_start()
                    .gap(px(8. * s))
                    .text_size(look.text(13.5))
                    .line_height(px(19.5 * s))
                    .child(div().pt(px(2.5 * s)).child(mark(item, look)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .line_clamp(2)
                            .child(item.title.clone()),
                    ),
            )
            .when(s >= LINES_FROM, |d| {
                d.child(
                    v_flex()
                        .gap(px(6. * s))
                        .child(Self::under_title(item, look, cx))
                        .children(bar),
                )
            });
        let el = Self::press(el, item, cx);
        self.hang_menu(el, item)
    }

    /// The line under the title: how it stands, and the button that opens its subtasks.
    fn under_title(item: &Item, look: &Look, cx: &Context<Self>) -> impl IntoElement + use<> {
        let s = look.scale;
        let tone = match item.status {
            _ if item.needs_inside => Tone::NeedsYou,
            Status::NeedsYou => Tone::NeedsYou,
            Status::Failed => Tone::Caution,
            _ => Tone::Muted,
        };
        let nested = item.kids > 0 && item.parent.is_some();
        let id = item.id.clone();
        h_flex()
            .gap(px(8. * s))
            .text_size(look.text(12.))
            .line_height(px(17. * s))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(tone.hsla(cx))
                    .child(standing(item)),
            )
            .when(nested, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("open-{}", item.id)))
                        .test_support()
                        .flex_none()
                        .px(px(7. * s))
                        .rounded(px(6. * s))
                        .border_1()
                        .border_color(Tone::Text.hsla(cx).opacity(0.3))
                        .hover(|d| d.bg(Tone::Background.hsla(cx)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if !this.dragged() {
                                this.unfold(&id, cx);
                            }
                        }))
                        .child(tf!("展开 {}", "Open {}", item.kids)),
                )
            })
    }

    pub(super) fn frame(&self, item: &Item, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let s = look.scale;
        let (tone, strength) = edge(item);
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let shut = item.id.clone();
        let count = item.progress.map(|(done, of)| format!("{done}/{of}"));
        let head = h_flex()
            .id(SharedString::from(format!("node-{}", item.id)))
            .test_support()
            .aria_label(said(item))
            .h(px(HEAD * s))
            .pl(px(12. * s))
            .pr(px(6. * s))
            .gap(px(8. * s))
            .text_size(look.text(13.5))
            .cursor_pointer()
            .child(mark(item, look))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(item.title.clone()),
            )
            .children(count.map(|c| {
                div()
                    .flex_none()
                    .text_size(look.text(12.))
                    .text_color(Tone::Muted.hsla(cx))
                    .child(c)
            }))
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("shut-{}", item.id)))
                    .test_support()
                    .flex_none()
                    .px(px(8. * s))
                    .py(px(3. * s))
                    .rounded(px(6. * s))
                    .text_size(look.text(12.))
                    .text_color(Tone::Muted.hsla(cx))
                    .hover(|d| d.bg(Tone::Selected.hsla(cx)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if !this.dragged() {
                            this.fold(&shut, cx);
                        }
                    }))
                    .child(t!("收起", "Close")),
            );
        let head = Self::press(head, item, cx);
        div()
            .id(SharedString::from(format!("frame-{}", item.id)))
            .test_support()
            .absolute()
            .left(px(look.r.x))
            .top(px(look.r.y))
            .w(px(look.r.w))
            .h(px(look.r.h))
            .overflow_hidden()
            .rounded(px(14. * s))
            .opacity(look.opacity())
            .bg(Tone::Text.hsla(cx).opacity(0.04))
            .border_1()
            .border_color(tone.hsla(cx).opacity(strength))
            .when(selected, |d| {
                d.border_2().border_color(Tone::Focus.hsla(cx))
            })
            .child(self.hang_menu(head, item))
            .into_any_element()
    }

    /// Click, double-click and pointer over a card or a frame's title line.
    fn press<E>(el: E, item: &Item, cx: &Context<Self>) -> E
    where
        E: StatefulInteractiveElement,
    {
        let (id, over) = (item.id.clone(), item.id.clone());
        el.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
            cx.stop_propagation();
            if this.dragged() {
                return;
            }
            window.focus(&this.focus, cx);
            if ev.click_count() >= 2 {
                this.enter(&id, cx);
            } else {
                this.select(&id, cx);
            }
        }))
        .on_hover(cx.listener(move |this, on: &bool, _, cx| {
            if *on {
                this.hover = Some(over.clone());
            } else {
                this.hover.take_if(|h| *h == over);
            }
            cx.notify();
        }))
    }

    /// The task menu the sidebar has, too.
    fn hang_menu<E>(&self, el: E, item: &Item) -> AnyElement
    where
        E: InteractiveElement + ParentElement + Styled + IntoElement + 'static,
    {
        let (store, say, id) = (self.store.clone(), Rc::clone(&self.say), item.id.clone());
        let pick: Pick = Rc::new(move |picked, window, cx| {
            if let Some(entry) = Entry::from_id(picked) {
                menu::pick(&say, &store, &id, entry, window, cx);
            }
        });
        el.captain_menu_with(menu::of(&self.store, &item.id), pick)
            .into_any_element()
    }
}

fn said(item: &Item) -> SharedString {
    format!("{} {}", item.title, item.status.label()).into()
}

fn mark(item: &Item, look: &Look) -> StatusMark {
    let id = SharedString::from(format!("tree-mark-{}", item.id));
    StatusMark::new(id, item.status).size(px(14. * look.scale))
}

/// The border's colour and how strong it is.
fn edge(item: &Item) -> (Tone, f32) {
    match item.status.tone() {
        tone @ (Tone::NeedsYou | Tone::Caution) => (tone, 1.),
        _ if item.needs_inside => (Tone::NeedsYou, 1.),
        Tone::Running => (Tone::Running, 0.6),
        Tone::Success => (Tone::Success, 0.5),
        _ => (Tone::Border, 1.),
    }
}

/// `进行中 · 3/7 · opus · $1.20`; what waits for the person says so first.
fn standing(item: &Item) -> String {
    if item.needs_inside && item.status != Status::NeedsYou {
        return t!("里面有事等你", "Something inside needs you").into();
    }
    let mut parts = vec![item.status.label().to_owned()];
    parts.extend(item.progress.map(|(done, of)| format!("{done}/{of}")));
    if !item.meta.is_empty() {
        parts.push(item.meta.clone());
    }
    parts.join(" · ")
}
