//! What a task made, at the top of the 产出 page (Luke 12/25: the things themselves before the
//! words about them): its pages on this Mac, pull requests, files and pictures, each one press from
//! being opened.

use std::path::Path;
use std::time::Duration;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, SharedString, Subscription, Task,
    TestSupportExt as _, Window, div, rems,
};

use super::model::Reply;
use super::sites::{self, Site};
use crate::store::Store;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu::Say;
use crate::views::task::files_view::FilesPanel;
use crate::views::task::prs_view::PrStrip;
use crate::{t, tf};

/// A server is started or stopped without any news of it.
const AGAIN: Duration = Duration::from_secs(5);

pub struct Made {
    prs: Entity<PrStrip>,
    files: Entity<FilesPanel>,
    /// With whether something answers there; `None` until that is known.
    sites: Vec<(Site, Option<bool>)>,
    /// The command that starts them, when the agent named one.
    start: Option<String>,
    asking: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl std::fmt::Debug for Made {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Made")
            .field("sites", &self.sites)
            .finish_non_exhaustive()
    }
}

impl Made {
    pub fn new(
        store: Entity<Store>,
        prs: Entity<PrStrip>,
        say: Say,
        cx: &mut Context<Self>,
    ) -> Self {
        let files = cx.new(|_| FilesPanel::boxed(store, say));
        let subs = [
            cx.observe(&prs, |_, _, cx| cx.notify()),
            cx.observe(&files, |_, _, cx| cx.notify()),
        ];
        Self {
            prs,
            files,
            sites: Vec::new(),
            start: None,
            asking: None,
            _subs: subs,
        }
    }

    /// Called on every draw of the page, so nothing is asked while nobody looks.
    pub fn follow(&mut self, task: &str, cx: &mut Context<Self>) {
        self.files.update(cx, |f, cx| f.follow(task, cx));
        if self.asking.is_some() || self.sites.is_empty() {
            return;
        }
        let sites: Vec<Site> = self.sites.iter().map(|s| s.0.clone()).collect();
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answers = cx
                .background_spawn(async move {
                    let ask = |s: Site| {
                        let up = Some(s.answers());
                        (s, up)
                    };
                    sites.into_iter().map(ask).collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for (site, up) in &mut this.sites {
                    if let Some(new) = answers.iter().find(|a| a.0 == *site) {
                        *up = new.1;
                    }
                }
                cx.notify();
            });
            cx.background_executor().timer(AGAIN).await;
            // Drawn again, the page asks again.
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                cx.notify();
            });
        }));
    }

    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.files.update(cx, |f, _| f.rest());
    }

    /// The agent's closing words, which name the pages, and those of its subtasks.
    pub fn read(&mut self, words: &str, below: &[Reply], cx: &mut Context<Self>) {
        let sites = sites::read(words);
        let below = below.iter().map(|r| r.text.as_str());
        let start = sites::start(words).or_else(|| sites::start_below(&sites, below));
        if self.start != start {
            self.start = start;
            cx.notify();
        }
        if self.sites.iter().map(|s| &s.0).eq(&sites) {
            return;
        }
        self.sites = sites.into_iter().map(|s| (s, None)).collect();
        self.asking = None;
        cx.notify();
    }

    /// The web page among its files, if one is to be shown.
    #[must_use]
    pub fn page<'a>(&self, cx: &'a App) -> Option<&'a Path> {
        self.files.read(cx).page()
    }

    #[must_use]
    pub fn is_empty(&self, cx: &App) -> bool {
        self.sites.is_empty() && self.files.read(cx).is_empty() && !self.prs.read(cx).has_rows(cx)
    }

    /// What to type to have the page there again.
    fn starts_with(&self, command: &str, cx: &App) -> AnyElement {
        let whole = sites::from_anywhere(command, self.files.read(cx).dir());
        h_flex()
            .id("result-start")
            .test_support()
            .aria_label(SharedString::from(whole.clone()))
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!(
                        "在终端启动：{command}",
                        "Start it in a terminal: {command}"
                    )),
            )
            .child(
                parts::primary("result-start-copy", t!("复制完整命令", "Copy full command"))
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(whole.clone()));
                    }),
            )
            .into_any_element()
    }

    fn site(n: usize, site: &Site, up: Option<bool>, cx: &App) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("result-site-{what}{n}"));
        let (note, tone) = match up {
            // Which program it is cannot be told from here.
            Some(true) => (
                t!("这个地址现在能打开", "This address answers now"),
                Tone::Success,
            ),
            Some(false) => (t!("现在没在运行", "Not running now"), Tone::Muted),
            None => ("", Tone::Muted),
        };
        let url = site.url.clone();
        // Nothing is there to open while it does not run, or before that is known (real runs, 12/25).
        let open = (up == Some(true)).then(|| {
            let open = parts::primary(id("open-"), t!("打开", "Open")).xsmall();
            open.on_click(move |_, _, cx| cx.open_url(&url))
        });
        h_flex()
            .id(id(""))
            .test_support()
            .aria_label(SharedString::from(format!("{} {note}", site.name())))
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(site.name().to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(tone.hsla(cx))
                    .child(note),
            )
            .children(open)
            .into_any_element()
    }
}

/// One kind of thing, named at the left.
fn kind(name: &'static str, first: bool, inside: impl IntoElement, cx: &App) -> AnyElement {
    h_flex()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .when(!first, |d| {
            d.border_t_1().border_color(Tone::Border.hsla(cx))
        })
        .child(
            div()
                .flex_none()
                .w(rems(2.5))
                .pt(rems(0.125))
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(inside))
        .into_any_element()
}

impl Render for Made {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<(&'static str, AnyElement)> = Vec::new();
        if !self.sites.is_empty() {
            let sites = self.sites.iter().enumerate();
            let sites = sites.map(|(n, (s, up))| Self::site(n, s, *up, cx));
            let down = self.sites.iter().any(|(_, up)| *up == Some(false));
            let start = self.start.as_ref().filter(|_| down);
            let start = start.map(|c| self.starts_with(c, cx));
            let sites = v_flex().gap_1().children(sites).children(start);
            rows.push((t!("网站", "Site"), sites.into_any_element()));
        }
        if self.prs.read(cx).has_rows(cx) {
            rows.push(("PR", self.prs.clone().into_any_element()));
        }
        if !self.files.read(cx).is_empty() {
            rows.push((t!("文件", "Files"), self.files.clone().into_any_element()));
        }
        let rows = rows.into_iter().enumerate();
        let rows: Vec<_> = rows.map(|(i, (n, e))| kind(n, i == 0, e, cx)).collect();
        v_flex()
            .id("result-made")
            .test_support()
            .rounded_lg()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .overflow_hidden()
            .children(rows)
    }
}
