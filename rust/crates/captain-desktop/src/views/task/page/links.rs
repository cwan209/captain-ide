//! The links panel of the task page: fetched, opened and changed.

use captain_client::CallOptions;
use gpui_kit::{Context, Entity, Focusable as _, TestSupportExt as _};

use super::{TaskPage, notice, page, shipped};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::open_path;
use crate::ui::tone::Tone;
use crate::views::task::links::{Artifact, WikiPage, fetches, groups, parse};
use crate::views::task::links_view::{LinkEvent, LinksPanel};

impl TaskPage {
    pub(super) fn fetch_links(&mut self, cx: &mut Context<Self>) {
        let [(m1, p1), (m2, p2)] = fetches(&self.root);
        let store = self.store.read(cx);
        let made = store.call(m1, &p1, &CallOptions::default(), cx);
        let used = store.call(m2, &p2, &CallOptions::default(), cx);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let made: Vec<Artifact> = made.await.map(|v| parse(&v)).unwrap_or_default();
            let used: Vec<WikiPage> = used.await.map(|v| parse(&v)).unwrap_or_default();
            let (mut history, mut cursor) = (Vec::new(), None);
            for _ in 0..shipped::MAX_PAGES {
                let call = shipped::history_call(&root, cursor.as_deref());
                let Ok(page) = this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(call.method, &call.params, &CallOptions::default(), cx)
                }) else {
                    return;
                };
                let (items, next) = page
                    .await
                    .map(|v| shipped::read_page(&v))
                    .unwrap_or_default();
                history.extend(items);
                cursor = next;
                if cursor.is_none() {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let data = this.store.read(cx).data().clone();
                let title = |id: &str| data.node(id).map(|n| n.title.clone());
                let g = groups(&root, &made, &used, &title);
                let g = shipped::merge(g, &shipped::read(&history));
                let g = shipped::without_known_prs(g, &made);
                this.links.update(cx, |l, cx| l.set_groups(g, cx));
            });
        })
        .detach();
    }

    pub(super) fn link_event(
        &mut self,
        _: Entity<LinksPanel>,
        ev: &LinkEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            LinkEvent::Wiki(slug) => nav::go(
                Route::Wiki {
                    slug: Some(slug.clone()),
                },
                cx,
            ),
            LinkEvent::Task(id) => {
                let to = Route::opening(self.store.read(cx).data(), id);
                nav::go(to, cx);
            }
            LinkEvent::File(made) => {
                let opened = open_path::open_made(made, cx);
                cx.spawn(async move |this, cx| {
                    if let Some((text, tone)) = opened.await {
                        let _ = this.update(cx, |p, cx| {
                            p.not_opened = Some(text.clone().into());
                            p.say(text, tone == Tone::NeedsYou, cx);
                        });
                    }
                })
                .detach();
            }
        }
    }

    /// The task's code in the person's editor (`super::editor`), at the file the code tab shows:
    /// the editor gets the folder too, so one button does both. The notice says which editor.
    pub(super) fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        let shown = (self.tab == TaskTab::Code)
            .then(|| self.tabs.code.as_ref()?.read(cx).editor_target(cx))
            .flatten();
        let (file, line) = shown.map_or((None, None), |(f, l)| (Some(f), l));
        let task = super::editor::open(&self.store, &self.selected(cx), file, line, cx);
        cx.spawn(async move |this, cx| {
            let (text, tone) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some((text.into(), tone));
                cx.notify();
                this.fade_notice(cx);
            });
        })
        .detach();
    }
}
