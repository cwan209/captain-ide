//! One Markdown text, drawn: tables, code in colour, diagrams, pictures that are on this Mac. It
//! fills the space it is given and scrolls there, laying out only what is on screen.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::{TextView, TextViewState, TextViewStyle, editor_host::RenderContext};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, ImageCacheError, ImageSource, Pixels, Resource, ScrollEvent, SharedString,
    SharedUri, StyleRefinement, Subscription, Task, TestSupportExt as _, Window, div, px,
};

use super::file::picture;
use super::text::{Prepared, prepare};
use crate::tf;
use crate::ui::diagram::with_diagrams;
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts, paths};

/// Longer lines are hard to read; a wide window leaves the rest empty.
const WIDEST: f32 = 820.;
const MARGIN: f32 = 32.;

#[allow(missing_debug_implementations)] // holds entities
pub struct Doc {
    text: Entity<TextViewState>,
    headings: HashMap<String, usize>,
    /// The folder of the text: its links and pictures start there.
    base: Option<PathBuf>,
    pictures: Pictures,
    /// A line of the source to go to once the text is laid out.
    line: Option<u32>,
    /// Why the link clicked last did not open, or where it opened.
    notice: Option<(SharedString, Tone)>,
    /// Replaced, and so dropped, by a newer text.
    /// Waits for a long text to be parsed.
    parsed: Option<Subscription>,
    #[allow(dead_code)] // held, not read
    preparing: Task<()>,
}

/// Addresses looked up once: the text asks on every frame.
type Pictures = Arc<Mutex<HashMap<SharedUri, Option<PathBuf>>>>;

impl Doc {
    pub fn new(source: String, base: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            text: cx.new(|cx| TextViewState::markdown("", cx)),
            headings: HashMap::new(),
            base,
            pictures: Pictures::default(),
            line: None,
            notice: None,
            parsed: None,
            preparing: Task::ready(()),
        };
        this.set(source, cx);
        this
    }

    /// Shows a newer text in place: the page stays where it was scrolled to.
    pub fn set(&mut self, source: String, cx: &mut Context<Self>) {
        let prepared = cx.background_spawn(async move { prepare(&source) });
        self.preparing = cx.spawn(async move |this, cx| {
            let Prepared { text, headings } = prepared.await;
            let _ = this.update(cx, |this, cx| {
                this.headings = headings;
                this.pictures = Pictures::default();
                this.text.update(cx, |s, cx| s.set_text(&text, cx));
                this.go_to_line(cx);
                cx.notify();
            });
        });
    }

    /// The folder of the text, when it is known only later.
    pub fn set_base(&mut self, base: Option<PathBuf>, cx: &mut Context<Self>) {
        self.base = base;
        self.pictures = Pictures::default();
        cx.notify();
    }

    fn follow(&mut self, url: &str, cx: &mut Context<Self>) {
        self.notice = None;
        cx.notify();
        if let Some(name) = url.strip_prefix('#') {
            self.go_to(name, cx);
            return;
        }
        // `other.md#part` opens the file; `#L12` is a line, which `from_uri` reads.
        let file = match url.split_once('#') {
            Some((file, part)) if !url.contains("://") && !part.starts_with('L') => file,
            _ => url,
        };
        let Some(target) = paths::from_uri(file) else {
            let why = tf!(
                "只能打开网页和文件，这个不行：{url}",
                "Only web pages and files open, not {url}"
            );
            self.notice = Some((why.into(), Tone::NeedsYou));
            return;
        };
        let opened = open_path::open(target, self.base.clone().into_iter().collect(), cx);
        cx.spawn(async move |this, cx| {
            let Some((text, tone)) = opened.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.notice = Some((text.into(), tone));
                cx.notify();
            });
        })
        .detach();
    }

    /// Scrolls to the heading a `#name` link means.
    fn go_to(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = paths::percent_decode(name).unwrap_or_else(|| name.to_owned());
        let at = self.headings.get(&name.to_lowercase()).copied();
        let done = at.is_some_and(|at| self.reveal(at, cx));
        if !done {
            let why = tf!(
                "这个文件里没有「{name}」",
                "No section \"{name}\" in this file"
            );
            self.notice = Some((why.into(), Tone::NeedsYou));
        }
    }

    /// Goes to a line of the file, now or once the text is there: `prepare` adds no line.
    pub fn show_line(&mut self, line: u32, cx: &mut Context<Self>) {
        self.line = Some(line);
        self.go_to_line(cx);
    }

    fn go_to_line(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.line else {
            return;
        };
        let text = self.text.read(cx);
        // A long text is parsed in the background: until then the old one is laid out.
        if text.is_parsing() {
            let parsed = self.text.clone();
            self.parsed = Some(cx.observe(&parsed, |this, _, cx| this.go_to_line(cx)));
            return;
        }
        let source = text.rendered_text().source().to_owned();
        if source.is_empty() {
            return;
        }
        self.line = None;
        self.parsed = None;
        let above = usize::try_from(line.saturating_sub(1)).unwrap_or(usize::MAX);
        let at = source.split_inclusive('\n').take(above).map(str::len).sum();
        self.reveal(at, cx);
    }

    /// Scrolls to the line of the text that starts at `at`; past an empty one, to the next words.
    fn reveal(&self, at: usize, cx: &mut Context<Self>) -> bool {
        self.text.update(cx, |s, cx| {
            let text = s.rendered_text();
            let Some(rest) = text.source().get(at..) else {
                return false;
            };
            let at = at + rest.len() - rest.trim_start().len();
            let line = rest.trim_start().lines().next().map_or(0, str::len);
            text.range_for_source(at..at + line)
                .is_some_and(|r| s.reveal_range(r, cx).is_ok())
        })
    }

    /// Pictures come from files on this Mac only. The view asks nobody else once it has this.
    fn image_source(&self) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
        let (known, base) = (Arc::clone(&self.pictures), self.base.clone());
        move |uri| {
            let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
            let file = known
                .entry(uri.clone())
                .or_insert_with(|| picture(uri.as_ref(), base.as_deref()));
            match file {
                Some(p) => ImageSource::Resource(Resource::Path(p.clone().into())),
                None => ImageSource::Custom(Arc::new(|_, _| {
                    Some(Err(ImageCacheError::Asset("not on this Mac".into())))
                })),
            }
        }
    }
}

/// Links are blue: the theme gives them the text's colour.
fn style(cx: &App) -> TextViewStyle {
    RenderContext::from_app(cx)
        .style()
        .clone()
        .with_link(Tone::Series(0).hsla(cx))
        .with_table_head(StyleRefinement::default().text_color(Tone::Text.hsla(cx)))
        .with_blockquote_style(StyleRefinement::default().border_color(Tone::Muted.hsla(cx)))
}

impl Render for Doc {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let text = TextView::new(&self.text)
            .style(style(cx))
            .markdown_extensions(with_diagrams(MarkdownExtensions::default().frontmatter()))
            .image_source(self.image_source())
            .selectable(true)
            .scrollable(true)
            .on_link_click(move |url, _, _, cx| {
                let _ = this.update(cx, |this, cx| this.follow(url, cx));
            })
            // The words of a link are the agent's; this is where it goes.
            .link_tooltip(|url, window, cx| parts::whole(url.clone())(window, cx));
        v_flex()
            .size_full()
            .children(self.notice.clone().map(|(text, tone)| {
                div()
                    .id("reader-notice")
                    .test_support()
                    .aria_label(text.clone())
                    .px(px(MARGIN))
                    .py_1()
                    .text_sm()
                    .text_color(tone.hsla(cx))
                    .child(text)
            }))
            .child(
                div()
                    .id("reader-text")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    // Beside the column too, where the pointer often rests in a wide window.
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                        let list = this.text.read(cx).list_state().clone();
                        if !list.viewport_bounds().contains(&ev.position) {
                            list.scroll_by(-ev.delta.pixel_delta(window.line_height()).y);
                            this.text.update(cx, |_, cx| cx.notify());
                        }
                    }))
                    .child(
                        div()
                            .h_full()
                            .w_full()
                            .max_w(Pixels::from(WIDEST))
                            .child(text.px(px(MARGIN)).pt_2()),
                    ),
            )
    }
}
