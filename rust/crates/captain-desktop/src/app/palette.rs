//! The ⌘K box: type part of the name of a task or a page, ⏎ or click opens it. Arrow keys move the
//! choice.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, Focusable as _, KeyDownEvent, SharedString, Subscription, TestSupportExt as _,
    Window, div,
};

use super::nav;
use super::routes::Route;
use super::search::search;
use crate::t;
use crate::ui::tone::Tone;
use crate::views::library::{self, Shelf};

const LIMIT: usize = 12;

/// One line of the list, and where it leads.
struct Found {
    title: String,
    path: String,
    to: Route,
}

/// The pages of the sidebar's last line, which no key opens. The English name finds one too: it
/// takes no switch of the input method.
fn pages(query: &str) -> Vec<Found> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    [
        (library::name(), "library", Shelf::Knowledge.route()),
        (t!("连接器", "Connectors"), "connectors", Route::Connectors),
        (t!("归档", "Archive"), "archive", Route::Archive),
        (t!("设置", "Settings"), "settings", Route::Settings),
    ]
    .into_iter()
    .filter(|(title, english, _)| title.starts_with(&q) || english.starts_with(&q))
    .map(|(title, _, to)| Found {
        title: title.to_owned(),
        path: t!("页面", "Page").to_owned(),
        to,
    })
    .collect()
}

#[allow(missing_debug_implementations)] // holds an input entity
pub struct Palette {
    input: Entity<InputState>,
    hits: Vec<Found>,
    chosen: usize,
    _sub: Subscription,
}

impl Palette {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("搜索任务或页面", "Search tasks and pages"))
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.refresh(cx),
                InputEvent::PressEnter { .. } => this.open(this.chosen, window, cx),
                _ => {}
            },
        );
        let mut this = Self {
            input,
            hits: Vec::new(),
            chosen: 0,
            _sub: sub,
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        let data = nav::store(cx).read(cx).data();
        let tasks = search(data, &query, LIMIT).into_iter().map(|h| Found {
            to: Route::opening(data, &h.id),
            title: h.title,
            path: h.path,
        });
        self.hits = tasks.chain(pages(&query)).collect();
        self.chosen = 0;
        cx.notify();
    }

    fn open(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.hits.get(i) {
            nav::go(hit.to.clone(), cx);
            window.close_dialog(cx);
        }
    }
}

/// Opens the box over the current page.
pub fn open(window: &mut Window, cx: &mut App) {
    let palette = cx.new(|cx| Palette::new(window, cx));
    let input = palette.read(cx).input.focus_handle(cx);
    window.open_dialog(cx, move |dialog, _, _| {
        // Esc closes it; a close button sat on the search box's corner.
        dialog
            .w(gpui_kit::px(560.))
            .close_button(false)
            .child(palette.clone())
    });
    // Only now: closing gives the keyboard back to what had it when the box opened.
    window.focus(&input, cx);
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex().id("palette-hits").gap_1();
        for (i, hit) in self.hits.iter().enumerate() {
            let label = SharedString::from(hit.title.clone());
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("palette-hit-{i}")))
                    .test_support()
                    .aria_label(label.clone())
                    .w_full()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == self.chosen, |r| r.bg(Tone::Selected.hsla(cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(i, window, cx)))
                    .child(div().flex_1().truncate().child(label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(hit.path.clone()),
                    ),
            );
        }
        if self.hits.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("没有找到", "Nothing found")),
            );
        }
        v_flex()
            .id("palette")
            .gap_2()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let n = this.hits.len();
                match ev.keystroke.key.as_str() {
                    "down" if n > 0 => this.chosen = (this.chosen + 1) % n,
                    "up" if n > 0 => this.chosen = (this.chosen + n - 1) % n,
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(Input::new(&self.input))
            .child(list)
    }
}
