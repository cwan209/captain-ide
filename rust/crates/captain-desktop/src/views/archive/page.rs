//! `Route::Archive`: archived main tasks with their trees. 恢复 brings one back; 删除 first asks
//! the daemon what a delete would take (dry run), shows it, and only the second press on the same
//! task deletes for good; uncommitted files are then named and asked about in a dialog. The list
//! is fetched with `task.tree --includeArchived` (the store's cache leaves archived tasks out) and
//! refetched when the store sees task events.

use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, SharedString, Subscription, TestSupportExt as _, WeakEntity, Window,
    div, px,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::{Act, Archive, entries};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Changed;
use crate::store::model::Node;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::call::failed;
use crate::views::problem::was_offline;
use crate::views::task::forms_view::Send;
use crate::views::task::leftovers::{self, Left};
use crate::views::task::leftovers_view;
use crate::views::task::menu::calls::Call;
use crate::{t, tf};

pub struct ArchivePage {
    state: Archive,
    loaded: bool,
    _follow: Subscription,
}

impl std::fmt::Debug for ArchivePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchivePage")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// The page for `Route::Archive` (registered in `app/pages.rs`).
pub fn page(_: &Route, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(ArchivePage::new).into()
}

impl ArchivePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        // Archived elsewhere (sidebar, Captain, the tree menu): keep the list current.
        let follow = cx.subscribe(&store, |p, store, _: &Changed, cx| {
            if store.read(cx).data().connected {
                p.state.notice.take_if(|(text, _)| was_offline(text));
            }
            Self::load(cx);
        });
        Self::load(cx);
        Self {
            state: Archive::default(),
            loaded: false,
            _follow: follow,
        }
    }

    #[must_use]
    pub fn state(&self) -> &Archive {
        &self.state
    }

    fn load(cx: &mut Context<Self>) {
        let params = json!({"depth": 32, "includeArchived": true, "maxText": 0});
        let task = nav::store(cx)
            .read(cx)
            .call("task.tree", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |p, cx| {
                p.loaded = true;
                match res {
                    Ok(v) => p.state.set(entries(&parse(&v))),
                    Err(e) => {
                        p.state.notice = Some((failed(t!("读归档", "Loading archive"), &e), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn act(&mut self, act: Act, window: &Window, cx: &mut Context<Self>) {
        // The last result belongs to the last action; leaving it up read as this one's (Mac mini).
        self.state.notice = None;
        let title = |p: &Self, id: &str| p.state.title(id);
        let (method, params, opts, ok) = match &act {
            Act::Restore(id) => (
                "task.unarchive",
                json!({"id": id}),
                CallOptions::default(),
                tf!("已恢复「{}」", "Restored “{}”", title(self, id)),
            ),
            Act::Preview(id) => (
                "task.delete",
                json!({"id": id}),
                CallOptions {
                    dry_run: true,
                    ..CallOptions::default()
                },
                String::new(),
            ),
            Act::Delete(id) | Act::Discard(id) => (
                "task.delete",
                if matches!(act, Act::Discard(_)) {
                    json!({"id": id, "force": true})
                } else {
                    json!({"id": id})
                },
                CallOptions {
                    confirmed: true,
                    ..CallOptions::default()
                },
                tf!("已彻底删除「{}」", "Deleted “{}” for good", title(self, id)),
            ),
        };
        let task = nav::store(cx).read(cx).call(method, &params, &opts, cx);
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let res = task.await;
            if let (Act::Delete(id), Err(e)) = (&act, &res)
                && let Ok(Some(left)) =
                    this.update(cx, |_, cx| leftovers::of(e, nav::store(cx).read(cx).data()))
            {
                let _ = cx.update_window(window, |_, window, cx| {
                    Self::ask(this.clone(), id.clone(), left, window, cx);
                });
                return;
            }
            let _ = this.update(cx, |p, cx| {
                // After a failure nothing changed here, and a reload that fails too would replace
                // why this one did (Mac mini: "Loading archive failed" after a restore).
                let reload = res.is_ok() && !matches!(act, Act::Preview(_));
                match (&act, res) {
                    (Act::Preview(id), Ok(v)) => p.state.armed_with(id, &v),
                    (_, Ok(_)) => p.state.notice = Some((ok, false)),
                    (Act::Restore(_), Err(e)) => {
                        p.state.notice = Some((failed(t!("恢复", "Restore"), &e), true));
                    }
                    (_, Err(e)) => p.state.notice = Some((failed(t!("删除", "Delete"), &e), true)),
                }
                if reload {
                    Self::load(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The files a delete would lose, and whether they may go.
    fn ask(page: WeakEntity<Self>, id: String, left: Vec<Left>, window: &mut Window, cx: &mut App) {
        let call = Call::new("task.delete", json!({"id": id}), "");
        let discard: Send = Rc::new(move |_, window, cx| {
            let act = Act::Discard(id.clone());
            let _ = page.update(cx, |p, cx| p.act(act, window, cx));
        });
        leftovers_view::open(left, &call, discard, window, cx);
    }

    fn entry(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let e = &self.state.entries[i];
        let id = e.root.id.clone();
        let armed = self
            .state
            .armed
            .as_ref()
            .filter(|(a, _)| *a == id)
            .map(|(_, s)| s.clone());
        let muted = Tone::Muted.hsla(cx);
        let (rid, did) = (id.clone(), id.clone());
        v_flex()
            .id(SharedString::from(format!("archived-{id}")))
            .test_support()
            .aria_label(SharedString::from(e.root.title.clone()))
            .gap_1()
            .p_3()
            .rounded(px(6.))
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(e.root.title.clone()))
                    .child(
                        parts::secondary(
                            SharedString::from(format!("restore-{id}")),
                            t!("恢复", "Restore"),
                            cx,
                        )
                        .on_click(cx.listener(move |p, _, window, cx| {
                            let act = p.state.restore(&rid);
                            p.act(act, window, cx);
                        })),
                    )
                    .child(
                        parts::secondary(
                            SharedString::from(format!("delete-{id}")),
                            if armed.is_some() {
                                t!("确认彻底删除", "Confirm delete for good")
                            } else {
                                t!("删除", "Delete")
                            },
                            cx,
                        )
                        .on_click(cx.listener(move |p, _, window, cx| {
                            let act = p.state.delete(&did);
                            p.act(act, window, cx);
                        })),
                    ),
            )
            .children(e.kids.iter().map(|(depth, k)| {
                #[allow(clippy::cast_precision_loss)] // depths are tiny.
                let indent = *depth as f32 * 16.;
                div()
                    .pl(px(indent))
                    .text_sm()
                    .text_color(muted)
                    .child(format!("└ {}", k.title))
            }))
            .children(armed.map(|s| {
                div()
                    .id(SharedString::from(format!("armed-{id}")))
                    .test_support()
                    .aria_label(SharedString::from(s.clone()))
                    .text_sm()
                    .text_color(Tone::NeedsYou.hsla(cx))
                    .child(tf!(
                        "{s}。按“确认彻底删除”继续，删了不能恢复",
                        "{s}. Press “Confirm delete for good” to go on; this cannot be undone"
                    ))
            }))
    }
}

fn parse(v: &Value) -> Vec<Node> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Tree {
        nodes: Vec<Node>,
    }
    Tree::deserialize(v).unwrap_or_default().nodes
}

impl Render for ArchivePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list: Vec<_> = (0..self.state.entries.len())
            .map(|i| self.entry(i, cx).into_any_element())
            .collect();
        let empty = (self.loaded && list.is_empty()).then(|| {
            div()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("没有归档的任务", "No archived tasks"))
        });
        let notice = self.state.notice.clone().map(|(text, error)| {
            parts::closable(
                "archive-notice",
                div()
                    .id("archive-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_sm()
                    .text_color(if error { Tone::Caution } else { Tone::Muted }.hsla(cx))
                    .child(text),
                error,
                cx.listener(|this, _, _, cx| {
                    this.state.notice = None;
                    cx.notify();
                }),
                cx,
            )
        });
        v_flex()
            .id("archive")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(div().text_lg().child(if self.loaded {
                tf!("已归档（{}）", "Archived ({})", self.state.entries.len())
            } else {
                t!("已归档", "Archived").to_owned()
            }))
            .children(notice)
            .children(empty)
            .children(list)
    }
}
