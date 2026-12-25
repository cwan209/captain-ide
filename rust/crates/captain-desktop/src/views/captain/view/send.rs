//! What the person sends to Captain, and what of it comes back into the input box.

use captain_client::CallOptions;
use gpui_kit::{Context, ExternalPaths, Window};
use serde_json::json;
use std::time::Instant;

use super::super::chat::{self, Line, Sent, Who};
use super::super::{marks, picker, recall, trust};
use super::history::markdown;
use super::{CaptainPanel, SENT_GRACE, captain_run};
use crate::t;
use crate::views::failed;

impl CaptainPanel {
    /// Takes the message back from Captain and puts its text in the input box, in front of what
    /// the person has typed since.
    pub(super) fn recall(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.recalling.is_some() {
            return;
        }
        self.recalling = Some(text.clone());
        cx.notify();
        let task = self.store.read(cx).call(
            "captain.recall",
            &json!({"text": text}),
            &CallOptions::default(),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.recalling = None;
                this.notice = match reply {
                    Ok(_) => {
                        this.sent_at = None;
                        this.drop_pending(&text);
                        this.put_back(&text, window, cx);
                        None
                    }
                    Err(e) => Some((failed(t!("撤回", "Take back"), &e), true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The newest message on its way with these words is not going to arrive.
    fn drop_pending(&mut self, text: &str) {
        if let Some(at) = self.pending.iter().rposition(|(p, _)| p.text == text) {
            self.pending.remove(at);
            self.rows = None;
        }
    }

    /// Images wait at the input box, so it comes back if the terminal hid it.
    pub(super) fn drop_files(
        &mut self,
        files: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tray.update(cx, |t, cx| t.add_files(files.paths(), cx));
        self.show(false, window, cx);
    }

    /// A message back in the box, its images too.
    fn put_back(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        if marks::given(message).is_some() {
            return; // a click, not words
        }
        self.fill(message, window, cx);
        // Not into a box the terminal has hidden meanwhile.
        self.focus(window, cx);
    }

    /// The same for a message that could not be sent, behind those that came back before it.
    fn put_back_in_order(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if marks::given(text).is_some() {
            return; // a click, not words
        }
        let typed = self.input.read(cx).value();
        let earlier = std::mem::take(&mut self.not_sent);
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.put_back(text, window, cx);
        // Without its quote and images, which wait beside the box.
        let words = self.input.read(cx).value();
        let (value, unsent) = recall::not_sent_in_box(&words, &earlier, &typed);
        value[..unsent].clone_into(&mut self.not_sent);
        self.set_box(&value, window, cx);
    }

    /// Puts a message, as it is sent, in the box: its quote, words and images.
    pub(super) fn fill(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        if message.is_empty() {
            return;
        }
        let message = self.quote.update(cx, |q, cx| q.put_back(message, cx));
        let text = self.tray.update(cx, |t, cx| t.put_back(message, cx));
        let value = recall::back_in_box(&text, &self.input.read(cx).value());
        self.set_box(&value, window, cx);
    }

    fn set_box(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            let end = value.len();
            s.set_value(picker::content(value), window, cx);
            // Setting it puts the cursor in front.
            s.set_selections(vec![(end..end, false)], cx);
        });
    }

    /// The box's message, written down as it would be sent.
    pub(super) fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let with_images = self.tray.read(cx).message(&text);
        let whole = self.quote.read(cx).message(&with_images);
        self.draft.keep(whole.into(), cx);
    }

    /// The input box's message, whole, into Captain's terminal as the person's own words.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        let Some(text) = self.tray.update(cx, |t, cx| t.take(&text, cx)) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let text = self.quote.update(cx, |q, cx| q.take(&text, cx));
        self.not_sent.clear();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.send_text(&text, window, cx);
        self.list.to_end(cx);
    }

    pub(super) fn send_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = chat::plain(text);
        // A live Captain gets the words in its terminal; with none, captain.send starts one.
        let d = self.store.read(cx).data();
        let (method, params) = trust::route(d, captain_run(d), &text);
        self.sent_at = Some(Instant::now());
        self.desk.sent();
        let line = Line {
            who: Who::You,
            text: text.clone(),
            at: None,
            sent: Sent::Plain,
            turn: String::new(),
        };
        let md = markdown(&line.text, &self.links.known, cx);
        self.pending.push((line, md));
        self.rows = None;
        // Clears the thinking bubble of a Captain that never reports working.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SENT_GRACE).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        let task = self
            .store
            .read(cx)
            .call(method, &params, &CallOptions::default(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if reply.is_err() {
                    this.sent_at = None;
                    this.drop_pending(&text);
                    // Not lost: an image is more work to find again than to resend.
                    this.put_back_in_order(&text, window, cx);
                }
                this.notice = reply
                    .err()
                    .map(|e| (failed(t!("发给 Quoll", "Send to Quoll"), &e), true));
                cx.notify();
            });
        })
        .detach();
    }
}
