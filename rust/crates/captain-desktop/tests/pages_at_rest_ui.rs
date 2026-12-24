//! Pages stay alive once opened, and all of them hear the app's shared news. Two that answer each
//! other's never end: the window hangs at 100% CPU (the PR strips of two task pages, Luke 12/24).
//! Here every page is open beside others, with cards of every kind, and the window must come to rest.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::io::Write as _;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Ask, Data};
use captain_desktop::views::asks::held;
use gpui_kit::TestAppContext;
use serde_json::{Value, json};

const TASKS: [&str; 3] = ["t_root", "t_b", "t_two"];
const KINDS: [&str; 5] = ["event", "permission", "question", "stuck", "plan_review"];

/// Such a loop is inside one update, so no assert after it is ever reached. This ends the program
/// with a word on where, instead of a CI job that runs into its time limit.
fn watch(what: &'static str) -> Sender<()> {
    let (done, wait) = channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
            // Not `eprintln!`: the test program holds that back and it would go down with it.
            let _ = writeln!(
                std::io::stderr(),
                "{what}: the window does not come to rest"
            );
            std::process::abort();
        }
    });
    done
}

/// Every task has a card of every kind; the "event" one is about its failed push.
fn data() -> Data {
    let asks = TASKS.iter().flat_map(|task| {
        KINDS.iter().map(move |kind| Ask {
            id: format!("a_{task}_{kind}"),
            task_id: Some((*task).into()),
            kind: (*kind).into(),
            body: match *kind {
                "event" => format!("Could not push captain/{task} to origin: no network"),
                _ => format!("{kind} of {task}"),
            },
            state: "open".into(),
            ..Ask::default()
        })
    });
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_two", None, "改首页", "running"));
    data.loose_asks = asks.collect();
    data
}

fn prs(params: &Value) -> Value {
    let task = params["id"].as_str().unwrap_or_default();
    json!({"items": [], "failed": [{"taskId": task, "askId": format!("a_{task}_event"),
        "step": "push", "branch": format!("captain/{task}"), "reason": "no network"}]})
}

fn open(cx: &mut TestAppContext) -> support::TestApp {
    let app = support::open_wide(cx, data(), 1280.);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| match method {
                "task.prs" => Ok(prs(params)),
                _ => Ok(json!({"items": []})),
            });
        });
    });
    app
}

/// The daemon's news reaches every page that is alive.
fn news(app: &support::TestApp, cx: &mut TestAppContext) {
    let mut fewer = data();
    fewer.loose_asks.truncate(KINDS.len());
    app.set_data(cx, fewer);
    app.set_data(cx, data());
}

#[gpui_kit::test]
fn task_pages_opened_one_after_another(cx: &mut TestAppContext) {
    let done = watch("task pages");
    let app = open(cx);
    for tab in TaskTab::ALL {
        for task in TASKS {
            let id = task.to_owned();
            app.go(cx, Route::Task { id, tab });
            news(&app, cx);
        }
    }
    // The strips did have cards: without them the pages have nothing to disagree about.
    assert!(cx.update(|cx| held::is_in_strip("a_t_two_event", cx)));
    assert!(!cx.update(|cx| held::is_in_strip("a_t_b_event", cx)));
    let _ = done.send(());
}

#[gpui_kit::test]
fn every_other_page_with_task_pages_behind_it(cx: &mut TestAppContext) {
    let done = watch("all pages");
    let app = open(cx);
    let others = [
        Route::Home,
        Route::NeedsYou,
        Route::Archive,
        Route::Artifacts,
        Route::Connectors,
        Route::NewTask,
        Route::Problems,
        Route::Settings,
        Route::Wiki { slug: None },
    ];
    for page in others {
        app.go(cx, Route::task("t_two"));
        app.go(cx, Route::task("t_root"));
        app.go(cx, page.clone());
        news(&app, cx);
        assert_eq!(app.route(cx), page);
        app.go(cx, Route::task("t_root"));
        cx.update(|cx| held::show("a_t_root_question", cx));
        news(&app, cx);
    }
    let _ = done.send(());
}
