//! What the chat's links lead to: the names the app knows (`refs`), kept up to date with the
//! store, and what a click opens.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use captain_client::CallOptions;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Task};
use serde_json::json;

use super::path_links::paths_in;
use super::refs::{self, Known};
use super::view::CaptainPanel;
use crate::app::nav;
use crate::app::routes::Route;
use crate::app::strip;
use crate::store::Store;
use crate::tf;
use crate::ui::paths::{Made, PathRef, Target, resolve};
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
    /// The paths in the chat that are files.
    files: BTreeSet<String>,
    /// What `files` was last looked up for.
    looked_up: Option<LookUp>,
    /// Replaced, and so dropped, by a newer look-up.
    looking: Option<Task<()>>,
}

/// Paths as written in the chat, and the folders they may start in. The number of messages is in
/// it so that a new one looks again: Captain may have made a file it named before.
#[derive(Debug, PartialEq, Eq)]
struct LookUp {
    paths: BTreeMap<String, PathRef>,
    roots: Vec<PathBuf>,
    messages: usize,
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
        known.only_files(self.files.clone());
        let changed = known != self.known;
        self.known = known;
        changed
    }

    /// Looks up which paths in the chat are files, off the UI thread, if that may have changed. A
    /// file named in passing that is nowhere stays plain text.
    pub fn read_files<'a>(
        &mut self,
        chat: impl Iterator<Item = &'a str>,
        cx: &mut Context<CaptainPanel>,
    ) {
        let mut messages = 0;
        let paths = chat.inspect(|_| messages += 1).flat_map(paths_in).collect();
        let look_up = LookUp {
            paths,
            roots: open_path::captain_roots(cx),
            messages,
        };
        if self.looked_up.as_ref() == Some(&look_up) {
            return;
        }
        let (paths, roots) = (look_up.paths.clone(), look_up.roots.clone());
        self.looked_up = Some(look_up);
        let found = cx.background_spawn(async move {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            paths
                .into_iter()
                .filter(|(_, p)| {
                    resolve(std::slice::from_ref(p), &roots, home.as_deref()).is_some()
                })
                .map(|(written, _)| written)
                .collect::<BTreeSet<_>>()
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.links().files = found;
                this.sync_links(cx);
            });
        }));
    }

    /// Asks the daemon for the tasks' pull requests again if there may be new ones.
    pub fn read_prs(&mut self, store: &Entity<Store>, cx: &mut Context<CaptainPanel>) {
        let at = store.read(cx).data().artifact_news();
        if self.prs_at == Some(at) {
            return;
        }
        self.prs_at = Some(at);
        let params = json!({"kind": "pr"});
        let task = store
            .read(cx)
            .call("artifact.list", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                // Without them only the numbers of those pull requests stay plain text; asked
                // again at the next news.
                let Ok(list) = reply else {
                    this.links().prs_at = None;
                    return;
                };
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
    open_with(url, cx, |target, cx| {
        open_path::look(target, open_path::captain_roots(cx), cx)
    })
}

/// [`open`] for a text that no view has a place for notices in: the strip says how it went. A
/// relative file starts in `base`, the folder of the text, before where the chat's may.
pub fn follow(url: &str, base: Option<PathBuf>, cx: &mut App) {
    let opened = open_with(url, cx, |target, cx| {
        let roots = base.into_iter().chain(open_path::captain_roots(cx));
        open_path::look(target, roots.collect(), cx)
    });
    cx.spawn(async move |cx| {
        if let Some((text, tone)) = opened.await {
            cx.update(|cx| match tone {
                Tone::NeedsYou => strip::failed(text, cx),
                _ => strip::say(text, cx),
            });
        }
    })
    .detach();
}

/// [`open`] for a text about task `task`: a relative file starts where the task works.
pub fn open_in_task(url: &str, task: &str, cx: &mut App) -> Task<Option<(String, Tone)>> {
    let task_id = task.to_owned();
    open_with(url, cx, |target, cx| match target {
        Target::File(files) => {
            let Some(PathRef { path, line }) = files.into_iter().next() else {
                return Task::ready(None);
            };
            let path = line.map_or_else(|| path.clone(), |n| format!("{path}:{n}"));
            open_path::open_made(&Made { path, task_id }, cx)
        }
        url @ Target::Url(_) => open_path::open(url, Vec::new(), cx),
    })
}

/// What an agent's link may lead to; `go` opens what is no task.
fn open_with(
    url: &str,
    cx: &mut App,
    go: impl FnOnce(Target, &mut App) -> Task<Option<(String, Tone)>>,
) -> Task<Option<(String, Tone)>> {
    if let Some(id) = refs::task_id(url) {
        let store = nav::store(cx);
        let nodes = &store.read(cx).data().nodes;
        let full = refs::full_id(id, nodes.iter().map(|n| n.id.as_str())).map(str::to_owned);
        let Some(full) = full else {
            let text = tf!("找不到任务 {id}", "No such task: {id}");
            return Task::ready(Some((text, Tone::NeedsYou)));
        };
        let to = Route::opening(store.read(cx).data(), &full);
        nav::go(to, cx);
        return Task::ready(None);
    }
    match paths::from_uri(paths::without_part(url)) {
        Some(target) => go(target, cx),
        None => Task::ready(Some((
            tf!(
                "只能打开任务、网页和文件，这个不行：{url}",
                "Only tasks, web pages and files open, not {url}"
            ),
            Tone::NeedsYou,
        ))),
    }
}
