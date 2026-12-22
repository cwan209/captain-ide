//! The reactions in the Captain panel: which message carries which, and the click on one.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{Context, Window};

use super::super::bubbles::{Marks, OnMark};
use super::super::chat::{self, Line};
use super::super::list::{self, Row};
use super::super::{marks, quote};
use super::CaptainPanel;

impl CaptainPanel {
    /// The messages with the marks on them; a message that became one leaves the list.
    pub(super) fn rows(&mut self, cx: &Context<Self>) -> Rc<[Row]> {
        if let Some(rows) = &self.rows {
            return Rc::clone(rows);
        }
        let shown: Vec<_> = self.chat.iter().chain(&self.pending).collect();
        let lines: Vec<&Line> = shown.iter().map(|(l, _)| l).collect();
        let on = marks::placed(&lines, quote::quote);
        let mut marked: HashMap<usize, Vec<&'static str>> = HashMap::new();
        for (to, mark) in on.values() {
            marked.entry(*to).or_default().push(mark);
        }
        let working = chat::thinking(self.store.read(cx).data(), false);
        let messages = shown
            .iter()
            .enumerate()
            .filter(|(i, _)| !on.contains_key(i));
        let rows = list::rows(messages.map(|(i, (line, md))| {
            let has = marked.get(&i).map_or(&[][..], Vec::as_slice);
            let mut given: Vec<_> = marks::GIVEN
                .into_iter()
                .filter(|m| has.contains(m))
                .collect();
            if given.is_empty() && self.desk.sees(line, working) {
                given.push(marks::EYES);
            }
            (line.clone(), md.clone(), given)
        }));
        self.rows = Some(Rc::clone(&rows));
        rows
    }

    pub(super) fn on_marks(&self, cx: &Context<Self>) -> Marks {
        Marks::new(Self::on_mark(cx), quote::on_quote(&self.quote, &self.input))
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
        // The message may be far up, and nothing new shows at the end: the list stays there.
        self.send_text(text, window, cx);
    }
}
