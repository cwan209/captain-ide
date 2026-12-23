//! One Markdown text, drawn: tables, code in colour, diagrams, pictures that are on this Mac. It
//! fills the space it is given and scrolls there, laying out only what is on screen.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::{CaretAffinity, TextView, TextViewState, TextViewStyle};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, ImageCacheError, ImageSource, ListOffset, Resource, ScrollEvent, SharedString,
    SharedUri, StyleRefinement, Subscription, Task, TestSupportExt as _, Window, div, px, rems,
};

use super::file::picture;
use super::text::{Prepared, prepare};
use crate::ui::diagram::with_diagrams;
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts, paths, pictures};
use crate::{t, tf};

/// Longer lines are hard to read; a wide window leaves the rest empty. In rems, so larger text gets
/// as many words on a line.
const WIDEST: f32 = 51.25;
/// Kept above a line or heading that was jumped to.
const ABOVE: f32 = 16.;
/// How many frames a jump may take: the rows on the way are measured first.
const JUMP_FRAMES: u8 = 60;
/// How long the word that a link opened stays; one that says why it did not stays longer.
pub(super) const NOTICE_FOR: Duration = Duration::from_secs(8);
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
    /// Where in the text a jump goes, until it is there, and the frames left for it.
    jump: Option<Jump>,
    /// Where the person was when a changed text came. The list starts over with a new number of
    /// blocks, so it goes back there one frame later.
    keep: Option<Keep>,
    /// No text has been laid out yet: a long one takes seconds to parse.
    loading: Option<Subscription>,
    /// Why the link clicked last did not open, or where it opened.
    notice: Option<(SharedString, Tone)>,
    /// Waits for a long text to be parsed.
    parsed: Option<Subscription>,
    /// Replaced, and so dropped, by a newer text.
    #[allow(dead_code)] // held, not read
    preparing: Task<()>,
}

#[derive(Clone, Copy)]
struct Jump {
    /// In the source of the text.
    at: usize,
    frames_left: u8,
    /// It was on screen a frame ago, so `reveal_range` has done its part.
    seen: bool,
}

#[derive(Clone, Copy)]
enum Keep {
    Parsing(ListOffset),
    LaidOut(ListOffset),
}

/// Addresses looked up once: the text asks on every frame.
type Pictures = Arc<Mutex<HashMap<SharedUri, Option<PathBuf>>>>;

impl Doc {
    pub fn new(source: String, base: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| TextViewState::markdown("", cx).hit_testable(true));
        let loading = cx.observe(&text, |this, text, cx| {
            let text = text.read(cx);
            if !text.is_parsing() && !text.rendered_text().source().is_empty() {
                this.loading = None;
                cx.notify();
            }
        });
        pictures::hold(&text, cx);
        let mut this = Self {
            text,
            headings: HashMap::new(),
            base,
            pictures: Pictures::default(),
            line: None,
            jump: None,
            keep: None,
            loading: (!source.is_empty()).then_some(loading),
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
                let place = this.text.read(cx).list_state().logical_scroll_top();
                this.keep = this.loading.is_none().then_some(Keep::Parsing(place));
                this.text.update(cx, |s, cx| s.set_text(&text, cx));
                this.go_to_line(cx);
                cx.notify();
            });
        });
    }

    /// The text went out of sight: it lets go of its pictures, which may be drawn again meanwhile.
    pub fn rest(&self, cx: &mut Context<Self>) {
        pictures::drop_read(self.text.entity_id(), cx);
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
            self.say(why, Tone::NeedsYou, cx);
            return;
        };
        let opened = open_path::open(target, self.base.clone().into_iter().collect(), cx);
        cx.spawn(async move |this, cx| {
            let Some((text, tone)) = opened.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.say(text, tone, cx);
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
            self.say(why, Tone::NeedsYou, cx);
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
    fn reveal(&mut self, at: usize, cx: &mut Context<Self>) -> bool {
        let to = self.text.update(cx, |s, cx| {
            let text = s.rendered_text();
            let rest = text.source().get(at..)?;
            let at = at + rest.len() - rest.trim_start().len();
            let line = rest.trim_start().lines().next().map_or(0, str::len);
            let range = text.range_for_source(at..at + line)?;
            s.reveal_range(range, cx).is_ok().then_some(at)
        });
        self.jump = to.map(|at| Jump {
            at,
            frames_left: JUMP_FRAMES,
            seen: false,
        });
        cx.notify();
        to.is_some()
    }

    /// `reveal_range` stops as soon as the line shows, at the bottom edge when it comes from above,
    /// with what belongs to it out of sight. Moves it to the top once it has been painted.
    fn finish_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jump) = self.jump else {
            return;
        };
        let text = self.text.read(cx);
        let list = text.list_state();
        let view = list.viewport_bounds();
        let line = text
            .bounds_for_source_offset(jump.at, CaretAffinity::Downstream)
            // A caret has no width, so it intersects nothing.
            .filter(|l| l.top() < view.bottom() && l.bottom() > view.top());
        if let Some(line) = line.filter(|_| jump.seen) {
            list.scroll_by(line.top() - view.top() - px(ABOVE));
            self.jump = None;
            return;
        }
        self.jump = jump.frames_left.checked_sub(1).map(|frames_left| Jump {
            frames_left,
            seen: line.is_some(),
            ..jump
        });
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    fn keep_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx);
        match self.keep {
            Some(Keep::Parsing(place)) if !text.is_parsing() => {
                self.keep = Some(Keep::LaidOut(place));
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            }
            Some(Keep::LaidOut(place)) => {
                self.keep = None;
                let list = text.list_state();
                if place.item_ix < list.item_count() && self.jump.is_none() {
                    list.scroll_to(place);
                }
            }
            _ => {}
        }
    }

    /// Says how a link went; that it opened somewhere is news for a moment only.
    fn say(&mut self, text: String, tone: Tone, cx: &mut Context<Self>) {
        let text = SharedString::from(text);
        self.notice = Some((text.clone(), tone));
        cx.notify();
        if tone != Tone::Muted {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(t, _)| *t == text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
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
    crate::ui::markdown::style(cx)
        .with_link(Tone::Series(0).hsla(cx))
        .with_blockquote_style(StyleRefinement::default().border_color(Tone::Muted.hsla(cx)))
}

impl Render for Doc {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_place(window, cx);
        self.finish_jump(window, cx);
        let this = cx.entity().downgrade();
        let text = TextView::new(&self.text)
            .style(style(cx))
            .markdown_extensions(with_diagrams(MarkdownExtensions::default().frontmatter()))
            .image_source(pictures::own(
                self.text.entity_id(),
                self.image_source(),
                cx,
            ))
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
                    .relative()
                    .children(self.loading.is_some().then(|| {
                        div()
                            .id("reader-loading")
                            .test_support()
                            .absolute()
                            .inset_0()
                            .p_6()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(t!("读取中…", "Loading…"))
                    }))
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
                            .max_w(rems(WIDEST))
                            .child(text.px(px(MARGIN)).pt_2()),
                    ),
            )
    }
}
