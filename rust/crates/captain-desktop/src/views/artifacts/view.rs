//! The library's 成品 shelf (route `Artifacts`): what every task made, newest first, and the open
//! one on the right with its text when it is a file. Its button opens it where it lives: a PR or a
//! hosted report in the browser, a file in the person's editor.

use gpui_kit::component::input::InputState;
use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Entity, ScrollHandle, SharedString, Subscription,
    TestSupportExt as _, Window, base::text::TextView,
};
use serde_json::json;

use super::model::{Artifact, Open, matches, open_of, outputs, parse_list, refresh_on};
use super::preview::{self, Preview};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::store::model::Data;
use crate::t;
use crate::ui::open_path;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::library::view::{self as library, Line};
use crate::views::library::{self as shelves, Shelf};
use captain_client::CallOptions;

/// Builds the page for the `Artifacts` route.
pub fn page(_route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| ArtifactsView::new(window, cx)).into()
}

/// What the article shows under the title.
enum Body {
    Reading,
    Text(Entity<TextViewState>),
    Note(&'static str),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct ArtifactsView {
    search: Entity<InputState>,
    scroll: ScrollHandle,
    items: Vec<Artifact>,
    listed: bool,
    /// The one on the right, by id.
    open: Option<String>,
    body: Body,
    error: Option<SharedString>,
    /// Why the button did not open the file. Gone when the person leaves: the frame keeps the page.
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

fn task_title<'a>(a: &Artifact, data: &'a Data) -> &'a str {
    data.node(&a.task_id).map_or("", |n| n.title.as_str())
}

impl ArtifactsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("搜标题和任务", "Search titles and tasks"))
        });
        let store = nav::store(cx);
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                let n = events(store.read(cx));
                if n != this.seen {
                    this.seen = n;
                    Self::load(cx);
                }
            }),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe(&nav::navigator(cx), |this, _, _: &nav::Moved, cx| {
                if this.not_opened.take().is_some() {
                    cx.notify();
                }
            }),
        ];
        Self::load(cx);
        Self {
            search,
            scroll: ScrollHandle::new(),
            items: Vec::new(),
            listed: false,
            open: None,
            body: Body::Reading,
            error: None,
            not_opened: None,
            seen: events(store.read(cx)),
            _subs: subs,
        }
    }

    fn load(cx: &mut Context<Self>) {
        let task =
            nav::store(cx)
                .read(cx)
                .call("artifact.list", &json!({}), &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await.and_then(parse_list);
            let _ = this.update(cx, |this, cx| {
                match reply {
                    Ok(items) => this.set(outputs(items), cx),
                    Err(e) => this.error = Some(crate::views::problem::reason(&e).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set(&mut self, items: Vec<Artifact>, cx: &mut Context<Self>) {
        self.error = None;
        self.listed = true;
        let was = self.shown().cloned();
        self.items = items;
        // The open one stays, and what is being read with it, unless it changed or went away.
        if self.shown().is_none() {
            self.open = self.items.first().map(|a| a.id.clone());
        }
        if self.shown() != was.as_ref() {
            self.read(cx);
        }
    }

    fn shown(&self) -> Option<&Artifact> {
        let open = self.open.as_deref()?;
        self.items.iter().find(|a| a.id == open)
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        if self.open.as_ref() != Some(&id) {
            self.open = Some(id);
            self.not_opened = None;
        }
        // Again on a second click too: the file may have changed.
        self.read(cx);
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.shown() else {
            return;
        };
        let id = a.id.clone();
        self.body = match open_of(a) {
            Open::Url(_) => Body::Note(t!(
                "它在网上，点右上角打开。",
                "It is on the web; open it at the top right."
            )),
            Open::Wiki(_) => Body::Note(""),
            Open::Text(text) => Body::Text(cx.new(|cx| TextViewState::markdown(&text, cx))),
            Open::File(made) => {
                let file = open_path::find_made(&made, cx);
                let read = cx.background_spawn(async move {
                    match file.await {
                        Ok(Some(path)) => preview::read(&path),
                        Ok(None) => Preview::Missing,
                        // The button says why.
                        Err(_) => Preview::Elsewhere,
                    }
                });
                cx.spawn(async move |this, cx| {
                    let got = read.await;
                    let _ = this.update(cx, |this, cx| {
                        // Another one was opened meanwhile.
                        if this.open.as_ref() == Some(&id) {
                            this.body = match got {
                                Preview::Text(md) => {
                                    Body::Text(cx.new(|cx| TextViewState::markdown(&md, cx)))
                                }
                                Preview::Elsewhere => Body::Note(t!(
                                    "这里显示不了它，点右上角打开。",
                                    "It cannot be shown here; open it at the top right."
                                )),
                                Preview::Missing => Body::Note(t!(
                                    "文件已经不在了。",
                                    "The file is no longer there."
                                )),
                            };
                            cx.notify();
                        }
                    });
                })
                .detach();
                Body::Reading
            }
        };
    }

    fn go_to(&mut self, open: &Open, cx: &mut Context<Self>) {
        self.not_opened = None;
        cx.notify();
        match open {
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
            Open::Wiki(_) | Open::Text(_) => {}
        }
    }

    fn list(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let words = self.search.read(cx).value();
        let store = nav::store(cx);
        let data = store.read(cx).data();
        let found = self
            .items
            .iter()
            .filter(|a| matches(a, task_title(a, data), &words));
        let rows: Vec<_> = found
            .enumerate()
            .map(|(i, a)| {
                let line = Line {
                    kind: a.kind_label().into(),
                    when: shelves::when(&a.created_at),
                    title: a.name().to_owned().into(),
                    sub: Some(task_title(a, data).to_owned()).filter(|t| !t.is_empty()),
                    old: false,
                    open: self.open.as_ref() == Some(&a.id),
                };
                let id = a.id.clone();
                library::row(("output-row", i), &line, cx)
                    .test_support()
                    .aria_label(line.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        if !rows.is_empty() || !self.listed {
            return rows;
        }
        let none = if self.items.is_empty() {
            t!("还没有成品", "No outputs yet")
        } else {
            t!("没找到", "Not found")
        };
        vec![library::note(none, cx)]
    }

    fn article(&self, cx: &Context<Self>) -> AnyElement {
        let error = self.error.clone().map(|e| library::note(e, cx));
        let Some(a) = self.shown() else {
            return error.unwrap_or_else(|| library::note("", cx));
        };
        let open = open_of(a);
        let label = match &open {
            Open::Url(_) => Some(t!("在浏览器里打开", "Open in the browser")),
            Open::File(_) => Some(t!("打开文件", "Open the file")),
            Open::Wiki(_) | Open::Text(_) => None,
        };
        let button = label.map(|label| {
            parts::secondary("output-open", label, cx)
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(&open, cx)))
                .into_any_element()
        });
        let store = nav::store(cx);
        let data = store.read(cx).data();
        let mut meta = vec![
            a.kind_label().to_owned(),
            shelves::author(&a.created_by, data),
            shelves::when(&a.created_at),
        ];
        if a.state == "draft" {
            meta.push(t!("草稿", "draft").to_owned());
        }
        let body = match &self.body {
            Body::Reading => library::note(t!("读取中…", "Loading…"), cx),
            Body::Text(text) => TextView::new(text).into_any_element(),
            Body::Note(n) => gpui_kit::div()
                .id("output-note")
                .test_support()
                .aria_label(*n)
                .text_color(Tone::Muted.hsla(cx))
                .child(*n)
                .into_any_element(),
        };
        let task = data.node(&a.task_id).map(|n| {
            let role = t!("做出它的任务", "Made by this task");
            library::task_link("output-task".into(), &n.id, n.title.clone(), role, cx)
        });
        let content = [
            error,
            Some(library::head(a.name(), meta.join(" · "), button, cx)),
            self.not_opened.clone().map(|e| {
                gpui_kit::div()
                    .id("output-not-opened")
                    .test_support()
                    .aria_label(e.clone())
                    .text_color(Tone::NeedsYou.hsla(cx))
                    .child(e)
                    .into_any_element()
            }),
            Some(body),
            library::related(task.into_iter().collect(), cx),
        ];
        library::article(&a.id, content.into_iter().flatten())
    }
}

impl Render for ArtifactsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list(cx);
        let article = self.article(cx);
        library::shelf(
            Shelf::Outputs,
            &self.search,
            &self.scroll,
            list,
            article,
            window,
            cx,
        )
        .id("artifacts")
    }
}
