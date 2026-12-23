//! The tray's last line: how many finished PRs wait for the person. One opens its task, several
//! unfold into their names. See [`super::to_review`].

use captain_client::CallOptions;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, TestSupportExt as _, Window, div};
use serde_json::json;

use super::to_review;
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::tf;
use crate::ui::tone::Tone;
use crate::views::task::prs::{self, Pr};

#[allow(missing_debug_implementations)] // holds entities
pub struct ReviewLine {
    store: Entity<Store>,
    prs: Vec<Pr>,
    /// The news it has read up to.
    at: Option<u64>,
    /// Counts the reads: only the newest one's answer is shown.
    reads: usize,
    unfolded: bool,
}

impl ReviewLine {
    #[must_use]
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            store: nav::store(cx),
            prs: Vec::new(),
            at: None,
            reads: 0,
            unfolded: false,
        }
    }

    /// Reads again if something about PRs happened. Called while the tray shows: it costs a call
    /// for each tree with a PR.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let data = self.store.read(cx).data();
        // An artifact's events are of the entity "task", so they are known by their type.
        let kinds = ["source", "subscription", "ask", "artifact.added"];
        let news = kinds.into_iter().map(|kind| data.news(kind)).sum();
        if self.at.replace(news) == Some(news) {
            return;
        }
        self.reads += 1;
        let read = self.reads;
        let opts = CallOptions::default();
        let store = self.store.read(cx);
        let all = store.call("artifact.list", &json!({"kind": "pr"}), &opts, cx);
        cx.spawn(async move |this, cx| {
            // What is up stays up when the daemon does not answer.
            let Ok(all) = all.await else { return };
            let trees = this.update(cx, |this, cx| {
                to_review::trees(this.store.read(cx).data(), &all)
            });
            let mut found = Vec::new();
            for tree in trees.unwrap_or_default() {
                let c = prs::fetch(&tree);
                let got = this.update(cx, |this, cx| {
                    this.store.read(cx).call(c.method, &c.params, &opts, cx)
                });
                let Ok(got) = got else { return };
                if let Ok(v) = got.await {
                    found.extend(to_review::open_ones(&v));
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.reads == read && this.prs != found {
                    this.prs = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for ReviewLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = to_review::ready(self.store.read(cx).data(), &self.prs);
        let rows: Vec<(String, String)> = ready
            .iter()
            .map(|p| (to_review::name(p), p.task_id.clone()))
            .collect();
        let line = match rows.as_slice() {
            [] => return div(),
            [(name, _)] => tf!("1 个 PR 等你看：{name}", "1 PR to review: {name}"),
            _ => {
                let (n, sign) = (rows.len(), if self.unfolded { "▴" } else { "▾" });
                tf!("{n} 个 PR 等你看 {sign}", "{n} PRs to review {sign}")
            }
        };
        let only = (rows.len() == 1).then(|| rows[0].1.clone());
        let shown = if self.unfolded && only.is_none() {
            rows
        } else {
            Vec::new()
        };
        let quiet = |id: SharedString, text: String| {
            div()
                .id(id)
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .cursor_pointer()
                .whitespace_normal()
                .hover(|d| d.text_color(Tone::Text.hsla(cx)))
                .child(text)
        };
        let head = quiet("prs-to-review".into(), line);
        let rows: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(i, (name, task))| {
                quiet(format!("pr-to-review-{i}").into(), name)
                    .pl_3()
                    .on_click(move |_, _, cx| nav::go(Route::task(task.clone()), cx))
            })
            .collect();
        v_flex()
            .px_4()
            .pt_3()
            .gap_1()
            .text_sm()
            .text_color(Tone::Muted.hsla(cx))
            .child(head.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(task) = &only {
                    nav::go(Route::task(task.clone()), cx);
                } else {
                    this.unfolded = !this.unfolded;
                    cx.notify();
                }
            })))
            .children(rows)
    }
}
