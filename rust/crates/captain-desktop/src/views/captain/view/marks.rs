//! The reactions in the Captain panel: which message carries which, and the click on one.

use std::sync::Arc;

use gpui_kit::component::text::TextViewState;
use gpui_kit::{Context, Entity, Window};

use super::super::bubbles::{Marks, OnMark};
use super::super::chat::{self, Line};
use super::super::{marks, quote};
use super::CaptainPanel;

impl CaptainPanel {
    /// The marks on the messages in `shown`; a message that became one leaves the list.
    pub(super) fn take_marks(
        &self,
        shown: &mut Vec<&(Line, Entity<TextViewState>)>,
        cx: &Context<Self>,
    ) -> Marks {
        let lines: Vec<&Line> = shown.iter().map(|(l, _)| l).collect();
        let on = marks::placed(&lines, quote::quote);
        let working = chat::thinking(self.store.read(cx).data(), false);
        let mut out = Marks::new(Self::on_mark(cx), quote::on_quote(&self.quote, &self.input));
        let mut left = Vec::new();
        for (i, message) in shown.iter().enumerate() {
            if on.contains_key(&i) {
                continue;
            }
            let mut given: Vec<_> = marks::GIVEN
                .into_iter()
                .filter(|m| on.values().any(|to| *to == (i, *m)))
                .collect();
            if given.is_empty() && self.desk.sees(&message.0, working) {
                given.push(marks::EYES);
            }
            out.on.push(given);
            left.push(*message);
        }
        *shown = left;
        out
    }

    fn on_mark(cx: &Context<Self>) -> OnMark {
        let me = cx.weak_entity();
        Arc::new(move |line, mark, window, cx| {
            let _ = me.update(cx, |this, cx| this.mark(line, mark, window, cx));
        })
    }

    /// Puts the mark on Captain's message, or takes the one it has back.
    fn mark(
        &mut self,
        line: &Line,
        mark: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(quote) = quote::quote(line) else {
            return;
        };
        let text = quote::message(Some(&quote), mark);
        let given = {
            let lines: Vec<&Line> = self
                .chat
                .iter()
                .chain(&self.pending)
                .map(|(l, _)| l)
                .collect();
            marks::placed(&lines, quote::quote)
                .values()
                .any(|(to, m)| lines[*to] == line && *m == mark)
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
