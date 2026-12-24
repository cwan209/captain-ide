//! The lessons a task's agents got, on its page. Nobody looked at them before they were given
//! (Luke 12/24), so a click opens one where it can be reworded or dropped.

use captain_client::CallOptions;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, Global, SharedString, Subscription, TestSupportExt as _, Window, div,
};
use serde_json::json;

use super::model::{Lesson, parse_list};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::t;
use crate::ui::tone::Tone;

/// The lesson the shelf opens next, by id.
#[derive(Debug, Default)]
struct Wanted(Option<String>);

impl Global for Wanted {}

/// The lesson a task page sent the person to the shelf for, once.
pub fn wanted(cx: &mut App) -> Option<String> {
    cx.default_global::<Wanted>().0.take()
}

pub struct GivenPanel {
    store: Entity<Store>,
    task: String,
    items: Vec<Lesson>,
    /// The new runs and connects the lessons were read at: an agent gets them as it starts.
    read_at: Option<u64>,
    _moved: Subscription,
}

impl std::fmt::Debug for GivenPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GivenPanel")
            .field("task", &self.task)
            .field("items", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl GivenPanel {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        // One may be reworded or dropped in the library, and no event says so: read again on the
        // way back.
        let moved = cx.subscribe(&nav::navigator(cx), |this, _, _: &nav::Moved, _| {
            this.read_at = None;
        });
        Self {
            store,
            task: String::new(),
            items: Vec::new(),
            read_at: None,
            _moved: moved,
        }
    }

    pub fn follow(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task != task {
            task.clone_into(&mut self.task);
            self.items.clear();
            self.read_at = None;
            cx.notify();
        }
        let data = self.store.read(cx).data();
        let news = data.news("run.created") + data.connects;
        if self.read_at == Some(news) {
            return;
        }
        self.read_at = Some(news);
        let task = self.task.clone();
        let read = self.store.read(cx).call(
            "lesson.list",
            &json!({ "givenTo": task }),
            &CallOptions::default(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            // An older daemon knows of none, and a page without them is no error.
            let items = read.await.and_then(parse_list).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.task == task && this.items != items {
                    this.items = items;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn open(id: String, cx: &mut Context<Self>) {
        cx.set_global(Wanted(Some(id)));
        nav::go(Route::Lessons, cx);
    }
}

impl Render for GivenPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let id = l.id.clone();
                div()
                    .id(("detail-lesson", i))
                    .cursor_pointer()
                    .hover(gpui_kit::Styled::underline)
                    .on_click(cx.listener(move |_, _, _, cx| Self::open(id.clone(), cx)))
                    .test_support()
                    .aria_label(SharedString::from(l.title.clone()))
                    .text_sm()
                    .text_color(Tone::Text.hsla(cx))
                    .whitespace_normal()
                    .child(format!("· {}", l.title))
            })
            .collect();
        v_flex()
            .id("detail-lessons")
            .gap_1()
            .mt_1()
            .pt_2()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("拿到的经验", "Lessons it was given")),
            )
            .children(rows)
    }
}
