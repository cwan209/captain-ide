//! The wiki page (route `Wiki { slug }`): the list with a search box on the left, the open page
//! on the right (superseded banner, markdown body, links both ways). Clicking a page or a link
//! navigates, so back/forward and the breadcrumb work as everywhere else.

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, SharedString, Subscription, Task, TestSupportExt as _, Window,
    base::text::TextView, div, px,
};
use serde_json::{Value, json};

use super::edit::{Draft, Saved};
use super::kept::Kept;
use super::model::{
    Item, Shown, Target, author_label, link_groups, list_call, list_items, search_items, shown,
    superseded_banner,
};
use crate::app::nav::{self, Moved};
use crate::app::routes::Route;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::library::Shelf;
use crate::views::problem::was_offline;
use crate::{t, tf};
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
    pub(super) slug: Option<String>,
    pub(super) search: Entity<InputState>,
    pub(super) items: Vec<Item>,
    pub(super) shown: Option<Shown>,
    pub(super) body: Option<Entity<TextViewState>>,
    /// What the list was last asked for; the search box may hold words not searched yet.
    pub(super) query: String,
    /// Why the list or the page could not be read; shown in place, muted.
    error: Option<SharedString>,
    /// Editing the open page: the draft and its text box.
    pub(super) editing: Option<(Draft, Entity<TextareaState>)>,
    /// The last save's outcome, in words.
    notice: Option<SharedString>,
    /// After a crossed save: the newer version someone else saved, shown under the editor.
    theirs: Option<Entity<TextViewState>>,
    /// Keeps the draft as it is typed, while editing.
    typing: Option<Subscription>,
    _subs: Vec<Subscription>,
    /// Looks for changes made elsewhere; dropped with the page.
    _watch: Task<()>,
}

fn crossed_notice() -> SharedString {
    t!("别人刚改过这页，他们的版本在下面。你的文字还在；再点保存会用你的文字替换他们的版本。", "Someone just changed this page; their version is below. Your text is still here; clicking Save again replaces their version with yours.").into()
}

impl WikiView {
    fn new(slug: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("搜索 wiki（中文也行），回车", "Search the wiki, Enter"))
        });
        let store = nav::store(cx);
        let mut connects = store.read(cx).data().connects;
        let subs = vec![
            // Read while the daemon was down, or changed since: once it is back, read again.
            cx.observe(&store, move |this, store, cx| {
                let now = store.read(cx).data().connects;
                if std::mem::replace(&mut connects, now) != now {
                    this.read_again(cx);
                }
            }),
            cx.subscribe(&search, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.load_list(cx);
                }
            }),
            // Wiki events reach no subscription topic, so a page read again each time it is
            // shown: the slot keeps this view, and someone may have edited the page meanwhile.
            cx.subscribe(&nav::navigator(cx), |this, _, Moved(route), cx| {
                if let Route::Wiki { slug } = route
                    && *slug == this.slug
                {
                    this.read_again(cx);
                }
            }),
        ];
        let mut this = Self {
            slug,
            search,
            items: Vec::new(),
            shown: None,
            body: None,
            error: None,
            editing: None,
            notice: None,
            theirs: None,
            typing: None,
            _subs: subs,
            query: String::new(),
            _watch: Self::watch(cx),
        };
        this.resume(window, cx);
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

    fn read_again(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.notice.take_if(|n| was_offline(n));
        self.load_list(cx);
        if self.editing.is_none() || self.shown.is_none() {
            self.load_page(cx);
        }
        if self.theirs.is_some() {
            // Already crossed: "their version" must be the latest, not the one from the first
            // conflict. Without a conflict the base stays, so a newer save still comes back as one.
            self.rebase(cx);
        }
    }

    fn load_list(&mut self, cx: &mut Context<Self>) {
        self.query = self.search.read(cx).value().to_string();
        let call = list_call(&self.query, None);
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
                Err(e) => this.error = Some(crate::views::problem::reason(&e).into()),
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
            move |this, reply, cx| match reply.and_then(shown) {
                Ok(s) => this.show(&slug, s, cx),
                Err(e) => this.error = Some(crate::views::problem::reason(&e).into()),
            },
        );
    }

    pub(super) fn show(&mut self, slug: &str, s: Shown, cx: &mut Context<Self>) {
        let body = super::model::readable_body(&s.page.body);
        self.body = Some(cx.new(|cx| TextViewState::markdown(&body, cx)));
        remember_title(slug, &s.page.summary.title, cx);
        self.shown = Some(s);
    }

    /// Reads the page again and then opens the editor on that version, so an edit made elsewhere
    /// since the page was shown does not come back as a conflict on the first save.
    fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else {
            return;
        };
        let id = s.page.summary.id.clone();
        let task = nav::store(cx).read(cx).call(
            "wiki.show",
            &json!({"id": id}),
            &CallOptions::default(),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            this.update_in(cx, |this, window, cx| {
                if let Ok(s) = reply.and_then(shown) {
                    let body = super::model::readable_body(&s.page.body);
                    this.body = Some(cx.new(|cx| TextViewState::markdown(&body, cx)));
                    this.shown = Some(s);
                }
                this.open_editor(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else {
            return;
        };
        let draft = Draft::of(&s.page);
        self.notice = None;
        self.theirs = None;
        let text = self.edit(draft, window, cx);
        // Typing goes straight into the body.
        text.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn edit(
        &mut self,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let body = draft.text.clone();
        let text = cx.new(|cx| TextareaState::new(window, cx).default_value(body));
        self.typing = Some(cx.observe(&text, |this, _, cx| this.keep(cx)));
        self.editing = Some((draft, text.clone()));
        text
    }

    /// Opens the editor again on a draft whose page was built anew meanwhile.
    fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kept { draft, crossed }) = self.slug.as_deref().and_then(|s| Kept::of(s, cx))
        else {
            return;
        };
        self.edit(draft, window, cx);
        if crossed {
            // Saving now would replace their version: say so and show it, as before.
            self.notice = Some(crossed_notice());
            self.rebase(cx);
        }
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let (Some(slug), Some((draft, text))) = (&self.slug, &self.editing) else {
            return;
        };
        let mut draft = draft.clone();
        draft.text = text.read(cx).value().to_string();
        let crossed = self.theirs.is_some();
        Kept { draft, crossed }.keep(slug, cx);
    }

    /// The editor closes: saved, cancelled or nothing changed.
    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.typing = None;
        self.editing = None;
        self.theirs = None;
        if let Some(slug) = &self.slug {
            Kept::forget(slug, cx);
        }
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.close_editor(cx);
        self.notice = None;
        // The page may have moved on while editing (a conflict says it did).
        self.load_page(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((draft, text)) = &mut self.editing else {
            return;
        };
        draft.text = text.read(cx).value().to_string();
        let Some(call) = draft.save_call() else {
            self.close_editor(cx);
            self.notice = Some(t!("没有改动", "No changes").into());
            cx.notify();
            return;
        };
        Self::call(call.method, &call.params, cx, |this, reply, cx| {
            let Some((draft, _)) = &mut this.editing else {
                return;
            };
            match draft.on_save(reply) {
                Saved::Ok => {
                    this.close_editor(cx);
                    this.notice = Some(t!("已保存", "Saved").into());
                    this.load_page(cx);
                }
                Saved::Conflict => {
                    this.notice = Some(crossed_notice());
                    this.rebase(cx);
                }
                Saved::Refused(why) => {
                    this.notice = Some(tf!("没保存：{why}", "Not saved: {why}").into());
                }
            }
        });
    }

    /// After a conflict: read the newer page and make it the draft's base, keeping the text.
    fn rebase(&mut self, cx: &mut Context<Self>) {
        let Some((draft, _)) = &self.editing else {
            return;
        };
        let id = draft.id.clone();
        Self::call("wiki.show", &json!({"id": id}), cx, |this, reply, cx| {
            if let (Ok(s), Some((draft, _))) = (reply.and_then(shown), &mut this.editing) {
                draft.rebase(&s.page);
                let body = super::model::readable_body(&s.page.body);
                this.theirs = Some(cx.new(|cx| TextViewState::markdown(&body, cx)));
                this.keep(cx);
            }
        });
    }

    fn actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing.is_some();
        h_flex()
            .gap_2()
            .when(!editing, |d| {
                d.child(
                    parts::secondary("wiki-edit", t!("编辑", "Edit"), cx)
                        .on_click(cx.listener(|this, _, window, cx| this.start_edit(window, cx))),
                )
            })
            .when(editing, |d| {
                d.child(
                    parts::primary("wiki-save", t!("保存", "Save"))
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
                .child(
                    parts::secondary("wiki-cancel", t!("取消", "Cancel"), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
                )
            })
            .children(self.notice.clone().map(|n| {
                div()
                    .id("wiki-notice")
                    .test_support()
                    .aria_label(n.clone())
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
            }))
    }

    fn list(&self, cx: &Context<Self>) -> impl IntoElement {
        let open = self.shown.as_ref().map(|s| s.page.summary.id.clone());
        let searching = !self.search.read(cx).value().trim().is_empty();
        let rows = self.items.iter().enumerate().map(|(i, item)| {
            let p = &item.page;
            let id = p.id.clone();
            let to = if p.slug.is_empty() {
                id.clone()
            } else {
                p.slug.clone()
            };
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
                // Hover shares the selected fill, so the open page also gets a bar.
                .border_l_2()
                .border_color(gpui_kit::transparent_black())
                .when(open.as_deref() == Some(id.as_str()), |d| {
                    d.bg(Tone::Selected.hsla(cx))
                        .border_color(Tone::Focus.hsla(cx))
                })
                .hover(|d| d.bg(Tone::Selected.hsla(cx)))
                .on_click(move |_, _, cx| {
                    nav::go(
                        Route::Wiki {
                            slug: Some(to.clone()),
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
                                .child(if searching {
                                    t!("没找到", "Not found")
                                } else {
                                    t!("还没有页面", "No pages yet")
                                }),
                        )
                    }),
            )
    }

    fn page_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.actions(cx).into_any_element();
        let cx: &App = cx;
        let Some(s) = &self.shown else {
            let hint = if self.slug.is_some() {
                t!("读取中…", "Loading…")
            } else {
                t!("在左边选一页", "Pick a page on the left")
            };
            return v_flex()
                .id("wiki-page")
                .flex_1()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(hint);
        };
        let p = &s.page.summary;
        let banner = banner_view(p, cx);
        let links = links_view(&s.links, cx);
        v_flex()
            .id("wiki-page")
            .flex_1()
            .min_w_0() // a long title wraps instead of widening the page
            .h_full()
            .overflow_y_scroll()
            .p_6()
            .gap_3()
            .children(banner)
            .child(
                div()
                    .id("wiki-title")
                    .test_support()
                    .aria_label(SharedString::from(p.title.clone()))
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
            .child(actions)
            .when_some(self.editing.as_ref().map(|(_, t)| t.clone()), |d, t| {
                d.child(
                    div()
                        .id("wiki-editor")
                        .test_support()
                        .aria_label(t!("编辑正文", "Edit body"))
                        .font_family(crate::ui::mono(cx))
                        .child(Textarea::new(&t).h(px(360.))),
                )
            })
            .when_some(self.theirs.clone(), |d, theirs| {
                d.child(
                    v_flex()
                        .id("wiki-theirs")
                        .test_support()
                        .aria_label(t!("他们的版本", "Their version"))
                        .gap_1()
                        .p_3()
                        .border_1()
                        .border_color(Tone::Border.hsla(cx))
                        .child(
                            div()
                                .text_xs()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(t!("他们刚保存的版本", "The version they just saved")),
                        )
                        .child(TextView::new(&theirs)),
                )
            })
            .when(self.editing.is_none(), |d| {
                d.children(self.body.as_ref().map(TextView::new))
            })
            .child(div().h(px(1.)).bg(Tone::Border.hsla(cx)))
            .children(links)
    }
}

impl Render for WikiView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shelves = crate::views::library::view::shelves(Shelf::Knowledge, cx);
        let body = h_flex()
            .id("wiki")
            .flex_1()
            .min_h_0()
            .w_full()
            .items_start()
            .child(self.list(cx))
            .child(
                v_flex()
                    .flex_1()
                    // Without it the column takes the title's width and a long title is cut.
                    .min_w_0()
                    .h_full()
                    .children(
                        self.error
                            .clone()
                            .map(|e| div().p_2().text_color(Tone::Muted.hsla(cx)).child(e)),
                    )
                    .child(self.page_view(cx)),
            );
        v_flex().size_full().child(shelves).child(body)
    }
}

/// The superseded notice, with a way to the page that replaced it.
fn banner_view(p: &super::model::Summary, cx: &App) -> Option<impl IntoElement + use<>> {
    superseded_banner(p).map(|(why, by)| {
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
                    .aria_label(t!("看新的那页", "View the newer page"))
                    .cursor_pointer()
                    .text_color(Tone::Text.hsla(cx))
                    .child(t!("看新的那页 →", "View the newer page →"))
                    .on_click(move |_, _, cx| {
                        nav::go(
                            Route::Wiki {
                                slug: Some(id.clone()),
                            },
                            cx,
                        );
                    })
            }))
    })
}

/// The page's links, grouped; a click navigates (a deleted task has nowhere to go).
fn links_view(links: &[super::model::Link], cx: &App) -> Vec<gpui_kit::AnyElement> {
    link_groups(links)
        .into_iter()
        .map(|(name, rows)| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(name))
                .children(rows.into_iter().enumerate().map(move |(i, r)| {
                    let to = match r.target {
                        Target::Task(id) => {
                            Some(Route::opening(nav::store(cx).read(cx).data(), &id))
                        }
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
        })
        .map(IntoElement::into_any_element)
        .collect()
}

/// Page titles by the route's slug or id, for the breadcrumb: the route alone has no title.
#[derive(Debug, Default)]
pub struct Titles(std::collections::HashMap<String, String>);

impl gpui_kit::Global for Titles {}

impl Titles {
    /// The title of the page a `Wiki { slug }` route shows, once it has been read.
    #[must_use]
    pub fn of(slug: &str, cx: &App) -> Option<String> {
        cx.try_global::<Self>().and_then(|t| t.0.get(slug).cloned())
    }
}

fn remember_title(slug: &str, title: &str, cx: &mut App) {
    let titles = cx.default_global::<Titles>();
    if titles.0.get(slug).map(String::as_str) != Some(title) {
        titles.0.insert(slug.to_owned(), title.to_owned());
        // The title bar reads it on its next paint.
        cx.refresh_windows();
    }
}
