//! The task right-click menu in the sidebar and on Home's task rows: P's shared menu
//! (`views::task::menu`), run here.
//! Daemon calls go in order and stop at the first failure; a form, a picker or the trial chooser
//! opens on the task's own page, which owns those. The browser opens from here: going to the page
//! instead only showed the task page, and the browser never came up.

use std::rc::Rc;

use captain_client::{CallOptions, Env};
use gpui_kit::{App, Entity};

use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::views::failed;
use crate::views::settings::{Settings, browser, config_path};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{Action, Call, action};

/// Where a pick's outcome goes: the text, and whether it failed.
pub type Say = Rc<dyn Fn(String, bool, &mut App)>;

/// Runs `item` on task `id`; the outcome goes to `say` (the page's notice line).
pub fn pick(say: &Say, store: &Entity<Store>, id: &str, item: Item, cx: &mut App) {
    let act = {
        let d = store.read(cx).data();
        let Some(n) = d.node(id) else { return };
        action(d, n, item)
    };
    match act {
        Action::Calls(calls) => run(say.clone(), store.clone(), calls, cx),
        Action::Form(_) | Action::Pick(_) => nav::go(Route::task(id.to_owned()), cx),
        Action::OpenBrowser => open_browser(say, store, id, cx),
        Action::OpenTrial => nav::go(
            Route::Task {
                id: id.to_owned(),
                tab: TaskTab::Trial,
            },
            cx,
        ),
        Action::Nothing => {}
    }
}

/// The tree's Chrome window, as the task page opens it; with Chrome headless, why not.
fn open_browser(say: &Say, store: &Entity<Store>, id: &str, cx: &mut App) {
    let home = Env::from_process().captain_home();
    match browser::open(&Settings::load(&config_path(&home)), id, "") {
        browser::Open::Call(c) => {
            let ok = t!("浏览器已打开", "Browser opened").to_owned();
            run(
                say.clone(),
                store.clone(),
                vec![Call::new(c.method, c.params, ok)],
                cx,
            );
        }
        browser::Open::Headless(why) => say(why, false, cx),
    }
}

fn run(say: Say, store: Entity<Store>, calls: Vec<Call>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut last = String::new();
        for c in calls {
            let opts = CallOptions {
                confirmed: c.confirmed,
                dry_run: c.dry_run,
                ..CallOptions::default()
            };
            let task = cx.update(|cx| store.read(cx).call(c.method, &c.params, &opts, cx));
            match task.await {
                Ok(_) => last.clone_from(&c.ok),
                Err(e) if c.tolerate.is_some_and(|t| e.body.message.contains(t)) => {
                    last.clone_from(&c.ok);
                }
                Err(e) => {
                    let text = failed(t!("操作", "Action"), &e);
                    cx.update(|cx| say(text, true, cx));
                    return;
                }
            }
        }
        if !last.is_empty() {
            cx.update(|cx| say(last, false, cx));
        }
    })
    .detach();
}
