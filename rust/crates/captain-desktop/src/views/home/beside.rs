//! What stands to the right of Captain's chat on Home: a file whose link was clicked there, a
//! diagram or a picture (Luke 12/23: side by side, not another page). The chat stays as it was, and what is being typed too.
//!
//! One for the whole app ([`beside`]): the file is still there after a look at another page.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Entity, FocusHandle, Focusable, FontWeight, Global, SharedString,
    TestSupportExt as _, Window, div,
};

use super::beside_width::{self, File};
use crate::app::nav;
use crate::app::routes::Route;
use crate::t;
use crate::ui::diagram::Drawing;
use crate::ui::diagram::page::{PictureFile, PicturePage};
use crate::ui::parts;
use crate::ui::paths::Found;
use crate::ui::tone::Tone;
use crate::views::reader::file::is_markdown;
use crate::views::reader::page::ReaderPage;
use crate::views::web::page::WebFile;

#[allow(missing_debug_implementations)] // holds entities
pub struct Beside {
    shown: Option<Shown>,
    /// What the person dragged it to.
    width: Option<f32>,
    focus: FocusHandle,
}

enum Shown {
    File(PathBuf, Entity<ReaderPage>),
    Picture(Entity<PicturePage>),
    Web(PathBuf, Entity<WebFile>),
}

struct Kept(Entity<Beside>);

impl Global for Kept {}

/// The app's one, made on first use.
pub fn beside(cx: &mut App) -> Entity<Beside> {
    if let Some(kept) = cx.try_global::<Kept>() {
        return kept.0.clone();
    }
    let width = cx
        .try_global::<File>()
        .and_then(|f| beside_width::load(&f.0));
    let beside = cx.new(|cx| Beside {
        shown: None,
        width,
        focus: cx.focus_handle(),
    });
    cx.set_global(Kept(beside.clone()));
    beside
}

/// Shows a file here if the app is to: beside the chat on Home any the reader can show, elsewhere a
/// Markdown one on a page of its own. False: it is for the editor.
pub fn show(found: &Found, readable: bool, cx: &mut App) -> bool {
    let (file, line) = (&found.file, found.line);
    let markdown = is_markdown(file);
    if on_home(cx) && (markdown || readable) {
        beside(cx).update(cx, |b, cx| b.open(file.clone(), line, cx));
        return true;
    }
    // A route is text: a name that is none opens in the editor.
    let Some(path) = file.to_str().filter(|_| markdown) else {
        return false;
    };
    // `look`: a second click reads the file again and goes to the line again.
    let path = path.to_owned();
    nav::look(Route::Reader { path, line }, cx);
    true
}

/// Shows a diagram of the chat here, to zoom and drag.
pub fn show_diagram(drawing: Arc<Drawing>, cx: &mut App) {
    beside(cx).update(cx, |b, cx| {
        b.shown = Some(Shown::Picture(PicturePage::drawing(drawing, cx)));
        cx.notify();
    });
}

/// Shows a picture beside the chat on Home. False: it is for the app the system has for it.
pub fn show_picture(file: Option<PictureFile>, cx: &mut App) -> bool {
    let Some(file) = file.filter(|_| on_home(cx)) else {
        return false;
    };
    beside(cx).update(cx, |b, cx| {
        b.shown = Some(Shown::Picture(PicturePage::file(file, cx)));
        cx.notify();
    });
    true
}

/// Shows a web page: beside the chat on Home, else on a page of its own. False: its name fits no
/// route, so it is for the browser.
pub fn show_web(file: PathBuf, cx: &mut App) -> bool {
    if on_home(cx) {
        beside(cx).update(cx, |b, cx| {
            // The same page again stays as it is, with what was done in it.
            if !matches!(&b.shown, Some(Shown::Web(now, _)) if *now == file) {
                let page = WebFile::new(file.clone(), true, cx);
                b.shown = Some(Shown::Web(file, page));
            }
            cx.notify();
        });
        return true;
    }
    let path = file.to_str().filter(|_| cx.has_global::<nav::Shell>());
    let Some(path) = path.map(str::to_owned) else {
        return false;
    };
    nav::look(Route::Reader { path, line: None }, cx);
    true
}

fn on_home(cx: &App) -> bool {
    // A terminal pane, whose links come here too, can stand without the app's pages (its tests).
    let shell = cx.try_global::<nav::Shell>();
    shell.is_some_and(|s| *s.nav.read(cx).current() == Route::Home)
}

impl Beside {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.shown.is_some()
    }

    #[must_use]
    pub const fn width(&self) -> Option<f32> {
        self.width
    }

    #[must_use]
    pub fn page(&self) -> Option<&Entity<ReaderPage>> {
        match &self.shown {
            Some(Shown::File(_, page)) => Some(page),
            _ => None,
        }
    }

    pub fn set_width(&mut self, width: f32, cx: &App) {
        self.width = Some(width);
        if let Some(f) = cx.try_global::<File>() {
            beside_width::save(&f.0, width);
        }
    }

    fn open(&mut self, path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) {
        match &self.shown {
            Some(Shown::File(now, page)) if *now == path => {
                if let Some(line) = line {
                    page.update(cx, |p, cx| p.go(line, cx));
                }
            }
            _ => {
                let page = cx.new(|cx| ReaderPage::beside(path.clone(), line, cx));
                self.shown = Some(Shown::File(path, page));
            }
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            cx.notify();
        }
    }
}

fn named(path: &Path, page: AnyView) -> (SharedString, SharedString, AnyView) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let path = path.to_string_lossy().into_owned();
    (name.into_owned().into(), path.into(), page)
}

impl Focusable for Beside {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown.as_ref().map(|shown| match shown {
            Shown::File(path, page) => named(path, page.clone().into()),
            Shown::Web(path, page) => named(path, page.clone().into()),
            Shown::Picture(page) => {
                let shown = page.read(cx);
                let name = shown.name();
                let path = shown.path().map_or_else(
                    || name.clone(),
                    |p| SharedString::from(p.to_string_lossy().into_owned()),
                );
                (name, path, AnyView::from(page.clone()))
            }
        });
        v_flex()
            .id("beside")
            .test_support()
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .bg(Tone::Background.hsla(cx))
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .when_some(shown, |d, (name, path, page)| {
                d.child(
                    h_flex()
                        .flex_none()
                        .w_full()
                        .pl_4()
                        .pr_2()
                        .pt_2()
                        .gap_2()
                        .child(
                            div()
                                .id("beside-name")
                                .test_support()
                                .aria_label(name.clone())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .tooltip(parts::whole(path))
                                .child(name),
                        )
                        .child(parts::with_keys(
                            "beside-close-keys",
                            parts::quiet("beside-close", "✕")
                                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            t!("关掉，回到对话", "Close and return to the chat"),
                            parts::key("escape"),
                        )),
                )
                .child(div().flex_1().min_h_0().w_full().child(page))
            })
    }
}
