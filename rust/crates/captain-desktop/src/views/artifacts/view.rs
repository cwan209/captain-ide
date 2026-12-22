//! The artifacts list: every task's (route `Artifacts`, the library's 成品 shelf) or one task's and its subtasks' (embedded
//! in the task page's link column). Rows open where the artifact lives: a wiki page in the app, a
//! PR or report in the browser, a file in the person's editor.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, ClickEvent, SharedString, Subscription, TestSupportExt as _, Window, div,
};
use serde_json::{Value, json};

use super::model::{Artifact, Open, Row, calls, groups, outputs_only, parse_list, refresh_on};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::t;
use crate::ui::open_path;
use crate::ui::tone::Tone;
use crate::views::Call;
use crate::views::library::Shelf;
use crate::views::wiki::model::{Item, list_items};
use captain_client::CallOptions;

/// Builds the page for the `Artifacts` route: every task's artifacts.
pub fn page(_route: &Route, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| ArtifactsView::new(None, cx)).into()
}

#[allow(missing_debug_implementations)] // holds a subscription
pub struct ArtifactsView {
    /// `None` = every task.
    task_id: Option<String>,
    items: Vec<Artifact>,
    used: Vec<Item>,
    error: Option<SharedString>,
    /// Why the row clicked last did not open. Gone when the person leaves: the frame keeps the page.
    not_opened: Option<SharedString>,
    /// The store's artifact event count when the list was last read.
    seen: u64,
    _subs: Vec<Subscription>,
}

/// How many artifact events the store has seen: a change means read the list again.
fn events(store: &Store) -> u64 {
    let d = store.data();
    let seen = d.bumps.iter().filter(|(k, _)| refresh_on(k));
    d.connects + seen.map(|(_, n)| *n).sum::<u64>()
}

impl ArtifactsView {
    pub fn new(task_id: Option<String>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let events_seen = cx.observe(&store, |this, store, cx| {
            let n = events(store.read(cx));
            if n != this.seen {
                this.seen = n;
                this.load(cx);
            }
        });
        let left = cx.subscribe(&nav::navigator(cx), |this, _, _: &nav::Moved, cx| {
            if this.not_opened.take().is_some() {
                cx.notify();
            }
        });
        let mut this = Self {
            task_id,
            items: Vec::new(),
            used: Vec::new(),
            error: None,
            not_opened: None,
            seen: events(store.read(cx)),
            _subs: vec![events_seen, left],
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let reads: Vec<Call> = match &self.task_id {
            Some(t) => calls(t).into(),
            None => vec![Call::new("artifact.list", json!({}))],
        };
        for call in reads {
            let task = nav::store(cx).read(cx).call(
                call.method,
                &call.params,
                &CallOptions::default(),
                cx,
            );
            let method = call.method;
            cx.spawn(async move |this, cx| {
                let reply: Result<Value, _> = task.await;
                this.update(cx, |this, cx| {
                    let done = if method == "wiki.list" {
                        reply.and_then(list_items).map(|used| this.used = used)
                    } else {
                        reply.and_then(parse_list).map(|items| this.items = items)
                    };
                    this.error = done.err().map(|e| crate::views::problem::reason(&e).into());
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn row(group: &str, i: usize, r: Row, cx: &Context<Self>) -> impl IntoElement {
        let label: SharedString = r.label.into();
        let notes = r.notes.join(" · ");
        let open = r.open.clone();
        div()
            .id(SharedString::from(format!("artifact-{group}-{i}")))
            .test_support()
            .aria_label(label.clone())
            .flex()
            .gap_2()
            .px_3()
            .py_1()
            .when(!matches!(open, Open::Text(_)), Styled::cursor_pointer)
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            // A decision's title is the whole question: wrap it inside the window.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(Tone::Text.hsla(cx))
                    .child(label),
            )
            .when(!notes.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(notes),
                )
            })
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| match &open {
                Open::Wiki(id) => nav::go(
                    Route::Wiki {
                        slug: Some(id.clone()),
                    },
                    cx,
                ),
                Open::Url(url) => cx.open_url(url),
                Open::File(made) => {
                    let opened = open_path::open_made(made, cx);
                    cx.spawn(async move |this, cx| {
                        let failed = opened.await.filter(|(_, tone)| *tone == Tone::NeedsYou);
                        let _ = this.update(cx, |this, cx| {
                            this.not_opened = failed.map(|(text, _)| text.into());
                            cx.notify();
                        });
                    })
                    .detach();
                }
                Open::Text(_) => {}
            }))
    }
}

impl Render for ArtifactsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = nav::store(cx);
        let used: Vec<_> = self.used.iter().map(|i| i.page.clone()).collect();
        let me = self.task_id.clone().unwrap_or_default();
        let library = self.task_id.is_none();
        let groups = {
            let data = store.read(cx).data();
            let title_of = |id: &str| data.node(id).map(|n| n.title.clone());
            let items = if library {
                outputs_only(&self.items)
            } else {
                self.items.clone()
            };
            groups(&me, &items, &used, &title_of)
        };
        let empty = groups.is_empty();
        let list = v_flex()
            .id("artifacts")
            .flex_1()
            .min_h_0()
            .w_full()
            .p_4()
            .gap_3()
            .overflow_y_scroll()
            .children(self.not_opened.clone().map(|e| {
                div()
                    .id("artifact-not-opened")
                    .test_support()
                    .aria_label(e.clone())
                    .text_color(Tone::Muted.hsla(cx))
                    .child(e)
            }))
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_color(Tone::Muted.hsla(cx)).child(e)),
            )
            .when(empty, |d| {
                d.child(
                    div()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(t!("还没有产出", "No outputs yet")),
                )
            })
            .children(groups.into_iter().map(|(name, rows)| {
                v_flex()
                    .gap_1()
                    .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(name))
                    .children(
                        rows.into_iter()
                            .enumerate()
                            .map(|(i, r)| Self::row(name, i, r, cx)),
                    )
            }));
        // Embedded in a task page it is that task's list; on its own it is a library shelf.
        v_flex()
            .size_full()
            .when(library, |d| {
                d.child(crate::views::library::view::shelves(Shelf::Outputs, cx))
            })
            .child(list)
    }
}
