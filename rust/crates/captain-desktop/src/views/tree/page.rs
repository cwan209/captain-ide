//! `Route::Tree { id }`: the diagram of the whole tree `id` is in, with `id` selected. Data comes
//! from the store and follows its pushes; double-click opens the task page; right-click is line
//! P's task menu, whose calls, forms and pickers all run here.

use std::cell::Cell;
use std::rc::Rc;

use captain_client::Env;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, Focusable as _, SharedString, Subscription, TestSupportExt as _,
    WeakEntity, Window, div, px,
};

use super::layout::Metrics;
use super::view::{MenuHook, TreeEvent, TreeView};
use crate::app::nav::{self, Moved};
use crate::app::routes::{Route, TaskTab};
use crate::store::Changed;
use crate::ui::menu::Pick;
use crate::ui::tone::Tone;
use crate::views::settings::{Settings, browser, config_path};
use crate::views::task::editor;
use crate::views::task::forms_view::{Send, open_child, open_edit, open_pick, open_rerun};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{self, Action, Call, Form};
use crate::views::task::run;

/// How long a success notice stays, as on Home.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);
/// The notice line's height, kept when it is empty.
const NOTICE_H: f32 = 28.;

pub struct TreePage {
    view: Entity<TreeView>,
    /// The last menu result and its tone.
    notice: Option<(String, Tone)>,
    _subs: Vec<Subscription>,
}

impl std::fmt::Debug for TreePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TreePage")
            .field("notice", &self.notice)
            .finish_non_exhaustive()
    }
}

/// The page for `route` (registered in `app/pages.rs`).
pub fn page(route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    let id = match route {
        Route::Tree { id } => Some(id.as_str()),
        _ => None,
    };
    cx.new(|cx| TreePage::new(id, window, cx)).into()
}

impl TreePage {
    pub fn new(id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let data = store.read(cx).data().clone();
        let root = id.map(|i| data.root_of(i).to_owned());
        let shown = root.clone();
        let mine = root.clone();
        let seen = Cell::new(root.as_deref().is_some_and(|r| data.node(r).is_some()));
        let page = cx.entity().downgrade();
        let hook: MenuHook = Rc::new(move |d, n| {
            let (page, task) = (page.clone(), n.id.clone());
            let pick: Pick =
                Rc::new(move |item, window, cx| run_item(&page, &task, item, window, cx));
            Some((calls::ui_menu(d, n), pick))
        });
        let view = cx.new(|cx| {
            let mut v = TreeView::new(data, root, Metrics::full(), cx).with_menu(hook);
            if let Some(id) = id {
                v.select(id, cx);
            }
            v
        });
        let follow = cx.subscribe(&store, move |this, store, _: &Changed, cx| {
            let data = store.read(cx).data().clone();
            // The tree went away under the page (archived or deleted here or elsewhere): an empty
            // diagram says nothing, so go where it went.
            // Only once it was there: a task just created may not be in the store yet.
            if let Some(root) = &shown {
                match data.node(root) {
                    Some(n) if n.archived_at.is_some() => return nav::go(Route::Archive, cx),
                    None if seen.get() => return nav::go(Route::Home, cx),
                    None => {}
                    Some(_) => seen.set(true),
                }
            }
            this.view.update(cx, |v, cx| v.set_data(data, cx));
        });
        let open = cx.subscribe(&view, |_, _, e: &TreeEvent, cx| {
            if let TreeEvent::Open(id) = e {
                nav::go(Route::task(id.clone()), cx);
            }
        });
        // #663: F and the other keys did nothing until the canvas was clicked. The diagram takes
        // the keys each time its page shows, as the plan tab does (#649).
        let keys = view.read(cx).focus_handle(cx);
        let first = keys.clone();
        window.defer(cx, move |window, cx| window.focus(&first, cx));
        let shown_again = cx.subscribe_in(
            &nav::navigator(cx),
            window,
            move |_, _, Moved(route), window, cx| {
                let Route::Tree { id } = route else { return };
                // Another tree's page may be kept in its own slot: only this tree's takes keys.
                if nav::store(cx).read(cx).data().root_of(id) == mine.as_deref().unwrap_or(id) {
                    window.focus(&keys, cx);
                }
            },
        );
        Self {
            view,
            notice: None,
            _subs: vec![follow, open, shown_again],
        }
    }

    #[must_use]
    pub fn view(&self) -> &Entity<TreeView> {
        &self.view
    }

    /// A success goes after a while, as on Home and the task page; a failure or the browser's
    /// waiting line stays until the next outcome.
    fn set_notice(&mut self, notice: (String, Tone), cx: &mut Context<Self>) {
        let fades = notice.1 == Tone::Muted && !browser::is_pending(&notice.0);
        let text = notice.0.clone();
        self.notice = Some(notice);
        cx.notify();
        if !fades {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(t, _)| *t == text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// What a picked menu entry does, as on the task page: daemon calls go through line P's shared
/// runner, forms and pickers open here as dialogs, the browser opens in place, the trial tab is the
/// task page's.
fn run_item(
    page: &WeakEntity<TreePage>,
    task: &str,
    item: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    let store = nav::store(cx);
    let data = store.read(cx).data().clone();
    let (Some(n), Some(item)) = (data.node(task).cloned(), Item::from_id(item)) else {
        return;
    };
    let sender = page.clone();
    let send: Send = Rc::new(move |calls, _, cx| run_calls(&sender, calls, cx));
    match calls::action(&data, &n, item) {
        Action::Calls(list) => run_calls(page, list, cx),
        Action::OpenBrowser => open_browser(page, task, cx),
        Action::OpenEditor => {
            let opening = editor::open(&nav::store(cx), task, None, None, cx);
            let page = page.clone();
            cx.spawn(async move |cx| {
                let notice = opening.await;
                let _ = page.update(cx, |p, cx| p.set_notice(notice, cx));
            })
            .detach();
        }
        Action::Form(Form::Rerun) => open_rerun(&data, &n, send, window, cx),
        Action::Form(Form::Child) => open_child(&n, send, window, cx),
        Action::Form(Form::Edit) => open_edit(&n, send, window, cx),
        Action::Pick(pick) => open_pick(&data, &n, pick, send, window, cx),
        Action::OpenTrial => nav::go(
            Route::Task {
                id: task.to_owned(),
                tab: TaskTab::Trial,
            },
            cx,
        ),
        Action::Nothing => {}
    }
}

fn run_calls(page: &WeakEntity<TreePage>, calls: Vec<Call>, cx: &mut App) {
    let task = run::run(&nav::store(cx), calls, cx);
    let page = page.clone();
    cx.spawn(async move |cx| {
        if let Some(notice) = task.await {
            let _ = page.update(cx, |p, cx| p.set_notice(notice, cx));
        }
    })
    .detach();
}

/// The tree's Chrome window, as the task page opens it; with Chrome headless, why not.
fn open_browser(page: &WeakEntity<TreePage>, task: &str, cx: &mut App) {
    let home = Env::from_process().captain_home();
    match browser::open(&Settings::load(&config_path(&home)), task, "") {
        browser::Open::Call(c) => {
            let wait = (browser::opening().to_owned(), Tone::Muted);
            let _ = page.update(cx, |p, cx| p.set_notice(wait, cx));
            let call = Call::new(c.method, c.params, browser::opened());
            run_calls(page, vec![call], cx);
        }
        browser::Open::Headless(why) => {
            let _ = page.update(cx, |p, cx| p.set_notice((why, Tone::Muted), cx));
        }
    }
}

impl Render for TreePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The line keeps its height when empty, so the diagram doesn't jump when a notice comes
        // and goes.
        let notice = self.notice.clone().map(|(text, tone)| {
            div()
                .id("tree-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .px_3()
                .py_1()
                .text_sm()
                .text_color(tone.hsla(cx))
                .child(text)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(px(NOTICE_H)).flex_none().children(notice))
            .child(div().flex_1().child(self.view.clone()))
    }
}
