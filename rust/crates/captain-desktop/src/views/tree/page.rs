//! `Route::Tree { id }`: the diagram of the whole tree `id` is in, with `id` selected. Data comes
//! from the store and follows its pushes; double-click opens the task page; right-click is line
//! P's task menu, whose calls run here (forms and pickers open on the task page).

use std::rc::Rc;

use captain_client::Env;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, SharedString, Subscription, TestSupportExt as _, WeakEntity,
    Window, div,
};

use super::layout::Metrics;
use super::view::{MenuHook, TreeEvent, TreeView};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Changed;
use crate::ui::menu::Pick;
use crate::ui::tone::Tone;
use crate::views::settings::{Settings, browser, config_path};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{self, Action, Call};
use crate::views::task::run;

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
pub fn page(route: &Route, _: &mut Window, cx: &mut App) -> AnyView {
    let id = match route {
        Route::Tree { id } => Some(id.as_str()),
        _ => None,
    };
    cx.new(|cx| TreePage::new(id, cx)).into()
}

impl TreePage {
    pub fn new(id: Option<&str>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let data = store.read(cx).data().clone();
        let root = id.map(|i| data.root_of(i).to_owned());
        let page = cx.entity().downgrade();
        let hook: MenuHook = Rc::new(move |d, n| {
            let (page, task) = (page.clone(), n.id.clone());
            let pick: Pick = Rc::new(move |item, _, cx| run_item(&page, &task, item, cx));
            Some((calls::ui_menu(d, n), pick))
        });
        let view = cx.new(|cx| {
            let mut v = TreeView::new(data, root, Metrics::full(), cx).with_menu(hook);
            if let Some(id) = id {
                v.select(id, cx);
            }
            v
        });
        let follow = cx.subscribe(&store, |this, store, _: &Changed, cx| {
            let data = store.read(cx).data().clone();
            this.view.update(cx, |v, cx| v.set_data(data, cx));
        });
        let open = cx.subscribe(&view, |_, _, e: &TreeEvent, cx| {
            if let TreeEvent::Open(id) = e {
                nav::go(Route::task(id.clone()), cx);
            }
        });
        Self {
            view,
            notice: None,
            _subs: vec![follow, open],
        }
    }

    #[must_use]
    pub fn view(&self) -> &Entity<TreeView> {
        &self.view
    }

    fn set_notice(&mut self, notice: (String, Tone), cx: &mut Context<Self>) {
        self.notice = Some(notice);
        cx.notify();
    }
}

/// What a picked menu entry does: daemon calls go through line P's shared runner;
/// the browser opens in place; a form, a picker or the trial tab open on the task page.
fn run_item(page: &WeakEntity<TreePage>, task: &str, item: &'static str, cx: &mut App) {
    let store = nav::store(cx);
    let data = store.read(cx).data().clone();
    let (Some(n), Some(item)) = (data.node(task), Item::from_id(item)) else {
        return;
    };
    match calls::action(&data, n, item) {
        Action::Calls(list) => run_calls(page, list, cx),
        Action::OpenBrowser => open_browser(page, task, cx),
        // The task page owns forms and pickers.
        Action::Form(_) | Action::Pick(_) => nav::go(Route::task(task), cx),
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
        browser::Open::Call(c) => run_calls(page, vec![Call::new(c.method, c.params, "")], cx),
        browser::Open::Headless(why) => {
            let _ = page.update(cx, |p, cx| p.set_notice((why, Tone::Muted), cx));
        }
    }
}

impl Render for TreePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .children(notice)
            .child(div().flex_1().child(self.view.clone()))
    }
}
