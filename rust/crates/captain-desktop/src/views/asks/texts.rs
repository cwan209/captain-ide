//! The Markdown on the cards: what agents and the verifier write has backticks, lists and bold,
//! and showed as typed (Mac mini 12/22). Each text keeps its laid-out state while a card shows it.
//! A permission is never drawn this way: `*`, `_` or a link in a command would show something
//! other than what runs.

use std::collections::HashMap;

use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, base::text::TextView};

use super::view::Cards;
use crate::views::captain::refs::Known;
use crate::views::captain::rich;

#[derive(Default)]
#[allow(missing_debug_implementations)] // holds entities
pub struct Texts {
    /// By the text itself; `true` when drawn since the last [`Texts::sweep`].
    seen: HashMap<String, (Entity<TextViewState>, bool)>,
}

impl Texts {
    pub fn markdown(&mut self, text: &str, cx: &mut Context<Cards>) -> TextView {
        let entry = self.seen.entry(text.to_owned()).or_insert_with(|| {
            // An agent's text must not make the app fetch a picture.
            let words = rich::sanitize(text, &Known::default()).replace("![", "!\\[");
            let state = cx.new(|cx| TextViewState::markdown(&words, cx));
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            (state, true)
        });
        entry.1 = true;
        TextView::new(&entry.0)
            .style(crate::ui::markdown::style(cx))
            .markdown_extensions(rich::extensions())
            .image_source(rich::image_source)
            // As in Captain's chat: a task, the web or a file, nothing else.
            .on_link_click({
                let cards = cx.entity().downgrade();
                move |url, ev, _, cx| {
                    if !ev.is_right_click() {
                        let _ = cards.update(cx, |_, cx| Cards::open_link(url, cx));
                    }
                }
            })
    }

    /// Drops the texts no card drew since the last call.
    pub fn sweep(&mut self) {
        self.seen.retain(|_, (_, drawn)| std::mem::take(drawn));
    }
}
