//! The workspace tab's right column, drawn from [`super::links`]: groups of links (the PRs
//! are [`super::prs_view`]'s). A URL opens in the person's browser; a wiki page or another
//! task goes back to the page as a [`LinkEvent`].

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, Context, EventEmitter, SharedString, TestSupportExt as _, Window, div};

use super::links::{Group, Link, Open};
use crate::t;
use crate::ui::paths::Made;
use crate::ui::tone::Tone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    Wiki(String),
    Task(String),
    /// A file or folder the task made, by the path it was given.
    File(Made),
}

#[derive(Debug, Default)]
pub struct LinksPanel {
    groups: Vec<Group>,
}

impl EventEmitter<LinkEvent> for LinksPanel {}

impl LinksPanel {
    pub fn set_groups(&mut self, groups: Vec<Group>, cx: &mut Context<Self>) {
        self.groups = groups;
        cx.notify();
    }

    #[must_use]
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    fn link(l: &Link, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
            let links: Vec<_> = g.links.iter().map(|l| Self::link(l, cx)).collect();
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
