//! A web page file with its name and the ways out above it: a page of its own (route `Reader`), or
//! beside Captain's chat, which names it itself.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, SharedString, TestSupportExt as _, Window, div};

use super::view::{WebView, browser};
use crate::app::nav;
use crate::app::routes::Route;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

#[allow(missing_debug_implementations)] // holds an entity
pub struct WebFile {
    view: Entity<WebView>,
    beside: bool,
}

impl WebFile {
    pub fn new(file: PathBuf, beside: bool, cx: &mut App) -> Entity<Self> {
        let mine = file.clone();
        let here = move |cx: &App| match nav::navigator(cx).read(cx).current() {
            Route::Home => beside,
            Route::Reader { path, .. } => !beside && Path::new(path) == mine,
            _ => false,
        };
        let view = WebView::new(file, Rc::new(here), cx);
        cx.new(|_| Self { view, beside })
    }

    fn bar(&self, cx: &App) -> impl IntoElement + use<> {
        let file = self.view.read(cx).file().to_owned();
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let name = SharedString::from(name.into_owned());
        let whole = SharedString::from(file.to_string_lossy().into_owned());
        h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .when(!self.beside, |d| {
                d.child(
                    div()
                        .id("web-name")
                        .test_support()
                        .aria_label(name.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(parts::whole(whole))
                        .child(name),
                )
            })
            .child(browser(file.clone(), cx))
            .child(
                parts::secondary("web-reveal", t!("在 Finder 里显示", "Show in Finder"), cx)
                    .on_click(move |_, _, cx| cx.reveal_path(&file)),
            )
    }
}

impl Render for WebFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(self.bar(cx))
            .child(div().flex_1().min_h_0().w_full().child(self.view.clone()))
    }
}
