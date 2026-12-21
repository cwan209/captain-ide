//! The task right-click menu in the sidebar and on Home's task rows: P's shared menu
//! (`views::task::menu`), run here.
//! Daemon calls go in order and stop at the first failure; a form, a picker or the trial chooser
//! opens on the task's own page, which owns those (the browser too).

use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::{App, Entity};

use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::views::failed;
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
        Action::Form(_) | Action::Pick(_) | Action::OpenBrowser => {
            nav::go(Route::task(id.to_owned()), cx);
        }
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
