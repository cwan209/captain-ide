//! The web page a task made, live on its 产出 page (Luke 12/25): a report is read where the result is,
//! without the browser.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, TestSupportExt as _, div, relative};

use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::web::view::{WebView, browser};

/// Its part of the tab's height. The words below scroll by themselves: a wheel that ends in a web page
/// does not go on to what is around it (Mac mini 12/25), so the page is in nothing that scrolls.
const PART: f32 = 0.62;

#[allow(missing_debug_implementations)] // holds an entity
pub struct MadePage {
    task: String,
    view: Entity<WebView>,
}

impl MadePage {
    /// Makes `shown` the page `file` of `task`. The same one stays as it is, scrolled where it was.
    pub fn follow(shown: &mut Option<Self>, task: &str, file: Option<PathBuf>, cx: &mut App) {
        let now = shown.as_ref().map(|s| (&*s.task, s.view.read(cx).file()));
        if now == file.as_deref().map(|f| (task, f)) {
            return;
        }
        *shown = file.map(|file| {
            let route = Route::Task {
                id: task.to_owned(),
                tab: TaskTab::Result,
            };
            let here = move |cx: &App| *nav::navigator(cx).read(cx).current() == route;
            Self {
                task: task.to_owned(),
                view: WebView::new(file, Rc::new(here), cx),
            }
        });
    }

    pub fn draw(&self, cx: &App) -> AnyElement {
        let file = self.view.read(cx).file().to_owned();
        let path = file.to_string_lossy().into_owned();
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let name = SharedString::from(name.into_owned());
        v_flex()
            .id("result-web")
            .test_support()
            .aria_label(name.clone())
            .flex_none()
            .h(relative(PART))
            .w_full()
            .px_6()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(name),
                    )
                    .child(
                        parts::secondary("result-web-large", t!("放大看", "Larger"), cx).on_click(
                            move |_, _, cx| {
                                let path = path.clone();
                                nav::go(Route::Reader { path, line: None }, cx);
                            },
                        ),
                    )
                    .child(browser(file, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(self.view.clone()),
            )
            .into_any_element()
    }
}
