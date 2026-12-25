//! The task right-click menu in the sidebar, on the task page's title and on the tree diagram: P's shared menu
//! (`views::task::menu`), run here.
//! Daemon calls go in order and stop at the first failure; a form or a picker opens right here, as
//! on the task page (#670: it only opened the page, so 加子任务… seemed to do nothing). The trial
//! chooser opens on the task's own page. The sidebar is the only task tree beside a task's
//! terminal (Luke 12/21), so every menu entry has to work from here, the browser too.

use std::rc::Rc;

use captain_client::Env;
use gpui_kit::{App, AppContext as _, Entity, Window};

use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::t;
use crate::ui::menu::Build;
use crate::ui::tone::Tone;
use crate::views::failed;
use crate::views::settings::browser::{self, Open};
use crate::views::settings::{Settings, config_path};
use crate::views::task::editor;
use crate::views::task::form_state::{FormSend, Tell};
use crate::views::task::forms_view::{Send, open_child, open_edit, open_pick, open_rerun};
use crate::views::task::leftovers_view;
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{Action, Call, Form, action, ui_menu};
use crate::views::task::repo_view::open_repo;
use crate::views::task::run::{Outcome, outcome};
use crate::views::task::still_ships_view;

/// Where a pick's outcome goes: the text, and whether it failed.
pub type Say = Rc<dyn Fn(String, bool, &mut App)>;

/// Task `id`'s menu, made when it opens.
#[must_use]
pub fn of(store: &Entity<Store>, id: &str) -> Build {
    let (store, id) = (store.clone(), id.to_owned());
    Rc::new(move |cx| {
        let d = store.read(cx).data();
        Rc::new(d.node(&id).map(|n| ui_menu(d, n)).unwrap_or_default())
    })
}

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
    let send: Send = Rc::new(move |calls, window, cx| {
        run(say2.clone(), store2.clone(), calls, None, window, cx);
    });
    let (say2, store2) = (say.clone(), store.clone());
    let form: FormSend = Rc::new(move |calls, tell, window, cx| {
        run(say2.clone(), store2.clone(), calls, Some(tell), window, cx);
    });
    match action(&data, &n, item) {
        Action::Calls(calls) => run(say.clone(), store.clone(), calls, None, window, cx),
        Action::Form(Form::Rerun) => open_rerun(store, &n, form, window, cx),
        Action::Form(Form::Child) => open_child(&n, form, window, cx),
        Action::Form(Form::Edit) if n.text_cut => {
            edit_whole(say.clone(), store, id, form, window, cx);
        }
        Action::Form(Form::Edit) => open_edit(store, &n, form, window, cx),
        Action::Form(Form::Repo) => open_repo(&data, &n, send, window, cx),
        Action::Pick(p) => open_pick(&data, &n, p, send, window, cx),
        Action::OpenBrowser => {
            let settings = Settings::load(&config_path(&Env::from_process().captain_home()));
            match browser::open(&settings, id, "") {
                Open::Call(c) => {
                    say(browser::opening().to_owned(), false, cx);
                    let call = Call::new(c.method, c.params, browser::opened());
                    run(say.clone(), store.clone(), vec![call], None, window, cx);
                }
                Open::Headless(why) => say(why, false, cx),
            }
        }
        Action::OpenEditor => {
            let task = editor::open(store, id, None, None, cx);
            let say = say.clone();
            cx.spawn(async move |cx| {
                let (text, tone) = task.await;
                cx.update(|cx| say(text, tone == Tone::Failed, cx));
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

/// The edit form of a task the list holds only the start of: read it whole first, or saving would
/// drop the rest.
fn edit_whole(
    say: Say,
    store: &Entity<Store>,
    id: &str,
    form: FormSend,
    window: &Window,
    cx: &mut App,
) {
    let window = window.window_handle();
    let store = store.clone();
    let task = store.read(cx).read_task(id, cx);
    cx.spawn(async move |cx| match task.await {
        Ok(n) => {
            let _ = cx.update_window(window, |_, window, cx| {
                open_edit(&store, &n, form, window, cx);
            });
        }
        Err(e) => cx.update(|cx| {
            let text = failed(t!("打开编辑", "Opening the form"), &e);
            say(text, true, cx);
        }),
    })
    .detach();
}

/// `tell`: the form that asked, still open until this worked.
fn run(
    say: Say,
    store: Entity<Store>,
    calls: Vec<Call>,
    tell: Option<Tell>,
    window: &Window,
    cx: &mut App,
) {
    let window = window.window_handle();
    let archived: Vec<String> = (calls.iter())
        .filter(|c| c.method == "task.archive")
        .filter_map(|c| c.params["id"].as_str().map(str::to_owned))
        .collect();
    // Before the first request: the daemon stops the tree's agents first, and until then nothing
    // showed that the click was taken.
    store.update(cx, |s, cx| {
        for id in &archived {
            s.archiving(id, cx);
        }
    });
    // Claude gets a few seconds to close by itself, and nothing moved meanwhile (Mac mini 12/22).
    if calls.iter().any(|c| c.method == "run.stop") {
        say(t!("正在停止…", "Stopping…").to_owned(), false, cx);
    } else if !archived.is_empty() {
        // Why the last try failed is no longer true.
        say(String::new(), false, cx);
    }
    let task = outcome(&store, calls, cx);
    cx.spawn(async move |cx| {
        let outcome = task.await;
        if matches!(
            outcome,
            Outcome::Notice(_, Tone::Failed) | Outcome::Leftovers(..)
        ) {
            store.update(cx, |s, cx| {
                for id in &archived {
                    s.archive_failed(id, cx);
                }
            });
        }
        if let Some(tell) = tell {
            let how = match &outcome {
                Outcome::Notice(why, Tone::Failed) => Err(why.clone()),
                _ => Ok(()),
            };
            let failed = how.is_err();
            let shown = cx.update_window(window, |_, window, cx| tell(how, window, cx));
            if failed && shown.unwrap_or(false) {
                return;
            }
        }
        match outcome {
            Outcome::Notice(text, tone) => cx.update(|cx| say(text, tone == Tone::Failed, cx)),
            Outcome::Leftovers(left, call) => {
                cx.update(|cx| say(String::new(), false, cx));
                let _ = cx.update_window(window, |_, window, cx| {
                    let send: Send = Rc::new(move |calls, window, cx| {
                        run(say.clone(), store.clone(), calls, None, window, cx);
                    });
                    leftovers_view::open(left, &call, send, window, cx);
                });
            }
            Outcome::Ships(text, ships, call) => {
                cx.update(|cx| say(text, false, cx));
                let _ = cx.update_window(window, |_, window, cx| {
                    still_ships_view::open(&ships, &call, window, cx);
                });
            }
            Outcome::Quiet => cx.update(|cx| say(String::new(), false, cx)),
        }
    })
    .detach();
}
