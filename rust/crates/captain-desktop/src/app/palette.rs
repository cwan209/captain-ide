//! The ⌘K box: type part of the name of a task or a page, ⏎ or click opens it. Arrow keys move the
//! choice.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, Focusable as _, KeyDownEvent, ScrollHandle, SharedString, Subscription,
    TestSupportExt as _, Window, div, px, relative,
};

use super::nav;
use super::routes::Route;
use super::search::{Found, Hit, search};
use crate::store::Changed;
use crate::ui::tone::Tone;
use crate::views::library::{self, Shelf};
use crate::{t, tf};

const LIMIT: usize = 12;

/// The pages of the sidebar's last line, which no key opens: English name, name on screen, route.
fn pages() -> [(&'static str, &'static str, Route); 4] {
    [
        ("library", library::name(), Shelf::Knowledge.route()),
        ("connectors", t!("连接器", "Connectors"), Route::Connectors),
        ("archive", t!("归档", "Archive"), Route::Archive),
        ("settings", t!("设置", "Settings"), Route::Settings),
    ]
}

/// The pages whose name starts with `query`, as hits whose id is the English name. That one counts
/// in any language: it takes no switch of the input method.
fn page_hits(query: &str) -> impl Iterator<Item = Hit> {
    let q = query.trim().to_lowercase();
    pages()
        .into_iter()
        .filter(move |(id, title, _)| {
            !q.is_empty() && (id.starts_with(&q) || title.starts_with(&q))
        })
        .map(|(id, title, _)| Hit {
            id: id.to_owned(),
            title: title.to_owned(),
            path: t!("页面", "Page").to_owned(),
        })
}

#[allow(missing_debug_implementations)] // holds an input entity
pub struct Palette {
    input: Entity<InputState>,
    found: Found,
    chosen: usize,
    /// In a small window the list is taller than its room.
    scroll: ScrollHandle,
    _subs: [Subscription; 2],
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
        // A task archived while the box is open leaves the list: ⏎ opened an empty page (12/23).
        let news = cx.subscribe(&nav::store(cx), |this, _, _: &Changed, cx| this.follow(cx));
        let mut this = Self {
            input,
            found: Found::default(),
            chosen: 0,
            scroll: ScrollHandle::new(),
            _subs: [sub, news],
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.search(cx);
        self.choose(0, cx);
    }

    fn search(&mut self, cx: &App) {
        let query = self.input.read(cx).value().to_string();
        self.found = search(nav::store(cx).read(cx).data(), &query, LIMIT);
        self.found.hits.extend(page_hits(&query));
    }

    /// The tasks changed: the choice stays on its task, wherever that is in the list now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let before = self.found.clone();
        self.search(cx);
        if self.found == before {
            return;
        }
        let on = before.hits.get(self.chosen).map(|h| &h.id);
        let at = self.found.hits.iter().position(|h| Some(&h.id) == on);
        self.choose(at.unwrap_or(0), cx);
    }

    fn choose(&mut self, i: usize, cx: &mut Context<Self>) {
        self.chosen = i;
        self.scroll.scroll_to_item(i);
        cx.notify();
    }

    fn open(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.found.hits.get(i) {
            let page = pages().into_iter().find(|(id, ..)| *id == hit.id);
            let to = page.map_or_else(
                || Route::opening(nav::store(cx).read(cx).data(), &hit.id),
                |(_, _, to)| to,
            );
            nav::go(to, cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The box starts a tenth down the window; the rest is for the search field and margins.
        let room = window.viewport_size().height * 0.9 - window.rem_size() * 7.;
        let mut list = v_flex()
            .id("palette-hits")
            .gap_1()
            .max_h(room.max(px(80.)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        for (i, hit) in self.found.hits.iter().enumerate() {
            let label = SharedString::from(hit.title.clone());
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("palette-hit-{i}")))
                    .test_support()
                    .aria_label(label.clone())
                    .flex_none()
                    .w_full()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == self.chosen, |r| r.bg(Tone::Selected.hsla(cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(i, window, cx)))
                    // The task's own name comes first: long names above it pushed it out.
                    .child(
                        div()
                            .id(SharedString::from(format!("palette-title-{i}")))
                            .test_support()
                            .flex_none()
                            .max_w(relative(0.7))
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(hit.path.clone()),
                    ),
            );
        }
        if self.found.hits.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("没有找到", "Nothing found")),
            );
        }
        let more = (self.found.more > 0).then(|| {
            let line = SharedString::from(tf!(
                "还有 {} 个，打几个字缩小范围",
                "{} more: type to narrow it down",
                self.found.more
            ));
            div()
                .id("palette-more")
                .test_support()
                .aria_label(line.clone())
                .px_2()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(line)
        });
        v_flex()
            .id("palette")
            .gap_2()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let n = this.found.hits.len();
                let to = match ev.keystroke.key.as_str() {
                    "down" if n > 0 => (this.chosen + 1) % n,
                    "up" if n > 0 => (this.chosen + n - 1) % n,
                    _ => return,
                };
                cx.stop_propagation();
                this.choose(to, cx);
            }))
            .child(Input::new(&self.input))
            .child(list)
            .children(more)
    }
}
