//! An article's text. An agent wrote it: a link opens a task, a web page or a file and nothing
//! else, and a picture is read from this Mac or is a link.

use std::path::PathBuf;

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, StyleRefinement, rems};

use crate::ui::diagram::with_diagrams;
use crate::ui::parts;
use crate::ui::pictures;
use crate::views::captain::links;
use crate::views::reader::doc::{Looked, on_this_mac};

#[derive(Debug)]
pub struct Text {
    state: Entity<TextViewState>,
    /// The folder of the file it is from: its links and pictures start there.
    base: Option<PathBuf>,
    looked: Looked,
}

impl Text {
    /// `text` as `reader::text::prepare` makes it.
    pub fn new(text: &str, base: Option<PathBuf>, cx: &mut App) -> Self {
        let state = cx.new(|cx| TextViewState::markdown(text, cx));
        pictures::hold(&state, cx);
        Self {
            state,
            base,
            looked: Looked::default(),
        }
    }

    #[must_use]
    pub fn draw(&self, cx: &App) -> TextView {
        let style = crate::ui::markdown::style(cx).with_heading(|level| {
            let size = match level {
                1 => 1.25,
                2 => 1.125,
                _ => 1.,
            };
            StyleRefinement::default().text_size(rems(size))
        });
        let base = self.base.clone();
        let source = on_this_mac(&self.looked, self.base.clone());
        TextView::new(&self.state)
            .style(style)
            .markdown_extensions(with_diagrams(MarkdownExtensions::default().frontmatter()))
            .image_source(pictures::own(self.state.entity_id(), source, cx))
            .on_link_click(move |url, ev, _, cx| {
                if !ev.is_right_click() {
                    links::follow(url, base.clone(), cx);
                }
            })
            // The words of a link are the agent's; this is where it goes.
            .link_tooltip(|url, window, cx| parts::whole(url.clone())(window, cx))
    }
}
