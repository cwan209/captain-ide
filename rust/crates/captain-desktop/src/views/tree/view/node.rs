//! One box of the diagram and one row of the `V` list. Colour comes only from the status tone:
//! red for "needs you", green for done, amber for failed, everything else grey and shape.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Context, SharedString, TestSupportExt as _, div, px};

use super::TreeView;
use crate::ui::menu::MenuExt as _;
use crate::ui::tone::Tone;
use crate::views::status_mark::StatusMark;
use crate::views::tree::model::Item;
use crate::views::tree::viewport::{Detail, Rect};

impl TreeView {
    pub(super) fn node(
        &mut self,
        item: &Item,
        r: Rect,
        detail: Detail,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tone = item.status.tone();
        let accent = tone.hsla(cx);
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let label = SharedString::from(format!("{} {}", item.title, item.status.label()));
        let id = item.id.clone();
        let el = v_flex()
            .id(SharedString::from(format!("node-{}", item.id)))
            .test_support()
            .aria_label(label)
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .px_2()
            .justify_center()
            .overflow_hidden()
            .rounded(px(6.))
            .bg(Tone::Surface.hsla(cx))
            .border_1()
            .border_color(if tone.is_status() {
                accent
            } else {
                Tone::Border.hsla(cx)
            })
            .when(item.status == crate::views::status::Status::Draft, |d| {
                d.border_dashed()
            })
            // A thicker focus border alone read as grey on the Mac mini: fill it too.
            .when(selected, |d| {
                d.border_2()
                    .border_color(Tone::Focus.hsla(cx))
                    .bg(Tone::Selected.hsla(cx))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.select(&id, cx);
                if ev.click_count() >= 2 {
                    this.open(&id, cx);
                }
            }))
            .child(Self::title_row(item, detail, cx))
            .when(detail == Detail::Full, |d| {
                d.child(Self::meta_row(item, cx))
            });
        self.hang_menu(el, item, cx)
    }

    fn title_row(item: &Item, detail: Detail, cx: &Context<Self>) -> impl IntoElement {
        let shape = StatusMark::new(
            SharedString::from(format!("tree-mark-{}", item.id)),
            item.status,
        );
        h_flex()
            .gap_1()
            .child(shape)
            .when(detail != Detail::Shape, |d| {
                d.child(div().text_sm().truncate().child(item.title.clone()))
            })
            .when(item.folded > 0, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(format!("+{}", item.folded)),
                )
            })
    }

    fn meta_row(item: &Item, cx: &Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let mut text = item.status.label().to_owned();
        if !item.meta.is_empty() {
            text = format!("{text} · {}", item.meta);
        }
        h_flex()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .when_some(item.progress, |d, (done, total)| {
                d.child(bar(done, total, cx))
                    .child(format!("{done}/{total}"))
            })
            .child(div().truncate().child(text))
    }

    pub(super) fn row(&mut self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let id = item.id.clone();
        #[allow(clippy::cast_precision_loss)] // depths are tiny.
        let indent = item.depth as f32 * 18.;
        let el = h_flex()
            .id(SharedString::from(format!("row-{}", item.id)))
            .test_support()
            .aria_label(SharedString::from(format!(
                "{} {}",
                item.title,
                item.status.label()
            )))
            .gap_2()
            .py_0p5()
            .pl(px(indent + 6.))
            .rounded(px(4.))
            .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.select(&id, cx);
                if ev.click_count() >= 2 {
                    this.open(&id, cx);
                }
            }))
            .child(Self::title_row(item, Detail::Title, cx))
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(item.status.label()),
            );
        self.hang_menu(el, item, cx)
    }

    /// Hangs the host's task menu on `el`, when there is one and the task is known.
    fn hang_menu<E>(&self, el: E, item: &Item, cx: &Context<Self>) -> AnyElement
    where
        E: InteractiveElement + ParentElement + Styled + IntoElement + 'static,
    {
        let known = self.data.node(&item.id).is_some();
        let Some(hook) = self.menu.clone().filter(|_| known) else {
            return el.into_any_element();
        };
        let (me, id) = (cx.weak_entity(), item.id.clone());
        let ask = move |cx: &App| {
            let view = me.upgrade()?;
            let data = &view.read(cx).data;
            hook(data, data.node(&id)?)
        };
        let menu = ask.clone();
        el.captain_menu_with(
            Rc::new(move |cx| Rc::new(menu(cx).map(|(m, _)| m).unwrap_or_default())),
            Rc::new(move |picked, window, cx| {
                if let Some((_, pick)) = ask(cx) {
                    pick(picked, window, cx);
                }
            }),
        )
        .into_any_element()
    }
}

/// A small progress bar: done part in body text grey on a border-grey track (green is only for a
/// finished task, not for "some children finished").
fn bar(done: u32, total: u32, cx: &Context<TreeView>) -> impl IntoElement {
    #[allow(clippy::cast_precision_loss)] // child counts are tiny.
    let frac = if total == 0 {
        0.
    } else {
        done as f32 / total as f32
    };
    div()
        .w(px(40.))
        .h(px(4.))
        .rounded(px(2.))
        .bg(Tone::Border.hsla(cx))
        .child(
            div()
                .h_full()
                .w(px(40. * frac))
                .rounded(px(2.))
                .bg(Tone::Text.hsla(cx)),
        )
}
