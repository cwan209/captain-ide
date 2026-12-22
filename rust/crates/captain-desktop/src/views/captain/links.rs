//! What the chat's links lead to: the names the app knows (`refs`), kept up to date with the
//! store, and what a click opens.

use captain_client::CallOptions;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Task};
use serde_json::json;

use super::refs::{self, Known};
use super::view::CaptainPanel;
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::tf;
use crate::ui::tone::Tone;
use crate::ui::{open_path, paths};
use crate::views::status::Status;
use crate::views::task::links::{Artifact, parse};

#[derive(Debug, Default)]
pub struct Links {
    pub known: Known,
    /// Addresses of the pull requests tasks opened.
    prs: Vec<String>,
    /// The store's count of artifact events `prs` was last read at.
    prs_at: Option<u64>,
}

impl Links {
    /// Reads the tasks and the conversation again; true when what is known changed.
    pub fn sync<'a>(
        &mut self,
        store: &Entity<Store>,
        chat: impl Iterator<Item = &'a str>,
        cx: &App,
    ) -> bool {
        let data = store.read(cx).data();
        let nodes = &data.nodes;
        let mut known = Known::new(nodes.iter().map(|n| (n.id.as_str(), n.title.as_str())));
        for url in &self.prs {
            known.read_addresses(url);
        }
        for n in nodes {
            known.read_addresses(&n.brief);
            known.stands(&n.id, Status::of(data, n).shape());
        }
        for text in chat {
            known.read_addresses(text);
        }
        let changed = known != self.known;
        self.known = known;
        changed
    }

    /// Asks the daemon for the tasks' pull requests again if there may be new ones.
    pub fn read_prs(&mut self, store: &Entity<Store>, cx: &mut Context<CaptainPanel>) {
        let bumps = &store.read(cx).data().bumps;
        let at = bumps.get("artifact").copied().unwrap_or(0);
        if self.prs_at == Some(at) {
            return;
        }
        self.prs_at = Some(at);
        let params = json!({"kind": "pr"});
        let task = store
            .read(cx)
            .call("artifact.list", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            // Without them only the numbers of those pull requests stay plain text.
            let Ok(list) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.links().prs = parse::<Artifact>(&list)
                    .into_iter()
                    .map(|a| a.target)
                    .collect();
                this.sync_links(cx);
            });
        })
        .detach();
    }
}

/// A clicked link: a task's page here, the web in the browser, a file in the editor. Resolves to
/// the notice to show, if any.
pub fn open(url: &str, cx: &mut App) -> Task<Option<(String, Tone)>> {
    if let Some(id) = refs::task_id(url) {
        let store = nav::store(cx);
        let nodes = &store.read(cx).data().nodes;
        let full = refs::full_id(id, nodes.iter().map(|n| n.id.as_str())).map(str::to_owned);
        let Some(full) = full else {
            let text = tf!("找不到任务 {id}", "No such task: {id}");
            return Task::ready(Some((text, Tone::NeedsYou)));
        };
        nav::go(Route::task(full), cx);
        return Task::ready(None);
    }
    match paths::from_uri(url) {
        Some(target) => open_path::open(target, open_path::captain_roots(cx), cx),
        None => Task::ready(Some((
            tf!(
                "只能打开任务、网页和文件，这个不行：{url}",
                "Only tasks, web pages and files open, not {url}"
            ),
            Tone::NeedsYou,
        ))),
    }
}
