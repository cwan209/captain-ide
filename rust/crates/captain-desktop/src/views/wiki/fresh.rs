//! Keeps the wiki page in step while it is open: agents and other windows write pages too, and the
//! daemon has no topic that says so. Only what changed is drawn again, so the text being read
//! keeps its place and its selection.

use std::time::Duration;

use captain_client::CallOptions;
use captain_protocol::CaptainError;
use gpui_kit::{Context, Task};
use serde_json::{Value, json};

use super::model::{list_call, list_items, search_items, shown};
use super::view::WikiView;
use crate::app::nav;
use crate::app::routes::Route;

const EVERY: Duration = Duration::from_secs(4);

impl WikiView {
    pub(super) fn watch(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                let Ok(()) = this.update(cx, Self::look) else {
                    return;
                };
            }
        })
    }

    /// Kept pages live on out of sight: only the one on screen asks.
    fn on_screen(&self, cx: &Context<Self>) -> bool {
        matches!(nav::navigator(cx).read(cx).current(), Route::Wiki { slug } if *slug == self.slug)
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        if !self.on_screen(cx) {
            return;
        }
        let query = self.query.clone();
        let call = list_call(&query, None);
        let searching = call.method == "wiki.search";
        Self::ask(call.method, &call.params, cx, move |this, v, cx| {
            let items = if searching {
                search_items(v)
            } else {
                list_items(v)
            }?;
            // Something else was searched meanwhile.
            if this.query == query && this.items != items {
                this.items = items;
                cx.notify();
            }
            Ok(())
        });
        // An editor has its own check: a save says when the page has moved on.
        let Some(slug) = self.slug.clone().filter(|_| self.editing.is_none()) else {
            return;
        };
        Self::ask("wiki.show", &json!({"id": slug}), cx, move |this, v, cx| {
            let s = shown(v)?;
            if this.editing.is_none() && this.shown.as_ref() != Some(&s) {
                if this.shown.as_ref().is_some_and(|old| old.page == s.page) {
                    this.shown = Some(s);
                } else {
                    this.show(&slug, s, cx);
                }
                cx.notify();
            }
            Ok(())
        });
    }

    /// Nobody asked for this look, so a failure is not shown: the next look comes soon.
    fn ask(
        method: &'static str,
        params: &Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) -> Result<(), CaptainError> + 'static,
    ) {
        let task = nav::store(cx)
            .read(cx)
            .call(method, params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let Ok(v) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| done(this, v, cx));
        })
        .detach();
    }
}
