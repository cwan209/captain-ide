//! 👍 and 👁 in the Captain panel: which message carries which, and the click on 👍.

use std::sync::Arc;

use gpui_kit::component::text::TextViewState;
use gpui_kit::{Context, Entity, Window};

use super::super::bubbles::Marks;
use super::super::chat::{self, Line};
use super::super::{marks, quote};
use super::CaptainPanel;

impl CaptainPanel {
    /// The marks on the messages in `shown`; a thumbs-up that became one leaves the list.
    pub(super) fn take_marks(
        &self,
        shown: &mut Vec<&(Line, Entity<TextViewState>)>,
        cx: &Context<Self>,
    ) -> Marks {
        let lines: Vec<&Line> = shown.iter().map(|(l, _)| l).collect();
        let on = marks::thumbs(&lines, quote::quote);
        let working = chat::thinking(self.store.read(cx).data(), false);
        let mut out = Marks::new(
            Self::on_thumb(cx),
            quote::on_quote(&self.quote, &self.input),
        );
        let mut left = Vec::new();
        for (i, message) in shown.iter().enumerate() {
            if on.contains_key(&i) {
                continue;
            }
            if on.values().any(|to| *to == i) {
                out.thumbs.insert(left.len());
            } else if working
                && message.0.who == chat::Who::You
                && self.seen.contains(&message.0.turn)
            {
                out.seen.insert(left.len());
            }
            left.push(*message);
        }
        *shown = left;
        out
    }

    fn on_thumb(cx: &Context<Self>) -> quote::OnQuote {
        let me = cx.weak_entity();
        Arc::new(move |line, window, cx| {
            let _ = me.update(cx, |this, cx| this.thumb(line, window, cx));
        })
    }

    /// Gives Captain's message a thumbs-up, or takes the one it has back.
    fn thumb(&mut self, line: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let Some(quote) = quote::quote(line) else {
            return;
        };
        let text = quote::message(Some(&quote), marks::THUMB);
        let given = {
            let lines: Vec<&Line> = self
                .chat
                .iter()
                .chain(&self.pending)
                .map(|(l, _)| l)
                .collect();
            marks::thumbs(&lines, quote::quote)
                .values()
                .any(|to| lines[*to] == line)
        };
        if given {
            self.recall(text, window, cx);
            return;
        }
        // The message may be far up, and nothing new shows at the end.
        let follow = self.follow;
        self.send_text(text, window, cx);
        self.follow = follow;
    }
}
