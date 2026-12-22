//! The conversation as the panel reads it from `captain.history`, each message laid out.

use captain_client::CallOptions;
use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity};
use serde_json::json;
use std::time::Duration;

use super::super::chat::{self, Line, Who};
use super::super::links::Links;
use super::super::refs::Known;
use super::super::{attach, rich};
use super::CaptainPanel;

impl CaptainPanel {
    /// Reads the conversation again when Captain's events moved since the last read.
    pub(in super::super) fn sync_chat(&mut self, cx: &mut Context<Self>) {
        let at = self.store.read(cx).data().news("captain");
        // A fake store (tests, driver scripts) is read only once Captain has news: other pages'
        // tests count the calls their page makes.
        if self.chat_at == Some(at) || (at == 0 && !self.store.read(cx).is_live()) {
            return;
        }
        self.chat_at = Some(at);
        // One read at a time: two in flight could land out of order, and an older page without
        // Captain's newest reply then replaced the newer one until the next news (#844). A read
        // that ends sees `chat_at` moved and reads again.
        if self.chat_reading.is_some() {
            return;
        }
        self.chat_reading = Some(at);
        self.links.read_prs(&self.store, cx);
        let params = json!({"limit": 100});
        let task =
            self.store
                .read(cx)
                .call("captain.history", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.chat_reading = None;
                // News arrived during the read: this page may predate it.
                if this.chat_at != Some(at) {
                    this.chat_at = None;
                    this.sync_chat(cx);
                }
                // A failed read keeps the last conversation: the terminal view has it all anyway.
                let Ok(page) = reply else {
                    return super::super::read_again::read_chat_again(at, cx);
                };
                let before = this.chat.len();
                this.step = chat::last_step(&page);
                let mut old = std::collections::VecDeque::from(std::mem::take(&mut this.chat));
                // Unchanged messages keep their laid-out Markdown: new states start empty, and a
                // list of empty states scrolled "to the bottom" ended up at the top.
                for l in chat::lines(&page) {
                    // The oldest ones leave a full page as new ones come.
                    let had = old.iter().position(|(o, _)| o.same_message(&l));
                    let md = match had.and_then(|at| old.drain(..=at).next_back()) {
                        Some((_, md)) => md,
                        None => this
                            .arrived(&l)
                            .unwrap_or_else(|| markdown(&l.text, &this.links.known, cx)),
                    };
                    this.chat.push((l, md));
                }
                this.made.read(&page);
                this.sync_made(cx);
                this.desk.read(page);
                this.rows = None;
                this.sync_links(cx);
                // Captain answered even if it never reported working.
                if this.chat.len() > before
                    && this.chat.last().is_some_and(|(l, _)| l.who == Who::Captain)
                {
                    this.sent_at = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A message on its way that the history now has as `line`: its Markdown is laid out already.
    /// Captain takes messages in order, so one sent before it that is not there never will be.
    fn arrived(&mut self, line: &Line) -> Option<Entity<TextViewState>> {
        let at = self.pending.iter().position(|(p, _)| p.same_words(line))?;
        self.pending.drain(..=at).next_back().map(|(_, md)| md)
    }

    pub(in super::super) fn links(&mut self) -> &mut Links {
        &mut self.links
    }

    /// Links in the messages follow the tasks and addresses known now: a task made after a
    /// message, or loaded after it, still links there.
    pub(in super::super) fn sync_links(&mut self, cx: &mut Context<Self>) {
        let shown = || self.chat.iter().chain(&self.pending);
        let texts = || shown().map(|(l, _)| l.text.as_str());
        self.links.read_files(texts(), cx);
        if !self.links.sync(&self.store, texts(), cx) {
            return;
        }
        for (line, md) in shown() {
            let text = rich::sanitize(&attach::pictures(&line.text).0, &self.links.known);
            md.update(cx, |md, cx| md.set_text(&text, cx));
        }
    }
}

/// The Markdown of a message's words; the images it ends with are `bubbles`' own. Re-renders the
/// panel as it finishes laying out, so following the newest message reaches the real end.
pub(super) fn markdown(
    text: &str,
    known: &Known,
    cx: &mut Context<CaptainPanel>,
) -> Entity<TextViewState> {
    let text = &attach::pictures(text).0;
    let md = cx.new(|cx| TextViewState::markdown(&rich::sanitize(text, known), cx));
    cx.observe(&md, |_, _, cx| cx.notify()).detach();
    if rich::has_image(text) {
        // gpui-kit keeps a block's first measured height; an image that loads later stayed cut
        // in half with everything after it hidden (Mac mini 12/21). Measure again as it loads.
        let weak = md.downgrade();
        cx.spawn(async move |_, cx| {
            for ms in [100, 400, 1200, 3000] {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                let Some(md) = weak.upgrade() else { return };
                md.update(cx, TextViewState::invalidate_inline_layout);
            }
        })
        .detach();
    }
    md
}
