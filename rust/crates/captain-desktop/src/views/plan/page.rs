//! The plan tab (TUI plan tab, mockup screen 3): PLAN.md rendered with open comments highlighted,
//! the review bar, the comment column and the plan tree. This file holds the state and the
//! document; `bar.rs` draws the review bar. All decisions live in the platform-free modules beside it.

use std::ops::Range;

use captain_client::CallOptions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::{RangeHighlight, TextViewState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, TestSupportExt as _, Window, div};

use super::actions::{Action, refusal};
use super::anchor::highlights;
use super::data::PlanData;
use super::fetch::{apply, reads};
use crate::app::nav;
use crate::store::Store;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::tone::Tone;

pub struct PlanPage {
    pub(super) task: String,
    pub(super) data: PlanData,
    /// (root, sum of the store's event counts) last read: reads again when either moves.
    seen: Option<(String, u64)>,
    pub(super) doc: Entity<TextViewState>,
    shown: String,
    highlights_stale: bool,
    /// The last notice: (text, is an error).
    pub(super) notice: Option<(String, bool)>,
    pub(super) source: bool,
    store: Entity<Store>,
    _store: Subscription,
}

impl std::fmt::Debug for PlanPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanPage")
            .field("task", &self.task)
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

impl PlanPage {
    pub fn new(task: impl Into<String>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let sub = cx.observe(&store, |p, _, cx| p.sync(cx));
        let mut page = Self {
            task: task.into(),
            data: PlanData::default(),
            seen: None,
            doc: cx.new(|cx| TextViewState::markdown("", cx).hit_testable(true)),
            shown: String::new(),
            highlights_stale: false,
            notice: None,
            source: false,
            store,
            _store: sub,
        };
        page.sync(cx);
        page
    }

    /// Reads the tree again when the store's state moved, as the TUI's `Feed` does.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (root, bumps) = {
            let d = self.store.read(cx).data();
            (
                d.root_of(&self.task).to_owned(),
                d.bumps.values().sum::<u64>(),
            )
        };
        if self.seen.as_ref() == Some(&(root.clone(), bumps)) {
            return;
        }
        if self.data.root_id != root {
            self.data = PlanData {
                root_id: root.clone(),
                ..PlanData::default()
            };
        }
        self.seen = Some((root.clone(), bumps));
        for (part, method, params) in reads(&root) {
            let reply = self
                .store
                .read(cx)
                .call(method, &params, &CallOptions::default(), cx);
            cx.spawn(async move |this, cx| {
                let r = reply.await;
                let _ = this.update(cx, |p, cx| {
                    apply(&mut p.data, part, r);
                    p.landed(cx);
                });
            })
            .detach();
        }
    }

    /// Shows `data` as if it had just been read (tests feed the page this way).
    #[cfg(test)]
    pub(super) fn show(&mut self, data: PlanData, cx: &mut Context<Self>) {
        self.data = data;
        self.landed(cx);
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        let md = self.data.doc.as_ref().map_or("", |d| d.markdown.as_str());
        if md != self.shown {
            self.shown = md.to_owned();
            let text = self.shown.clone();
            self.doc.update(cx, |s, cx| s.set_text(&text, cx));
        }
        self.highlights_stale = true;
        cx.notify();
    }

    /// Highlights wait for the Markdown to finish parsing; render calls this until they land.
    fn paint_highlights(&mut self, cx: &mut Context<Self>) {
        if !self.highlights_stale || self.doc.read(cx).is_parsing() {
            return;
        }
        let ranges: Vec<Range<usize>> = self
            .data
            .doc
            .as_ref()
            .map(|doc| {
                highlights(&self.data, doc)
                    .into_iter()
                    .map(|(_, r)| r)
                    .collect()
            })
            .unwrap_or_default();
        let tint = Tone::Caution.hsla(cx).opacity(0.25);
        let done = self.doc.update(cx, |s, cx| {
            let rendered = s.rendered_text();
            let marks: Vec<RangeHighlight> = ranges
                .into_iter()
                .filter_map(|r| rendered.range_for_source(r))
                .map(|r| RangeHighlight::new(r, tint))
                .collect();
            s.set_range_highlights(marks, cx)
        });
        self.highlights_stale = done.is_err();
    }

    /// Sends an action; the notice says how it went. The store's events bring the new state.
    pub(super) fn run(&mut self, a: Action, cx: &mut Context<Self>) {
        let opts = CallOptions {
            confirmed: a.call.confirmed,
            ..CallOptions::default()
        };
        let reply = self
            .store
            .read(cx)
            .call(a.call.method, &a.call.params, &opts, cx);
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            let _ = this.update(cx, |p, cx| {
                p.notice = Some(match &r {
                    Ok(_) => (a.ok.clone(), false),
                    Err(e) => (refusal(&a, e), true),
                });
                // A fake or slow store may not bump: read again so the page shows the result.
                p.seen = None;
                p.sync(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn document(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let menu = Menu::new().item(
            "source",
            if self.source {
                "看渲染"
            } else {
                "看源码"
            },
            Some('s'),
        );
        let body = if self.source {
            div()
                .font_family("monospace")
                .text_sm()
                .child(SharedString::from(self.shown.clone()))
                .into_any_element()
        } else {
            TextView::new(&self.doc).selectable(true).into_any_element()
        };
        div()
            .id("plan-doc")
            .test_support()
            .aria_label("计划正文")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p_5()
            .child(body)
            .captain_menu(
                std::rc::Rc::new(menu),
                std::rc::Rc::new(move |_, _, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.source = !p.source;
                        p.highlights_stale = true;
                        cx.notify();
                    });
                }),
            )
    }
}

impl Render for PlanPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.paint_highlights(cx);
        v_flex()
            .id("plan-page")
            .size_full()
            .children(self.bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.document(cx)),
            )
    }
}
