//! The cards of the picture, one for each task. Colour comes only from the status.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FontWeight, SharedString, TestSupportExt as _, div, px,
};

use super::scene::Look;
use super::{Note, TreeView};
use crate::ui::menu::{MenuExt as _, Pick};
use crate::ui::progress;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu;
use crate::views::status::Status;
use crate::views::status_mark::{FADED, StatusMark, steps};
use crate::views::task::menu::Item as Entry;
use crate::views::tree::items::Item;
use crate::{t, tf};

/// Below this scale only marks and titles can be read.
const LINES_FROM: f32 = 0.42;

impl TreeView {
    pub(super) fn card(&self, item: &Item, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let s = look.scale;
        let note = self.note(&item.id);
        let (tone, strength) = edge(item, note);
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
            .py(px(if look.low { 6.5 } else { 10. } * s))
            .justify_between()
            .overflow_hidden()
            .rounded(px(10. * s))
            .opacity(if item.status == Status::Archiving {
                look.opacity() * FADED
            } else {
                look.opacity()
            })
            .bg(Tone::Surface.hsla(cx))
            .border_1()
            .border_color(tone.hsla(cx).opacity(strength))
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .when(
                item.status == Status::Draft && note.is_none(),
                Styled::border_dashed,
            )
            .when(selected, |d| {
                let part = note.and_then(|n| n.part).map_or(Tone::Focus, Tone::Part);
                d.border_2()
                    .border_color(part.hsla(cx))
                    .bg(Tone::Selected.hsla(cx))
            })
            .child(
                h_flex()
                    .items_start()
                    .gap(px(8. * s))
                    .text_size(look.text(if note.is_some() { 15. } else { 13.5 }))
                    .line_height(px(19.5 * s))
                    // Before any work there is nothing to mark, and the plan's number stands there.
                    .when(note.is_none() || item.status != Status::Draft, |d| {
                        d.child(div().pt(px(2.5 * s)).child(mark(item, look)))
                    })
                    .children(note.filter(|n| !n.number.is_empty()).map(|n| {
                        div()
                            .flex_none()
                            .text_color(n.part.map_or(Tone::Muted, Tone::Part).hsla(cx))
                            .font_weight(FontWeight::MEDIUM)
                            .child(n.number.clone())
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .line_clamp(if look.low { 1 } else { 2 })
                            .text_ellipsis()
                            .child(item.title.clone()),
                    ),
            )
            .when(s >= LINES_FROM, |d| {
                d.child(
                    v_flex()
                        .gap(px(if look.low { 4. } else { 6. } * s))
                        .child(Self::under_title(item, note, look, cx))
                        .children(bar),
                )
            });
        let el = Self::takes_rows(Self::press(el, item, cx), &item.id, cx);
        self.hang_menu(el, item)
    }

    /// The line under the title: how it stands, and the button that shows or hides its subtasks.
    fn under_title(
        item: &Item,
        note: Option<&Note>,
        look: &Look,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let s = look.scale;
        let tone = match item.status {
            Status::NeedsYou => Tone::Waiting,
            Status::Failed => Tone::Failed,
            Status::Draft if note.is_some_and(|n| n.ready) => Tone::Success,
            _ => Tone::Muted,
        };
        let nested = item.kids > 0 && item.parent.is_some();
        let (id, open) = (item.id.clone(), item.open);
        let (name, says) = if open {
            ("shut", t!("收起", "Close").to_owned())
        } else {
            ("open", tf!("展开 {}", "Open {}", item.kids))
        };
        h_flex()
            .gap(px(8. * s))
            .text_size(look.text(if note.is_some() { 13. } else { 12. }))
            .line_height(px(17. * s))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(tone.hsla(cx))
                    .child(standing(item, note)),
            )
            .children(note.and_then(|n| n.talk.clone()).map(|talk| {
                div()
                    .flex_none()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(talk)
            }))
            .when(nested, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("{name}-{}", item.id)))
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
                                this.toggle(&id, cx);
                            }
                        }))
                        .child(says),
                )
            })
    }

    /// Click, double-click and pointer over a card.
    pub(super) fn press<E>(el: E, item: &Item, cx: &Context<Self>) -> E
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
    pub(super) fn hang_menu<E>(&self, el: E, item: &Item) -> AnyElement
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

pub(super) fn said(item: &Item) -> SharedString {
    format!("{} {}", item.title, item.status.label()).into()
}

fn mark(item: &Item, look: &Look) -> StatusMark {
    let id = SharedString::from(format!("tree-mark-{}", item.id));
    StatusMark::new(id, item.status).size(px(14. * look.scale))
}

/// The border's colour and how strong it is.
fn edge(item: &Item, note: Option<&Note>) -> (Tone, f32) {
    if let Some(part) = note
        .and_then(|n| n.part)
        .filter(|_| item.status == Status::Draft)
    {
        return (Tone::Part(part), 0.6);
    }
    match item.status.tone() {
        tone @ (Tone::Failed | Tone::Waiting) => (tone, 1.),
        Tone::Running => (Tone::Running, 0.6),
        Tone::Success => (Tone::Success, 0.5),
        _ => (Tone::Border, 1.),
    }
}

/// `进行中 · 3/7 · opus · $1.20`; what waits for the person says so first.
pub(super) fn standing(item: &Item, note: Option<&Note>) -> String {
    if item.needs_inside {
        return t!("里面有事等你", "Something inside needs you").into();
    }
    // A plan to approve is about what is done and when: size and model are in its table.
    if let Some(note) = note.filter(|_| item.status == Status::Draft) {
        return note.when.clone().unwrap_or_default();
    }
    let label = item.status.label();
    let mut parts = vec![item.held.clone().unwrap_or_else(|| label.to_owned())];
    parts.extend(item.progress.map(|(done, of)| format!("{done}/{of}")));
    if !item.meta.is_empty() {
        parts.push(item.meta.clone());
    }
    parts.join(" · ")
}
