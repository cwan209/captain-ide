//! The reactions in the Captain panel: which message carries which, and the click on one.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use captain_client::CallOptions;
use gpui_kit::{Context, Window};
use serde_json::{Value, json};

use super::super::bubbles::{Marks, OnMark};
use super::super::chat::{self, Line, Who};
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
        let done = self
            .made
            .done(&lines, &on, &self.store.read(cx).data().nodes);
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
            // The strongest one alone: done and 👍 both say it was seen.
            if done.contains(&i) {
                given = vec![marks::DONE];
            } else if given.is_empty()
                && (has.contains(&marks::EYES) || self.desk.sees(line, working))
            {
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

    /// The task list leaves archived tasks out, and what they were for stays done.
    pub(super) fn sync_made(&mut self, cx: &mut Context<Self>) {
        let left = self.made.left(&self.store.read(cx).data().nodes);
        for id in left {
            let task = self.store.read(cx).call(
                "task.get",
                &json!({ "id": id }),
                &CallOptions::default(),
                cx,
            );
            cx.spawn(async move |this, cx| {
                // One that was deleted has no state, and its message no ✅.
                let Ok(reply) = task.await else { return };
                let intent = reply.pointer("/task/intent").and_then(Value::as_str);
                let intent = intent.map(str::to_owned);
                let _ = this.update(cx, |this, cx| {
                    this.made.told(id, intent);
                    this.rows = None;
                    cx.notify();
                });
            })
            .detach();
        }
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
        let lines: Vec<&Line> = self
            .chat
            .iter()
            .chain(&self.pending)
            .map(|(l, _)| l)
            .collect();
        let given = marks::placed(&lines, quote::quote)
            .into_iter()
            .find(|(_, (to, m))| lines[*to] == line && *m == mark)
            .map(|(at, _)| lines[at].text.clone());
        if let Some(text) = given {
            self.recall(text, window, cx);
            return;
        }
        let newer = lines.iter().rev().take_while(|l| **l != line);
        let newer = newer
            .filter(|l| l.who == Who::Captain && quote::quote(l).as_ref() == Some(&quote))
            .count();
        let text = quote::message(Some(&marks::about(&quote, newer)), mark);
        // The message may be far up, and nothing new shows at the end: the list stays there.
        self.send_text(&text, window, cx);
    }
}
