//! The wiki page (route `Wiki { slug }`): the list with a search box on the left, the open page
//! on the right (superseded banner, markdown body, links both ways). Clicking a page or a link
//! navigates, so back/forward and the breadcrumb work as everywhere else.

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Subscription, Task, WeakEntity, Window};
use serde_json::{Value, json};

use super::edit::{Draft, Saved};
use super::kept::Kept;
use super::model::{Item, Shown, list_call, list_items, search_items, shown};
use crate::app::nav::{self, Moved};
use crate::app::routes::Route;
use crate::app::strip;
use crate::ui::typing::sends;
use crate::views::Call;
use crate::views::library::article::Text;
use crate::views::library::view as library;
use crate::views::problem::{self, was_offline};
use crate::views::reader::text::prepare;
use crate::{t, tf};
use captain_client::CallOptions;
use captain_protocol::ErrorCode;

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
    /// The list was read, so an empty one means there is nothing.
    pub(super) listed: bool,
    pub(super) shown: Option<Shown>,
    pub(super) body: Option<Text>,
    /// What the list was last asked for; the search box may hold words not searched yet.
    pub(super) query: String,
    /// Why the list or the page could not be read; shown in place, muted.
    pub(super) error: Option<SharedString>,
    /// Editing the open page: the draft and its text box.
    pub(super) editing: Option<(Draft, Entity<TextareaState>)>,
    /// The last save's outcome, in words.
    pub(super) notice: Option<SharedString>,
    /// After a crossed save: the newer version someone else saved, shown under the editor.
    pub(super) theirs: Option<Text>,
    /// Keeps the draft as it is typed, while editing.
    typing: Option<[Subscription; 2]>,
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
            InputState::new(window, cx).placeholder(t!("搜标题和正文", "Search titles and text"))
        });
        library::same_words(&search, window, cx);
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
            library::on_words(&search, cx, |this: &mut Self, cx| {
                let words = this.search.read(cx).value().to_string();
                if words != this.query {
                    library::keep_words(&words, cx);
                    this.load_list(cx);
                }
            }),
            // Wiki events reach no subscription topic, so a page read again each time it is
            // shown: the slot keeps this view, and someone may have edited the page meanwhile.
            cx.subscribe_in(
                &nav::navigator(cx),
                window,
                |this, _, Moved(route), window, cx| {
                    if let Route::Wiki { slug } = route
                        && *slug == this.slug
                    {
                        library::same_words(&this.search, window, cx);
                        this.same_draft(window, cx);
                        this.read_again(cx);
                    }
                },
            ),
        ];
        let mut this = Self {
            slug,
            search,
            items: library::last_found(cx),
            listed: false,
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
        let query = self.query.clone();
        Self::call(
            call.method,
            &call.params,
            cx,
            move |this, reply, cx| match reply.and_then(|v| {
                if searching {
                    search_items(v)
                } else {
                    list_items(v)
                }
            }) {
                // Typed on meanwhile: that search answers for itself.
                Ok(_) if this.query != query => {}
                Ok(items) => {
                    library::keep_found(&items, cx);
                    this.items = items;
                    this.listed = true;
                    if !searching {
                        this.open_first(cx);
                    }
                }
                Err(e) => this.error = Some(crate::views::problem::reason(&e).into()),
            },
        );
    }

    /// The shelf without a page named opens on its newest one.
    fn open_first(&self, cx: &mut Context<Self>) {
        let here = Route::Wiki { slug: None };
        let nav = nav::navigator(cx);
        if self.slug.is_some() || *nav.read(cx).current() != here {
            return;
        }
        if let Some(first) = self.items.first() {
            let slug = Some(first.page.name().to_owned());
            nav.update(cx, |n, cx| n.replace(Route::Wiki { slug }, cx));
        }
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
        let body = super::model::body_under_title(&s.page);
        self.body = Some(Text::new(&prepare(&body).text, None, cx));
        remember_title(slug, &s.page.summary.title, cx);
        self.shown = Some(s);
    }

    /// Reads the page again and then opens the editor on that version, so an edit made elsewhere
    /// since the page was shown does not come back as a conflict on the first save.
    pub(super) fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                    let body = super::model::body_under_title(&s.page);
                    this.body = Some(Text::new(&prepare(&body).text, None, cx));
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
        self.typing = Some([
            cx.observe(&text, |this, _, cx| this.keep(cx)),
            // ⌘↵, as in the forms: Enter alone is a new line.
            cx.subscribe_in(&text, window, |this, text, ev: &InputEvent, window, cx| {
                let cmd = matches!(
                    ev,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                );
                if cmd && sends(ev, text, window, cx) {
                    this.save(cx);
                }
            }),
        ]);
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

    /// The page is shown again. Under its other name it may have been edited on, saved or cancelled.
    fn same_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slug) = self.slug.clone() else {
            return;
        };
        let mine = self.editing.as_ref().and_then(|(draft, text)| {
            let mut draft = draft.clone();
            draft.text = text.read(cx).value().to_string();
            draft.dirty().then_some(draft.text)
        });
        let kept = Kept::of(&slug, cx).map(|k| k.draft.text);
        if mine != kept {
            self.typing = None;
            self.editing = None;
            self.theirs = None;
            self.notice = None;
            self.resume(window, cx);
        }
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let Some((draft, text)) = &self.editing else {
            return;
        };
        let mut draft = draft.clone();
        draft.text = text.read(cx).value().to_string();
        let crossed = self.theirs.is_some();
        Kept { draft, crossed }.keep(cx);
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

    pub(super) fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.close_editor(cx);
        self.notice = None;
        // The page may have moved on while editing (a conflict says it did).
        self.load_page(cx);
        cx.notify();
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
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
        let sent = draft.text.clone();
        Self::call(call.method, &call.params, cx, move |this, reply, cx| {
            let Some((draft, text)) = &mut this.editing else {
                return;
            };
            let before = draft.base().to_owned();
            match draft.on_save(reply) {
                // Typed on while the daemon was slow: those words went away with the editor, under
                // a "Saved" (exploratory test 12/23).
                Saved::Ok if text.read(cx).value() != sent.as_str() => {
                    strip::say(
                        t!(
                            "已保存，之后又写的还没有保存",
                            "Saved, but not what you wrote since"
                        ),
                        cx,
                    );
                    this.theirs = None;
                    this.notice = None;
                    this.keep(cx);
                }
                Saved::Ok => {
                    let (back, page) = (draft.undo_call(&before), cx.weak_entity());
                    let title = this.shown.as_ref().map(|s| s.page.summary.title.clone());
                    let title = title.unwrap_or_default();
                    strip::done(
                        t!("已保存", "Saved"),
                        move |cx| put_back(&back, title, page, cx),
                        cx,
                    );
                    this.close_editor(cx);
                    this.notice = None;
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
                this.theirs = Some(Text::new(&prepare(&body).text, None, cx));
                this.keep(cx);
            }
        });
    }
}

/// 撤销 after a save: the text from before, unless someone has changed the page since.
fn put_back(call: &Call, title: String, page: WeakEntity<WikiView>, cx: &mut App) {
    let store = nav::store(cx);
    let sent = store
        .read(cx)
        .call(call.method, &call.params, &CallOptions::default(), cx);
    cx.spawn(async move |cx| {
        let reply = sent.await;
        cx.update(|cx| match reply {
            Ok(_) => {
                let _ = page.update(cx, WikiView::read_again);
            }
            Err(e) if e.code() == ErrorCode::Conflict => strip::failed(
                // It stays until it is closed, also over other pages: it names its own.
                tf!(
                    "没有撤销：别人又改过「{title}」",
                    "Not undone: someone has changed “{title}” since"
                ),
                cx,
            ),
            Err(e) => strip::failed(
                tf!("没有撤销：{}", "Not undone: {}", problem::reason(&e)),
                cx,
            ),
        });
    })
    .detach();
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
