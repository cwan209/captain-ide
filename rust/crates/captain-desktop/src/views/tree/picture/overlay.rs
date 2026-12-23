//! What stands around the picture: over it a bar with the camera's buttons and the way to the task
//! looked at, which no card gets under however the picture is moved, and beside it the chosen
//! task's details.

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div, px};

use super::{TreeView, input};
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts};
use crate::views::asks::view::Cards;
use crate::views::tree::items::{chain, nests};
use crate::views::tree::shape::Flow;

const PANEL: f32 = 330.;
const EDGE: f32 = 12.;

/// How much of an area `width` wide the details cover on the right. A narrow one they cover
/// whatever the picture does.
pub(super) fn covers(width: f32) -> f32 {
    if Flow::of(width) == Flow::Across {
        PANEL + EDGE
    } else {
        0.
    }
}

impl TreeView {
    pub(super) fn bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .id("tree-bar")
            .test_support()
            .flex_none()
            .p(px(EDGE))
            .gap_4()
            .child(self.zoom_buttons(cx))
            .children(self.path_buttons(cx))
    }

    fn zoom_buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let nested = !nests(&self.data, &self.root).is_empty();
        let all = if self.all_open() {
            t!("全部收起", "Close all")
        } else {
            t!("全部展开", "Open all")
        };
        h_flex()
            .flex_none()
            .gap_1p5()
            .child(
                parts::secondary("tree-zoom-out", "−", cx)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(1. / input::ZOOM, None, cx))),
            )
            .child(
                parts::secondary("tree-zoom-in", "+", cx)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(input::ZOOM, None, cx))),
            )
            .child(
                parts::secondary("tree-fit", t!("适配", "Fit"), cx)
                    .small()
                    .tooltip(t!("F，或双击空白处", "F, or double-click beside the cards"))
                    .on_click(cx.listener(|this, _, _, cx| this.look(None, cx))),
            )
            .when(nested, |d| {
                d.child(
                    parts::secondary("tree-open-all", all, cx)
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
                )
            })
    }

    /// 全部 / the tasks above / the task looked at; a click looks at that one.
    fn path_buttons(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let at = self.looking.as_ref()?;
        let mut way = vec![(None, t!("全部", "All").to_owned())];
        for id in chain(&self.data, at).into_iter().chain([at.clone()]) {
            let title = self.data.node(&id).map(|n| n.title.clone());
            way.push((Some(id), title.unwrap_or_default()));
        }
        let last = way.len() - 1;
        let buttons = way.into_iter().enumerate().map(|(i, (id, title))| {
            let name = id.clone().unwrap_or_else(|| "all".into());
            let button =
                parts::secondary(SharedString::from(format!("tree-look-{name}")), title, cx)
                    .small()
                    .max_w(px(220.))
                    .on_click(cx.listener(move |this, _, _, cx| this.look(id.clone(), cx)));
            div()
                .min_w_0()
                .when(i != last, |d| d.opacity(0.75))
                .child(button)
        });
        Some(
            h_flex()
                .id("tree-path")
                .test_support()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_1p5()
                .children(buttons)
                .into_any_element(),
        )
    }

    pub(super) fn panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.selected.clone()?;
        let area = self.area.get();
        let open = id.clone();
        let panel = v_flex()
            .id("tree-panel")
            .test_support()
            .relative()
            .max_h(px((area.h - 2. * EDGE).max(160.)))
            .overflow_y_scroll()
            .rounded(px(12.))
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .shadow_lg()
            .child(
                h_flex()
                    .px_2()
                    .pt_2()
                    .gap_2()
                    .child(
                        parts::secondary("tree-open-page", t!("打开任务页", "Open task page"), cx)
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                Self::open_page(&open, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        parts::quiet("tree-panel-close", "✕")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.choose(None, cx))),
                    ),
            )
            .children(self.asks.as_ref().and_then(|a| Cards::section(a, cx)))
            .child(self.detail.clone());
        Some(
            div()
                .absolute()
                .top(px(EDGE))
                .right(px(EDGE))
                .w(px(PANEL.min((area.w - 2. * EDGE).max(0.))))
                .occlude()
                .child(motion::fade_in("tree-panel-in", &id, panel))
                .into_any_element(),
        )
    }
}
