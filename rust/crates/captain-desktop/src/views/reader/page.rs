//! The page of one Markdown file (route `Reader { path }`): its text as a document, its source when
//! asked, and the ways out of the app. Beside Captain's chat it takes other text files too, which
//! have only a source. The file is read again while the page is on screen, so a
//! report an agent is still writing grows as you read.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use captain_web::folder::is_page;
use gpui_kit::component::diff::DiffMode;
use gpui_kit::component::h_flex;
use gpui_kit::component::input::{Editor, EditorState, Position};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Entity, FontWeight, SharedString, Subscription, Task,
    TestSupportExt as _, Window, div, relative,
};

use super::doc::{Doc, NOTICE_FOR};
use super::file::{Read, Stamp, is_markdown, read, stamp};
use crate::app::nav::{self, Moved};
use crate::app::routes::Route;
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts};
use crate::views::code::grammars;
use crate::views::code::inner::is_patch;
use crate::views::code::inner_draw::Inner;
use crate::views::code::review::Side;
use crate::views::code::tree::language;
use crate::views::web::page::WebFile;

/// How often the file is looked at while its page is on screen.
const EVERY: Duration = Duration::from_secs(2);
/// Kept in sight above the line a link names.
const LINES_ABOVE: u32 = 4;

/// Builds the page for a `Reader` route.
pub fn page(route: &Route, _: &mut Window, cx: &mut App) -> AnyView {
    let (path, line) = match route {
        Route::Reader { path, line } => (PathBuf::from(path), *line),
        _ => Default::default(),
    };
    // At a line, its source is meant.
    if line.is_none() && is_page(&path) {
        return WebFile::new(path, false, cx).into();
    }
    cx.new(|cx| ReaderPage::new(path, line, cx)).into()
}

enum Shown {
    Reading,
    Text {
        source: String,
        /// None for a file that is not Markdown.
        doc: Option<Entity<Doc>>,
        /// The diff it holds, if it is a patch.
        diff: Option<Inner>,
        /// Made at the first look at the source, which has the window an editor needs.
        editor: Option<Entity<EditorState>>,
        /// The editor holds an older text.
        stale: bool,
    },
    Note(&'static str),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct ReaderPage {
    path: PathBuf,
    /// Beside Captain's chat, which names the file above it, not a page of its own.
    beside: bool,
    /// The file as it was read last.
    stamp: Option<Stamp>,
    shown: Shown,
    /// The text while the file is away or empty, with the place read to: a change of branch takes a
    /// file away for a moment (exploratory test 12/24).
    kept: Option<Shown>,
    source: bool,
    /// The line to go to once the file has been read.
    line: Option<u32>,
    /// The line last asked for: the editor opens there too.
    at: Option<u32>,
    notice: Option<(SharedString, Tone)>,
    _moved: Subscription,
    /// Reads the file, then looks for changes; dropped with the page.
    _watch: Task<()>,
}

impl ReaderPage {
    /// The same file beside Captain's chat (`views::home::beside`).
    pub fn beside(path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) -> Self {
        Self {
            beside: true,
            ..Self::new(path, line, cx)
        }
    }

    pub fn new(path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) -> Self {
        let watch = cx.spawn(async move |this, cx| {
            loop {
                let Ok(look) = this.update(cx, |this: &mut Self, cx| this.look(cx)) else {
                    return;
                };
                look.await;
                cx.background_executor().timer(EVERY).await;
            }
        });
        // A link to another line of the same file: this page is kept.
        let moved = cx.subscribe(&nav::navigator(cx), |this, _, Moved(to), cx| {
            if let Route::Reader {
                path,
                line: Some(line),
            } = to
                && Path::new(path) == this.path
            {
                this.go(*line, cx);
            }
        });
        Self {
            path,
            beside: false,
            stamp: None,
            shown: Shown::Reading,
            kept: None,
            source: false,
            line,
            at: line,
            notice: None,
            _moved: moved,
            _watch: watch,
        }
    }

    /// Turns to a line of the text.
    pub fn go(&mut self, line: u32, cx: &mut Context<Self>) {
        self.source = false;
        self.line = Some(line);
        self.at = self.line;
        self.go_to_line(cx);
        cx.notify();
    }

    /// The lines of the source in sight, from 0; none while the source is not shown.
    #[must_use]
    pub fn lines_in_sight(&self, cx: &App) -> Option<std::ops::Range<usize>> {
        match &self.shown {
            Shown::Text {
                editor: Some(editor),
                ..
            } => editor.read(cx).visible_row_range(),
            _ => None,
        }
    }

    fn on_screen(&self, cx: &App) -> bool {
        match nav::navigator(cx).read(cx).current() {
            Route::Home => self.beside,
            Route::Reader { path, .. } => !self.beside && Path::new(path) == self.path,
            _ => false,
        }
    }

    /// Reads the file if it changed since it was read last. Kept pages live on out of sight: only
    /// the one on screen looks.
    fn look(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let here = self.on_screen(cx);
        let first = matches!(self.shown, Shown::Reading);
        if !here {
            // Said about the last look at the file; coming back is a new one.
            self.notice = None;
            if let Shown::Text { doc: Some(doc), .. } = &self.shown {
                doc.update(cx, |doc, cx| doc.rest(cx));
            }
        }
        if !here && !first {
            return Task::ready(());
        }
        let (path, was) = (self.path.clone(), self.stamp);
        let got = cx.background_spawn(async move {
            let now = stamp(&path);
            (first || now != was).then(|| (now, read(&path)))
        });
        cx.spawn(async move |this, cx| {
            if let Some((now, got)) = got.await {
                let _ = this.update(cx, |this, cx| {
                    if this.stamp != now {
                        this.notice = None;
                    }
                    this.stamp = now;
                    this.show(got, cx);
                    this.go_to_line(cx);
                    cx.notify();
                });
            }
        })
    }

    fn show(&mut self, got: Read, cx: &mut Context<Self>) {
        if matches!(&got, Read::Text(text) if !text.trim().is_empty()) {
            if let Some(kept) = self.kept.take() {
                self.shown = kept;
            }
        } else if matches!(self.shown, Shown::Text { .. }) {
            self.kept = Some(std::mem::replace(&mut self.shown, Shown::Reading));
        }
        self.shown = match got {
            Read::Text(text) if text.trim().is_empty() => {
                Shown::Note(t!("文件是空的。", "The file is empty."))
            }
            Read::Text(text) => {
                if let Shown::Text {
                    source,
                    doc,
                    diff,
                    stale,
                    ..
                } = &mut self.shown
                {
                    if *source != text {
                        if let Some(doc) = doc {
                            doc.update(cx, |d, cx| d.set(text.clone(), cx));
                        }
                        *diff = held(&self.path, &text, diff.as_ref(), cx);
                        *source = text;
                        *stale = true;
                    }
                    return;
                }
                let base = self.path.parent().map(Path::to_owned);
                Shown::Text {
                    doc: is_markdown(&self.path)
                        .then(|| cx.new(|cx| Doc::new(text.clone(), base, cx))),
                    diff: held(&self.path, &text, None, cx),
                    source: text,
                    editor: None,
                    stale: false,
                }
            }
            Read::TooLong if is_markdown(&self.path) => Shown::Note(t!(
                "文件超过 256 KB，请在编辑器里打开。",
                "The file is over 256 KB; open it in the editor."
            )),
            Read::TooLong => Shown::Note(t!(
                "文件超过 1 MB，请在编辑器里打开。",
                "The file is over 1 MB; open it in the editor."
            )),
            Read::NotText => Shown::Note(t!("这不是文本文件。", "This is not a text file.")),
            Read::Missing => Shown::Note(t!("文件已经不在了。", "The file is no longer there.")),
        };
    }

    fn go_to_line(&mut self, cx: &mut Context<Self>) {
        match &self.shown {
            Shown::Text { doc: Some(doc), .. } => {
                if let Some(line) = self.line.take() {
                    doc.update(cx, |d, cx| d.show_line(line, cx));
                }
            }
            Shown::Text {
                diff: Some(diff), ..
            } => {
                if let Some(line) = self.line.take() {
                    diff.go(line, cx);
                }
            }
            _ => {}
        }
    }

    /// How far the source has been scrolled, once it has been looked at.
    #[must_use]
    pub fn source_scroll(&self, cx: &App) -> Option<f32> {
        match &self.shown {
            Shown::Text { editor, .. } => {
                Some(f32::from(-editor.as_ref()?.read(cx).scroll_offset().y))
            }
            _ => None,
        }
    }

    fn edit(&mut self, cx: &mut Context<Self>) {
        let opened = open_path::edit(self.path.clone(), self.at, cx);
        cx.spawn(async move |this, cx| {
            let notice = opened.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = notice.map(|(text, tone)| (text.into(), tone));
                cx.notify();
            });
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                // Why it failed stays.
                if matches!(this.notice, Some((_, Tone::Muted))) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Which file it is.
    fn name(&self, cx: &App) -> impl IntoElement + use<> {
        let name = self.path.file_name().unwrap_or_default();
        let name = SharedString::from(name.to_string_lossy().into_owned());
        let folder = self.path.parent().map(shown_folder).unwrap_or_default();
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .id("reader-name")
                    .test_support()
                    .aria_label(name.clone())
                    .flex_none()
                    .max_w(relative(0.5))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .id("reader-folder")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .tooltip(parts::whole(folder.clone()))
                    .child(folder),
            )
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ways = match &self.shown {
            Shown::Text { doc: Some(_), .. } => {
                Some([t!("排版", "Rendered"), t!("源码", "Source")])
            }
            Shown::Text { diff: Some(_), .. } => {
                Some([t!("改动", "Changes"), t!("原文", "As text")])
            }
            _ => None,
        };
        h_flex()
            .w_full()
            .flex_none()
            // With large text the last button stuck out of a narrow window.
            .flex_wrap()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .when(!self.beside, |d| d.child(self.name(cx)))
            .children(ways.map(|ways| {
                let view = cx.entity().downgrade();
                parts::segmented(
                    "reader-view",
                    ways,
                    usize::from(self.source),
                    move |i, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.source = i == 1;
                            // The text opens at the place read to in the diff.
                            if let Shown::Text { diff: Some(d), .. } = &this.shown {
                                this.line = d.top_line(cx).filter(|_| this.source);
                            }
                            cx.notify();
                        });
                    },
                )
            }))
            .child(
                parts::secondary("reader-edit", t!("在编辑器打开", "Open in editor"), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.edit(cx))),
            )
            .child(
                parts::secondary(
                    "reader-reveal",
                    t!("在 Finder 里显示", "Show in Finder"),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| cx.reveal_path(&this.path))),
            )
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &mut self.shown {
            Shown::Reading => note(t!("读取中…", "Loading…"), cx),
            Shown::Note(text) => note(text, cx),
            Shown::Text { doc: Some(doc), .. } if !self.source => doc.clone().into_any_element(),
            Shown::Text {
                diff: Some(diff), ..
            } if !self.source => diff.draw(|d| d, cx),
            Shown::Text {
                source,
                doc,
                editor,
                stale,
                ..
            } => {
                // In place: a report that is still being written is read at the same time.
                if let Some(editor) = editor.as_ref().filter(|_| *stale) {
                    editor.update(cx, |e, cx| {
                        let place = e.scroll_offset();
                        e.set_value(source.clone(), window, cx);
                        e.set_scroll_offset(place, cx);
                    });
                }
                *stale = false;
                let editor = editor.get_or_insert_with(|| {
                    grammars::register();
                    let lang = language(&self.path.to_string_lossy()).unwrap_or("text");
                    cx.new(|cx| {
                        EditorState::new(window, cx)
                            .language(lang)
                            .line_number(true)
                            .soft_wrap(doc.is_some())
                            .default_value(source.clone())
                    })
                });
                if let Some(line) = self.line.filter(|_| doc.is_none()) {
                    if point_at(editor, line, window, cx) {
                        self.line = None;
                    } else {
                        cx.defer_in(window, |_, _, cx| cx.notify());
                    }
                }
                div()
                    .id("reader-source")
                    .test_support()
                    .size_full()
                    .font_family(crate::ui::mono(cx))
                    .text_sm()
                    .child(
                        Editor::new(editor)
                            .readonly(true)
                            .bordered(false)
                            .h(relative(1.)),
                    )
                    .into_any_element()
            }
        }
    }
}

/// The diff in a file that is a patch. `was`: the same before the file changed.
fn held(path: &Path, text: &str, was: Option<&Inner>, cx: &mut App) -> Option<Inner> {
    if is_markdown(path) || !is_patch(&path.to_string_lossy(), text) {
        return None;
    }
    let place = (Arc::from(""), Side::New); // nothing is commented on here
    Inner::read(text, place, (false, DiffMode::Unified), was, cx)
}

fn note(text: &'static str, cx: &App) -> AnyElement {
    div()
        .id("reader-note")
        .test_support()
        .aria_label(text)
        .p_6()
        .text_color(Tone::Muted.hsla(cx))
        .child(text)
        .into_any_element()
}

/// The folder as people write it: `~/work/notes`.
fn shown_folder(folder: &Path) -> SharedString {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let short = home.and_then(|h| Some(PathBuf::from("~").join(folder.strip_prefix(h).ok()?)));
    let folder = short.unwrap_or_else(|| folder.to_owned());
    folder.to_string_lossy().into_owned().into()
}

/// Puts the line near the top, with its cursor. False before the first layout, which it needs.
fn point_at(
    editor: &Entity<EditorState>,
    line: u32,
    window: &mut Window,
    cx: &mut Context<ReaderPage>,
) -> bool {
    let Some(row) = editor.read(cx).line_height() else {
        return false;
    };
    // The cursor takes the keyboard, which is the chat's.
    let typing = window.focused(cx);
    let line = line.saturating_sub(1);
    editor.update(cx, |e, cx| {
        e.set_cursor_position(Position::new(line, 0), window, cx);
        let above = f64::from(line.saturating_sub(LINES_ABOVE));
        e.set_scroll_y_f64(-above * f64::from(f32::from(row)), cx);
    });
    if let Some(typing) = typing {
        window.focus(&typing, cx);
    }
    true
}

impl Render for ReaderPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.bar(cx);
        let body = self.body(window, cx);
        v_flex()
            .id("reader")
            .size_full()
            .text_color(Tone::Text.hsla(cx))
            .child(bar)
            .children(self.notice.clone().map(|(text, tone)| {
                div()
                    .id("reader-opened")
                    .test_support()
                    .aria_label(text.clone())
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(tone.hsla(cx))
                    .child(text)
            }))
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}
