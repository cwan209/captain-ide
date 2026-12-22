//! The 换仓库… dialog of [`super::repo`]: the workspace's repositories as one pick, the current
//! one filled.

use captain_client::CallOptions;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, TestSupportExt as _, Window, div};
use serde_json::json;

use super::forms_view::Send;
use super::repo::{Change, Place, SHOWN, change, places, shown, started};
use crate::app::nav;
use crate::store::model::{Data, Node};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::captain::mode;
use crate::views::failed;
use crate::{t, tf};

struct RepoPick {
    d: Data,
    n: Node,
    send: Send,
    /// `None` until `system.repos` answers.
    places: Option<Vec<Place>>,
    failure: Option<String>,
    /// Why the last pick did nothing.
    refused: Option<String>,
    search: Entity<InputState>,
}

pub fn open_repo(d: &Data, n: &Node, send: Send, window: &mut Window, cx: &mut App) {
    let (d, n) = (d.clone(), n.clone());
    let heading = tf!("「{}」在哪个仓库里做？", "Which repo is “{}” in?", n.title);
    let body = cx.new(|cx| RepoPick::new(d, n, send, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        // Enter while searching closed the dialog with nothing picked.
        dialog
            .title(heading.clone())
            .on_ok(|_, _, _| false)
            .child(body.clone())
            .footer(
                h_flex().justify_end().child(
                    parts::secondary("form-cancel", t!("取消", "Cancel"), cx)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

impl RepoPick {
    fn new(d: Data, n: Node, send: Send, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("搜仓库名", "Search repos by name"))
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let store = nav::store(cx);
        let mut connects = store.read(cx).data().connects;
        cx.observe(&store, move |p, store, cx| {
            let now = store.read(cx).data().connects;
            if std::mem::replace(&mut connects, now) != now && p.places.is_none() {
                p.failure = None;
                Self::list(cx);
            }
        })
        .detach();
        Self::list(cx);
        Self {
            d,
            n,
            send,
            places: None,
            failure: None,
            refused: None,
            search,
        }
    }

    fn list(cx: &mut Context<Self>) {
        let task =
            nav::store(cx)
                .read(cx)
                .call("system.repos", &json!({}), &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                match r {
                    Ok(v) => p.places = Some(places(&v)),
                    Err(e) => p.failure = Some(failed(t!("查仓库", "List repos"), &e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, to: &Place, window: &mut Window, cx: &mut Context<Self>) {
        // As it is now: agents write the task while the dialog is open.
        let store = nav::store(cx);
        self.d = store.read(cx).data().clone();
        if let Some(n) = self.d.node(&self.n.id) {
            self.n = n.clone();
        }
        let (pause, text) = match change(&self.d, &self.n, to) {
            Some(Change::Tell { pause, text }) => (pause, text),
            Some(Change::Update(call)) => {
                window.close_dialog(cx);
                return (self.send)(vec![call], window, cx);
            }
            None => return window.close_dialog(cx),
        };
        let Some(pause) = pause else {
            window.close_dialog(cx);
            return mode::say(text, cx);
        };
        let opts = CallOptions::default();
        let task = store.read(cx).call(pause.method, &pause.params, &opts, cx);
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(_) => {
                    window.close_dialog(cx);
                    mode::say(text, cx);
                }
                // Nothing was sent: the dialog stays, so the person can pick again.
                Err(e) => {
                    this.refused = Some(failed(t!("停下旧任务", "Pause the old task"), &e));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for RepoPick {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = |id: &'static str, text: String, tone: Tone, cx: &App| {
            div()
                .id(id)
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_sm()
                .text_color(tone.hsla(cx))
                .child(text)
        };
        let col = v_flex().gap_2();
        if let Some(f) = &self.failure {
            return col.child(note("repo-failure", f.clone(), Tone::NeedsYou, cx));
        }
        let Some(all) = &self.places else {
            let text = t!("查仓库…", "Listing repos…").to_owned();
            return col.child(note("repo-loading", text, Tone::Muted, cx));
        };
        let many = all.len() > SHOWN;
        let query = self.search.read(cx).value().to_string();
        let (list, more) = shown(all, if many { &query } else { "" });
        let now = Place::of(&self.n);
        let mut row = h_flex().gap_1().flex_wrap();
        for place in list {
            let to = place.clone();
            let id = SharedString::from(match place {
                Place::Workspace => "repo-workspace".to_owned(),
                Place::Repo(r) => format!("repo-{r}"),
                Place::None => "repo-none".to_owned(),
            });
            row = row.child(
                parts::choice(id, place.label(), *place == now, cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.pick(&to, window, cx))),
            );
        }
        col.when(many, |c| {
            c.child(Input::new(&self.search).id("repo-search"))
        })
        .child(row)
        .when(more > 0, |c| {
            let text = tf!(
                "还有 {more} 个没显示，用搜索框找",
                "{more} more not shown; use the search box"
            );
            c.child(note("repo-more", text, Tone::Muted, cx))
        })
        .when_some(self.refused.clone(), |c, why| {
            c.child(note("repo-refused", why, Tone::NeedsYou, cx))
        })
        .when(started(&self.d, &self.n), |c| {
            let text = t!(
                "已经开工了：选了别的，Captain 会在那里重建这个任务，旧的归档",
                "Work has started: pick another and Captain makes the task again there and archives this one"
            );
            c.child(note("repo-started", text.to_owned(), Tone::Muted, cx))
        })
    }
}
