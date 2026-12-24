//! How the wiki page looks: its list, and the open page as an article with its way to a newer
//! version, its editor and what it has to do with.

use gpui_kit::component::input::Textarea;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, TestSupportExt as _, Window, div, px};

use super::kept::Kept;
use super::model::{Link, Summary, Target, link_groups, superseded_banner};
use super::view::WikiView;
use crate::app::nav;
use crate::app::routes::Route;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::library::view::{self as library, Line};
use crate::views::library::{self as shelves, Shelf};
use crate::{t, tf};

impl WikiView {
    fn list(&self, cx: &App) -> Vec<AnyElement> {
        let open = self.shown.as_ref().map(|s| s.page.summary.id.as_str());
        if self.items.is_empty() && !self.listed {
            // A page that cannot be read says so on the right.
            let reading = self.error.is_none();
            return reading
                .then(|| library::note(t!("读取中…", "Loading…"), cx))
                .into_iter()
                .collect();
        }
        if self.items.is_empty() {
            return vec![library::note(
                if self.query.trim().is_empty() {
                    t!("还没有页面", "No pages yet")
                } else {
                    t!("没找到", "Not found")
                },
                cx,
            )];
        }
        let rows = self.items.iter().enumerate().map(|(i, item)| {
            let p = &item.page;
            let kind = p.kind.label();
            let line = Line {
                kind: if Kept::of(p.name(), cx).is_some() {
                    tf!("{kind} · 改了没保存", "{kind} · unsaved").into()
                } else {
                    kind.into()
                },
                when: shelves::when(&p.updated_at),
                title: p.title.clone().into(),
                sub: item.snippet.clone(),
                old: p.superseded().then(|| t!("已被取代", "replaced")),
                open: open == Some(p.id.as_str()),
            };
            let slug = Some(p.name().to_owned());
            library::row(("wiki-row", i), &line, cx)
                .test_support()
                .aria_label(line.title.clone())
                .on_click(move |_, _, cx| nav::go(Route::Wiki { slug: slug.clone() }, cx))
                .into_any_element()
        });
        rows.collect()
    }

    fn article(&self, cx: &mut Context<Self>) -> AnyElement {
        let error = self.error.clone().map(|e| library::note(e, cx));
        let Some(s) = &self.shown else {
            return error.unwrap_or_else(|| {
                let hint = if self.slug.is_some() || !self.listed {
                    t!("读取中…", "Loading…")
                } else {
                    t!("在左边选一页", "Pick a page on the left")
                };
                library::note(hint, cx)
            });
        };
        let p = &s.page.summary;
        let edit = self.editing.is_none().then(|| {
            parts::secondary("wiki-edit", t!("编辑", "Edit"), cx)
                .flex_none()
                .on_click(cx.listener(|this, _, window, cx| this.start_edit(window, cx)))
                .into_any_element()
        });
        let by = shelves::author(&p.author, nav::store(cx).read(cx).data());
        let meta = [p.kind.label().to_owned(), by, shelves::when(&p.updated_at)].join(" · ");
        let parts = [
            error,
            banner(p, cx),
            Some(library::head(&p.title, meta, edit, cx)),
            self.notice.clone().map(|n| {
                div()
                    .id("wiki-notice")
                    .test_support()
                    .aria_label(n.clone())
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
                    .into_any_element()
            }),
            self.editor(cx),
            self.theirs(cx),
            (self.editing.is_none())
                .then(|| self.body.as_ref().map(|b| b.draw(cx)))
                .flatten()
                .map(IntoElement::into_any_element),
            library::related(links(&s.links, cx), cx),
        ];
        library::article(&p.id, parts.into_iter().flatten())
    }

    fn editor(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (_, text) = self.editing.as_ref()?;
        let editor = v_flex()
            .gap_3()
            .child(
                div()
                    .id("wiki-editor")
                    .test_support()
                    .aria_label(t!("编辑正文", "Edit body"))
                    .font_family(crate::ui::mono(cx))
                    .child(Textarea::new(text).h(px(360.))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        parts::primary("wiki-save", t!("保存", "Save"))
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(
                        parts::secondary("wiki-cancel", t!("取消", "Cancel"), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
                    ),
            );
        Some(editor.into_any_element())
    }

    fn theirs(&self, cx: &App) -> Option<AnyElement> {
        let theirs = self.theirs.as_ref()?;
        let block = parts::card(cx)
            .id("wiki-theirs")
            .test_support()
            .aria_label(t!("他们的版本", "Their version"))
            .child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("他们刚保存的版本", "The version they just saved")),
            )
            .child(theirs.draw(cx));
        Some(block.into_any_element())
    }
}

impl Render for WikiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = library::list_scroll(cx);
        let list = self.list(cx);
        let article = self.article(cx);
        library::shelf(
            Shelf::Knowledge,
            &self.search,
            &scroll,
            list,
            article,
            window,
            cx,
        )
        .id("wiki")
    }
}

/// The superseded notice, with a way to the page that replaced it.
fn banner(p: &Summary, cx: &App) -> Option<AnyElement> {
    let (why, by) = superseded_banner(p)?;
    let banner = h_flex()
        .id("wiki-superseded")
        .test_support()
        .aria_label(SharedString::from(why.clone()))
        .gap_3()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(Tone::Caution.hsla(cx))
        .bg(Tone::Surface.hsla(cx))
        .child(div().flex_1().min_w_0().child(why))
        .children(by.map(|id| {
            parts::secondary("wiki-superseded-by", t!("看新的", "Open the newer one"), cx)
                .flex_none()
                .on_click(move |_, _, cx| {
                    let slug = Some(id.clone());
                    nav::go(Route::Wiki { slug }, cx);
                })
        }));
    Some(banner.into_any_element())
}

/// The page's links; a click navigates (a deleted task has nowhere to go).
fn links(links: &[Link], cx: &App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for (name, rows) in link_groups(links) {
        for (i, r) in rows.into_iter().enumerate() {
            let id = SharedString::from(format!("wiki-link-{name}-{i}"));
            let to = match r.target {
                Target::Task(task) => {
                    out.push(library::task_link(id, &task, r.label, r.role, cx));
                    continue;
                }
                Target::Wiki(id) => Some(Route::Wiki { slug: Some(id) }),
                Target::Artifact(_) => Some(Route::Artifacts),
                Target::Gone => None,
            };
            out.push(library::link(id, r.label, r.role, None, to, cx));
        }
    }
    out
}
