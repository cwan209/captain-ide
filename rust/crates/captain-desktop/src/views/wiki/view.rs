//! The wiki page (route `Wiki { slug }`): the list with a search box on the left, the open page
//! on the right (superseded banner, markdown body, links both ways). Clicking a page or a link
//! navigates, so back/forward and the breadcrumb work as everywhere else.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, SharedString, Subscription, TestSupportExt as _, Window, base::text::TextView,
    div, px,
};
use serde_json::{Value, json};

use super::model::{
    Item, Shown, Target, author_label, link_groups, list_call, list_items, search_items, shown,
    superseded_banner,
};
use crate::app::nav;
use crate::app::routes::Route;
use crate::ui::tone::Tone;
use captain_client::CallOptions;

/// Builds the view for a `Wiki` route.
pub fn page(route: &Route, window: &mut Window, cx: &mut App) -> gpui_kit::AnyView {
    let slug = match route {
        Route::Wiki { slug } => slug.clone(),
        _ => None,
    };
    cx.new(|cx| WikiView::new(slug, window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities, which are not Debug
pub struct WikiView {
    slug: Option<String>,
    search: Entity<InputState>,
    items: Vec<Item>,
    shown: Option<Shown>,
    body: Option<Entity<TextViewState>>,
    /// Why the list or the page could not be read; shown in place, muted.
    error: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl WikiView {
    fn new(slug: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索 wiki（中文也行），回车"));
        let subs = vec![cx.subscribe(&search, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.load_list(cx);
            }
        })];
        let mut this = Self {
            slug,
            search,
            items: Vec::new(),
            shown: None,
            body: None,
            error: None,
            _subs: subs,
        };
        this.load_list(cx);
        this.load_page(cx);
        this
    }

    fn call(
        method: &'static str,
        params: &Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, captain_protocol::CaptainError>, &mut Context<Self>)
        + 'static,
    ) {
        let task = nav::store(cx)
            .read(cx)
            .call(method, params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            this.update(cx, |this, cx| {
                done(this, reply, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_list(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let call = list_call(&query, None);
        let searching = call.method == "wiki.search";
        Self::call(
            call.method,
            &call.params,
            cx,
            move |this, reply, _| match reply.and_then(|v| {
                if searching {
                    search_items(v)
                } else {
                    list_items(v)
                }
            }) {
                Ok(items) => this.items = items,
                Err(e) => this.error = Some(e.body.message.into()),
            },
        );
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        let Some(slug) = self.slug.clone() else {
            return;
        };
        Self::call(
            "wiki.show",
            &json!({"id": slug}),
            cx,
            |this, reply, cx| match reply.and_then(shown) {
                Ok(s) => {
                    let body = s.page.body.clone();
                    this.body = Some(cx.new(|cx| TextViewState::markdown(&body, cx)));
                    this.shown = Some(s);
                }
                Err(e) => this.error = Some(e.body.message.into()),
            },
        );
    }

    fn list(&self, cx: &Context<Self>) -> impl IntoElement {
        let open = self.shown.as_ref().map(|s| s.page.summary.id.clone());
        let rows = self.items.iter().enumerate().map(|(i, item)| {
            let p = &item.page;
            let id = p.id.clone();
            let label: SharedString = p.title.clone().into();
            let meta = format!("{} · {}", p.kind.label(), author_label(&p.author));
            let tone = if p.superseded() {
                Tone::Muted
            } else {
                Tone::Text
            };
            v_flex()
                .id(("wiki-row", i))
                .test_support()
                .aria_label(label.clone())
                .px_3()
                .py_2()
                .cursor_pointer()
                .when(open.as_deref() == Some(id.as_str()), |d| {
                    d.bg(Tone::Selected.hsla(cx))
                })
                .hover(|d| d.bg(Tone::Selected.hsla(cx)))
                .on_click(move |_, _, cx| {
                    nav::go(
                        Route::Wiki {
                            slug: Some(id.clone()),
                        },
                        cx,
                    );
                })
                .child(div().text_color(tone.hsla(cx)).child(label))
                .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(meta))
                .children(
                    item.snippet
                        .clone()
                        .map(|s| div().text_xs().text_color(Tone::Muted.hsla(cx)).child(s)),
                )
        });
        v_flex()
            .w(px(300.))
            .h_full()
            .border_r_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                div()
                    .p_2()
                    .child(Input::new(&self.search).id("wiki-search")),
            )
            .child(
                v_flex()
                    .id("wiki-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(self.items.is_empty(), |d| {
                        d.child(
                            div()
                                .p_3()
                                .text_color(Tone::Muted.hsla(cx))
                                .child("还没有页面"),
                        )
                    }),
            )
    }

    fn page_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let Some(s) = &self.shown else {
            let hint = if self.slug.is_some() {
                "读取中…"
            } else {
                "在左边选一页"
            };
            return v_flex()
                .id("wiki-page")
                .flex_1()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(hint);
        };
        let p = &s.page.summary;
        let banner = superseded_banner(p).map(|(why, by)| {
            h_flex()
                .id("wiki-superseded")
                .test_support()
                .aria_label(SharedString::from(why.clone()))
                .gap_2()
                .p_2()
                .bg(Tone::Surface.hsla(cx))
                .text_color(Tone::Muted.hsla(cx))
                .child(why)
                .children(by.map(|id| {
                    div()
                        .id("wiki-superseded-by")
                        .test_support()
                        .aria_label("看新的那页")
                        .cursor_pointer()
                        .text_color(Tone::Text.hsla(cx))
                        .child("看新的那页 →")
                        .on_click(move |_, _, cx| {
                            nav::go(
                                Route::Wiki {
                                    slug: Some(id.clone()),
                                },
                                cx,
                            );
                        })
                }))
        });
        let links = link_groups(&s.links).into_iter().map(|(name, rows)| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(name))
                .children(rows.into_iter().enumerate().map(move |(i, r)| {
                    let to = match r.target {
                        Target::Task(id) => Some(Route::task(id)),
                        Target::Wiki(id) => Some(Route::Wiki { slug: Some(id) }),
                        Target::Artifact(_) => Some(Route::Artifacts),
                        Target::Gone => None,
                    };
                    let label: SharedString = r.label.into();
                    h_flex()
                        .id(SharedString::from(format!("wiki-link-{name}-{i}")))
                        .test_support()
                        .aria_label(label.clone())
                        .gap_2()
                        .when(to.is_some(), Styled::cursor_pointer)
                        .child(div().text_color(Tone::Text.hsla(cx)).child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(r.role),
                        )
                        .on_click(move |_, _, cx| {
                            if let Some(to) = to.clone() {
                                nav::go(to, cx);
                            }
                        })
                }))
        });
        v_flex()
            .id("wiki-page")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p_6()
            .gap_3()
            .children(banner)
            .child(
                div()
                    .text_xl()
                    .text_color(Tone::Text.hsla(cx))
                    .child(p.title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(format!("{} · {}", p.kind.label(), author_label(&p.author))),
            )
            .children(self.body.as_ref().map(TextView::new))
            .child(div().h(px(1.)).bg(Tone::Border.hsla(cx)))
            .children(links)
    }
}

impl Render for WikiView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("wiki")
            .size_full()
            .items_start()
            .child(self.list(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .children(
                        self.error
                            .clone()
                            .map(|e| div().p_2().text_color(Tone::Muted.hsla(cx)).child(e)),
                    )
                    .child(self.page_view(cx)),
            )
    }
}
