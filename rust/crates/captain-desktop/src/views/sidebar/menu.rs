//! The task right-click menu in the sidebar and on Home's task rows: P's shared menu
//! (`views::task::menu`), run here.
//! Daemon calls go in order and stop at the first failure; a form or a picker opens right here, as
//! on the task page (#670: it only opened the page, so 加子任务… seemed to do nothing). The trial
//! chooser opens on the task's own page. The sidebar is the only task tree beside a task's
//! terminal (Luke 12/21), so every menu entry has to work from here, the browser too.

use std::rc::Rc;

use captain_client::{CallOptions, Env};
use gpui_kit::{App, Entity, Window};

use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::ui::tone::Tone;
use crate::views::failed;
use crate::views::settings::browser::{self, Open};
use crate::views::settings::{Settings, config_path};
use crate::views::task::editor;
use crate::views::task::forms_view::{Send, open_child, open_edit, open_pick, open_rerun};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{Action, Call, Form, action};

/// Where a pick's outcome goes: the text, and whether it failed.
pub type Say = Rc<dyn Fn(String, bool, &mut App)>;

/// Runs `item` on task `id`; the outcome goes to `say` (the page's notice line).
pub fn pick(
    say: &Say,
    store: &Entity<Store>,
    id: &str,
    item: Item,
    window: &mut Window,
    cx: &mut App,
) {
    let data = store.read(cx).data().clone();
    let Some(n) = data.node(id).cloned() else {
        return;
    };
    let (say2, store2) = (say.clone(), store.clone());
    let send: Send = Rc::new(move |calls, _, cx| run(say2.clone(), store2.clone(), calls, cx));
    match action(&data, &n, item) {
        Action::Calls(calls) => run(say.clone(), store.clone(), calls, cx),
        Action::Form(Form::Rerun) => open_rerun(&data, &n, send, window, cx),
        Action::Form(Form::Child) => open_child(&n, send, window, cx),
        Action::Form(Form::Edit) => open_edit(&n, send, window, cx),
        Action::Pick(p) => open_pick(&data, &n, p, send, window, cx),
        Action::OpenBrowser => {
            let settings = Settings::load(&config_path(&Env::from_process().captain_home()));
            match browser::open(&settings, id, "") {
                Open::Call(c) => run(
                    say.clone(),
                    store.clone(),
                    vec![Call::new(
                        c.method,
                        c.params,
                        t!("浏览器已打开", "Browser opened"),
                    )],
                    cx,
                ),
                Open::Headless(why) => say(why, false, cx),
            }
        }
        Action::OpenEditor => {
            let task = editor::open(store, id, None, None, cx);
            let say = say.clone();
            cx.spawn(async move |cx| {
                let (text, tone) = task.await;
                cx.update(|cx| say(text, tone == Tone::NeedsYou, cx));
            })
            .detach();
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
