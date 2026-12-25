//! The cards of the picture, one for each task. Colour comes only from the status.

use std::rc::Rc;

use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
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
        let lines = s >= LINES_FROM;
        // Before any work there is nothing to mark, and the plan's number stands there.
        let mark = (note.is_none() || item.status != Status::Draft).then(|| self.state(item, look));
        let el = h_flex()
            .id(SharedString::from(format!("node-{}", item.id)))
            .test_support()
            .aria_label(said(item))
            .absolute()
            .left(px(look.r.x))
            .top(px(look.r.y))
            .w(px(look.r.w))
            .h(px(look.r.h))
            .px(px(12. * s))
            .gap(px(if look.low { 9. } else { 12. } * s))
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
            .children(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(if look.low { 0. } else { 2. } * s))
                    .child(Self::title(item, note, look, cx))
                    .when(lines, |d| {
                        d.children(Self::under_title(item, note, look, cx))
                            .children(Self::foot(item, note, look, cx))
                    }),
            );
        let el = Self::takes_rows(Self::press(el, item, cx), &item.id, cx);
        self.hang_menu(el, item)
    }

    fn title(
        item: &Item,
        note: Option<&Note>,
        look: &Look,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let s = look.scale;
        h_flex()
            .items_start()
            .gap(px(7. * s))
            .text_size(look.text(if note.is_some() { 15. } else { 13.5 }))
            .line_height(px(19.5 * s))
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
                    // In a plan to approve every name is there to be read.
                    .when(item.status.is_later() && note.is_none(), |d| {
                        d.text_color(Tone::Muted.hsla(cx))
                    })
                    .line_clamp(if look.low { 1 } else { 2 })
                    .text_ellipsis()
                    .child(item.title.clone()),
            )
    }

    /// Its state; a task with subtasks has them around it as a ring. Work going on needs no mark
    /// in there: the ring is light blue where it goes on.
    fn state(&self, item: &Item, look: &Look) -> AnyElement {
        let s = look.scale;
        let size = px(if look.low { 28. } else { 34. } * s);
        let id = SharedString::from(format!("tree-mark-{}", item.id));
        let mark = |wide: f32| StatusMark::new(id, item.status).size(px(wide * s));
        let slot = div()
            .relative()
            .flex_none()
            .size(size)
            .flex()
            .items_center()
            .justify_center();
        let parts = steps(&self.data, &item.id);
        // A full ring says no more than the tick, and an empty one no more than the dot.
        let empty = item.status.is_later() && parts.iter().all(|p| p.filled <= 0.);
        if item.kids == 0 || item.status == Status::Done || empty {
            return slot.child(mark(17.)).into_any_element();
        }
        let ring = progress::ring(
            SharedString::from(format!("tree-ring-{}", item.id)),
            parts,
            size,
        );
        let quiet = matches!(
            item.status.tone(),
            Tone::Running | Tone::Text if item.status != Status::Paused
        );
        slot.child(div().absolute().inset_0().child(ring))
            .when(!quiet, |d| d.child(mark(13.)))
            .into_any_element()
    }

    /// The last line, quieter: model and cost, and the button for its subtasks.
    fn foot(
        item: &Item,
        note: Option<&Note>,
        look: &Look,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let nested = item.kids > 0 && item.parent.is_some();
        // A plan to approve is about what is done and when: models are in its table.
        let plan = note.is_some() && item.status == Status::Draft;
        let meta = (!plan && !item.meta.is_empty()).then(|| item.meta.clone());
        if meta.is_none() && !nested {
            return None;
        }
        let s = look.scale;
        Some(
            h_flex()
                .gap(px(8. * s))
                .text_size(look.text(11.))
                .line_height(px(15. * s))
                .text_color(Tone::Muted.hsla(cx))
                .child(div().flex_1().min_w_0().truncate().children(meta))
                .when(nested, |d| d.child(Self::opener(item, look, cx))),
        )
    }

    /// The line under the title: what goes on, and what was said about it in the plan.
    fn under_title(
        item: &Item,
        note: Option<&Note>,
        look: &Look,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let tone = match item.status {
            Status::NeedsYou => Tone::Waiting,
            Status::Failed => Tone::Failed,
            Status::Draft if note.is_some_and(|n| n.ready) => Tone::Success,
            _ => Tone::Muted,
        };
        let words = words(item, note);
        let talk = note.and_then(|n| n.talk.clone());
        if words.is_none() && talk.is_none() {
            return None;
        }
        let s = look.scale;
        Some(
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
                        .children(words),
                )
                .children(talk.map(|talk| {
                    div()
                        .flex_none()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(talk)
                })),
        )
    }

    /// Shows or hides its subtasks: `›`, and `‹` once they show. How many there are says the ring; a
    /// number here cut the cost off on a narrow card.
    fn opener(item: &Item, look: &Look, cx: &Context<Self>) -> impl IntoElement + use<> {
        let s = look.scale;
        let (id, open) = (item.id.clone(), item.open);
        let (name, says, icon) = if open {
            (
                "shut",
                t!("收起", "Close").to_owned(),
                IconName::ChevronLeft,
            )
        } else {
            let says = tf!("展开 {}", "Open {}", item.kids);
            ("open", says, IconName::ChevronRight)
        };
        h_flex()
            .id(SharedString::from(format!("{name}-{}", item.id)))
            .test_support()
            .aria_label(SharedString::from(says))
            .flex_none()
            // Easier to hit than it looks, without moving the title.
            .px(px(6. * s))
            .mr(px(-6. * s))
            .rounded(px(6. * s))
            .hover(|d| {
                d.bg(Tone::Background.hsla(cx))
                    .text_color(Tone::Text.hsla(cx))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if !this.dragged() {
                    this.toggle(&id, cx);
                }
            }))
            .child(Icon::new(icon).size(px(14. * s)))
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

/// A plan to approve is about what is done and when; after that, what goes on.
fn words(item: &Item, note: Option<&Note>) -> Option<String> {
    match note.filter(|_| item.status == Status::Draft) {
        Some(note) => note.when.clone(),
        None => item.says.clone(),
    }
}
