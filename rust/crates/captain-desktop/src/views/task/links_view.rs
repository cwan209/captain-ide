//! The workspace tab's right column, drawn from [`super::links`]: groups of links, a PR's status
//! line under it with 打开 / 刷新. A URL opens in the person's browser; a wiki page or another
//! task goes back to the page as a [`LinkEvent`].

use std::collections::HashMap;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, Context, EventEmitter, SharedString, TestSupportExt as _, Window, div};

use super::links::{Group, Link, Open};
use crate::t;
use crate::ui::parts;
use crate::ui::paths::Made;
use crate::ui::tone::Tone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    Wiki(String),
    Task(String),
    /// A file or folder the task made, by the path it was given.
    File(Made),
    /// Ask the daemon for this PR's latest status (`source.pr`).
    RefreshPr(String),
}

#[derive(Debug, Default)]
pub struct LinksPanel {
    groups: Vec<Group>,
    /// PR URL → its status line.
    prs: HashMap<String, (String, Tone)>,
}

impl EventEmitter<LinkEvent> for LinksPanel {}

impl LinksPanel {
    pub fn set_groups(&mut self, groups: Vec<Group>, cx: &mut Context<Self>) {
        self.groups = groups;
        cx.notify();
    }

    pub fn set_pr(&mut self, url: &str, line: Option<(String, Tone)>, cx: &mut Context<Self>) {
        match line {
            Some(l) => self.prs.insert(url.to_owned(), l),
            None => self.prs.remove(url),
        };
        cx.notify();
    }

    #[must_use]
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    fn link(&self, l: &Link, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = l.open.clone();
        let clickable = open != Open::None;
        let title = div()
            .id(SharedString::from(format!("link-{}", l.id)))
            .test_support()
            .aria_label(SharedString::from(l.label.clone()))
            .text_sm()
            .when(l.tone.is_none(), gpui_kit::Styled::truncate)
            .text_color(
                l.tone
                    .unwrap_or(if clickable { Tone::Text } else { Tone::Muted })
                    .hsla(cx),
            )
            .when(clickable, |d| {
                d.cursor_pointer().hover(gpui_kit::Styled::underline)
            })
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| match &open {
                Open::Url(u) => cx.open_url(u),
                Open::Wiki(id) => cx.emit(LinkEvent::Wiki(id.clone())),
                Open::Task(id) => cx.emit(LinkEvent::Task(id.clone())),
                Open::File(made) => cx.emit(LinkEvent::File(made.clone())),
                Open::None => {}
            }))
            .child(l.label.clone());
        let mut col = v_flex().gap_0p5().child(title);
        if let Some(n) = &l.note {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n.clone()),
            );
        }
        if let Some(url) = &l.pr {
            if let Some((text, tone)) = self.prs.get(url) {
                col = col.child(
                    div()
                        .id(SharedString::from(format!("pr-status-{}", l.id)))
                        .test_support()
                        .aria_label(SharedString::from(text.clone()))
                        .text_xs()
                        .text_color(tone.hsla(cx))
                        .child(text.clone()),
                );
            }
            let (open_url, refresh) = (url.clone(), url.clone());
            col = col.child(
                h_flex()
                    .gap_1()
                    .child(
                        parts::secondary(
                            SharedString::from(format!("pr-open-{}", l.id)),
                            t!("打开", "Open"),
                            cx,
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| cx.open_url(&open_url)),
                    )
                    .child(
                        parts::secondary(
                            SharedString::from(format!("pr-refresh-{}", l.id)),
                            t!("刷新状态", "Refresh status"),
                            cx,
                        )
                        .xsmall()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(LinkEvent::RefreshPr(refresh.clone()));
                        })),
                    ),
            );
        }
        col
    }
}

impl Render for LinksPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.groups.clone();
        let mut col = v_flex().id("task-links").gap_3().p_2().size_full();
        if groups.is_empty() {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("这里还没有东西", "Nothing here yet")),
            );
        }
        for g in &groups {
            let links: Vec<_> = g.links.iter().map(|l| self.link(l, cx)).collect();
            col = col.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(g.title),
                    )
                    .children(links),
            );
        }
        col.overflow_y_scroll()
    }
}
