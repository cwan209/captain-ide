//! Headless tests of the code tab: files of the node, one file's diff, a subtask not merged yet,
//! and a task without a repository.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::Run;
use captain_desktop::views::code::view::CodeView;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, Global, TestAppContext, Window, WindowHandle, base::Root, px,
    size,
};
use serde_json::{Value, json};

/// The view under test, for asking it things no element shows.
struct Shown(Entity<CodeView>);
impl Global for Shown {}

const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

fn file(path: &str) -> Value {
    json!({"path": path, "oldPath": null, "status": "modified", "additions": 1, "deletions": 1,
        "binary": false, "tasks": ["t_a"]})
}

fn diff(view: &str, path: Option<&str>) -> Value {
    json!({"taskId": "t_a", "view": view, "base": null, "head": null, "truncated": false,
        "note": null, "patch": path.map(|_| PATCH),
        "files": if view == "none" { json!([]) } else { json!([file(if view == "markdown" { "notes/todo.md" } else { "src/a.rs" })]) },
        "pending": if view == "none" { json!([]) } else {
            json!([{"taskId": "t_b", "title": "写测试", "files": [file("tests/a.rs")]}]) },
        "overlaps": []})
}

fn open(cx: &mut TestAppContext, view: &'static str) -> (support::TestApp, WindowHandle<Root>) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => diff(view, params["path"].as_str()),
                    "code.tree" => {
                        json!({"root": {"kind": "worktree", "rev": null, "taskId": null},
                        "files": ["notes/todo.md"], "truncated": false})
                    }
                    "code.read" => {
                        json!({"root": {"kind": "worktree", "rev": null, "taskId": null},
                        "path": "notes/todo.md", "size": 5, "binary": false, "tooLarge": false,
                        "content": "- 买菜"})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    let handle = cx.open_window(
        size(px(1000.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| CodeView::new("t_a", cx));
            cx.set_global(Shown(view.clone()));
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (app, handle)
}

fn with<R>(
    cx: &mut TestAppContext,
    h: WindowHandle<Root>,
    f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
) -> R {
    let out = cx
        .update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    out
}

#[gpui_kit::test]
fn a_file_opens_its_diff_and_an_unmerged_subtask_opens_that_task(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "tree");
    with(cx, h, |w, _| {
        assert_eq!(w.find(("code-row", 0usize)).label(), Some("M src/a.rs"));
        assert_eq!(w.find(("code-row", 1usize)).label(), Some("⏳ 写测试"));
    });
    let before = app.calls(cx).len();
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    // The file first, then the list again: the daemon answers in order.
    let params: Vec<Value> = app.calls(cx)[before..]
        .iter()
        .map(|c| c.params.clone())
        .collect();
    assert_eq!(
        params,
        vec![
            json!({"taskId": "t_a", "path": "src/a.rs"}),
            json!({"taskId": "t_a"})
        ]
    );
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
    with(cx, h, |w, cx| w.click(("code-row", 1usize), cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Code
        }
    );
}

#[gpui_kit::test]
fn a_task_without_a_repository_lists_and_reads_its_files(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "none");
    with(cx, h, |w, _| {
        assert_eq!(w.find(("code-row", 0usize)).label(), Some("notes/todo.md"));
    });
    let before = app.calls(cx).len();
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    let calls = app.calls(cx);
    // A click also lists the files again: they change outside Captain without task events.
    let methods: Vec<&str> = calls[before..].iter().map(|c| c.method.as_str()).collect();
    assert!(methods.contains(&"code.read"), "{methods:?}");
    assert!(methods.contains(&"code.tree"), "{methods:?}");
    // Markdown is there to be read; its source is one click away, and stays the choice.
    with(cx, h, |w, _| {
        assert!(w.try_find("reader-text").is_some());
        assert_eq!(w.find("code-page").selected(), Some(true));
    });
    with(cx, h, |w, cx| w.click("code-source", cx));
    with(cx, h, |w, _| assert!(w.try_find("code-text").is_some()));
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| assert!(w.try_find("reader-text").is_none()));
}

#[gpui_kit::test]
fn a_markdown_diff_can_be_read_as_a_document(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "markdown");
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    // A review starts with the diff.
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
    with(cx, h, |w, cx| w.click("code-page", cx));
    with(cx, h, |w, _| {
        assert!(w.try_find("reader-text").is_some() && w.try_find("code-diff").is_none());
        assert_eq!(w.find("code-split").selected(), Some(false));
    });
    with(cx, h, |w, cx| w.click("code-unified", cx));
    with(cx, h, |w, _| {
        assert!(w.try_find("code-diff").is_some());
        assert_eq!(w.find("code-page").selected(), Some(false));
    });
}

#[gpui_kit::test]
fn files_are_fetched_ahead_so_a_click_shows_the_diff_at_once(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "tree");
    // Fetched ahead once the list arrived, before any click.
    let ahead = app
        .calls(cx)
        .iter()
        .filter(|c| c.params == json!({"taskId": "t_a", "path": "src/a.rs"}))
        .count();
    assert_eq!(ahead, 1);
    // The click shows the kept patch in the same frame, before any reply is handled.
    let shown = cx
        .update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click(("code-row", 0usize), cx);
            w.render_frame(cx);
            w.try_find("code-diff").is_some()
        })
        .unwrap();
    assert!(shown);
    cx.run_until_parked();
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
}

fn editor_target(cx: &mut TestAppContext) -> Option<(String, Option<u32>)> {
    cx.update(|cx| cx.global::<Shown>().0.clone().read(cx).editor_target(cx))
}

#[gpui_kit::test]
fn the_page_can_ask_which_file_to_open_in_the_editor(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "tree");
    assert_eq!(editor_target(cx), None);
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    let (file, line) = editor_target(cx).unwrap();
    assert_eq!(file, "src/a.rs");
    // Not scrolled: the first change, line 2.
    assert_eq!(line, Some(2));
    // The page has the one editor button; the diff keeps only its view switch.
    with(cx, h, |w, _| assert!(w.try_find("code-editor").is_none()));
}

#[gpui_kit::test]
fn both_diff_views_are_named_and_the_current_one_is_marked(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "tree");
    with(cx, h, |w, _| assert!(w.try_find("code-split").is_none()));
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(true));
        assert_eq!(w.find("code-unified").selected(), Some(false));
    });
    with(cx, h, |w, cx| w.click("code-unified", cx));
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(false));
        assert_eq!(w.find("code-unified").selected(), Some(true));
    });
}

/// 900 x 700 with large text: the diff was one letter a line and its switch out of sight (12/23).
#[gpui_kit::test]
fn a_narrow_page_starts_unified_until_someone_picks(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "tree");
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(true));
    });
    let narrow = |cx: &mut TestAppContext, wide: f32| {
        cx.simulate_window_resize(h.into(), size(px(wide), px(600.)));
        with(cx, h, |_, _| ());
        with(cx, h, |_, _| ());
    };
    narrow(cx, 640.);
    with(cx, h, |w, cx| {
        assert_eq!(w.find("code-unified").selected(), Some(true));
        assert!(w.find("code-unified").bounds().right() <= px(640.));
        w.click("code-split", cx);
    });
    narrow(cx, 660.);
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(true));
    });
}

fn list_asks(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    let list = json!({"taskId": "t_a"});
    app.calls(cx)
        .iter()
        .filter(|c| c.method == "code.diff" && c.params == list)
        .count()
}

/// A restored task's files come back just after its own event (Mac mini 12/22): the event that
/// follows within the pause must still bring the list up to date.
#[gpui_kit::test]
fn an_event_right_after_the_last_ask_is_not_missed(cx: &mut TestAppContext) {
    let (app, _h) = open(cx, "tree");
    assert_eq!(list_asks(&app, cx), 1);
    for n in 1..=3 {
        let mut d = support::sample();
        d.bumps.insert("task".into(), n);
        app.set_data(cx, d);
    }
    assert_eq!(list_asks(&app, cx), 1, "not once per event");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(list_asks(&app, cx), 2);
}

/// Files can change with no event at all: opening the tab, or "look at the changes" with the tab
/// open already, asks again.
#[gpui_kit::test]
fn opening_the_code_tab_asks_for_the_list_again(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let to = |tab| Route::Task {
        id: "t_a".into(),
        tab,
    };
    app.go(cx, to(TaskTab::Code));
    app.window(cx, |_, _| ());
    let first = list_asks(&app, cx);
    assert!(first >= 1);
    app.go(cx, to(TaskTab::Work));
    app.go(cx, to(TaskTab::Code));
    assert_eq!(list_asks(&app, cx), first + 1);
    cx.update(|cx| captain_desktop::app::nav::look(to(TaskTab::Code), cx));
    cx.run_until_parked();
    assert_eq!(list_asks(&app, cx), first + 2);
}

/// A window whose daemon answers with whatever diff the test sets.
fn open_live(cx: &mut TestAppContext, first: Value) -> (Rc<RefCell<Value>>, WindowHandle<Root>) {
    let (app, h) = open(cx, "worktree");
    let now = Rc::new(RefCell::new(first));
    let answer = now.clone();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                let mut d = answer.borrow().clone();
                if params["path"].is_null() {
                    d["patch"] = Value::Null;
                }
                Ok(if method == "code.diff" { d } else { json!({}) })
            });
        });
    });
    (now, h)
}

/// What an event, or coming back to the tab, does.
fn again(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let view = cx.global::<Shown>().0.clone();
        view.update(cx, |v, cx| v.refresh(true, cx));
    });
    cx.run_until_parked();
}

/// P51: the open diff used to stay as it was when it was clicked.
#[gpui_kit::test]
fn the_open_diff_follows_the_file(cx: &mut TestAppContext) {
    let (now, h) = open_live(cx, diff("worktree", Some("src/a.rs")));
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    assert_eq!(editor_target(cx).unwrap().1, Some(2));
    // The same counts in the list, other text: only asking for the file again shows it.
    let moved = PATCH.replace("@@ -1,2 +1,2 @@", "@@ -7,2 +7,2 @@");
    now.borrow_mut()["patch"] = json!(moved);
    again(cx);
    assert_eq!(editor_target(cx).unwrap().1, Some(8));
    // Out of the diff, then back in it.
    now.borrow_mut()["files"] = json!([]);
    again(cx);
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_none()));
    now.borrow_mut()["files"] = json!([file("src/a.rs")]);
    again(cx);
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
}

/// The person reads far down while the agent writes: the diff must not jump to its start.
#[gpui_kit::test]
fn a_diff_that_changes_keeps_its_place(cx: &mut TestAppContext) {
    let long = |last: &str| {
        let lines = "+line\n".repeat(399);
        json!(format!(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,400 @@\n{lines}+{last}\n"
        ))
    };
    let mut d = diff("worktree", Some("src/a.rs"));
    d["patch"] = long("a");
    let (now, h) = open_live(cx, d);
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, cx| {
        let by = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
        w.scroll("code-diff", by, cx);
    });
    with(cx, h, |_, _| ());
    let before = editor_target(cx).unwrap().1.unwrap();
    assert!(before > 20, "{before}");
    now.borrow_mut()["patch"] = long("b");
    again(cx);
    with(cx, h, |_, _| ());
    assert_eq!(editor_target(cx).unwrap().1, Some(before));
}

/// P53, P54: what the daemon leaves out is said, and a patch cut in the middle still shows.
#[gpui_kit::test]
fn a_cut_diff_shows_its_first_part_and_says_so(cx: &mut TestAppContext) {
    let mut d = diff("worktree", Some("src/a.rs"));
    with_cut(&mut d);
    let (_now, h) = open_live(cx, d);
    again(cx);
    with(cx, h, |w, cx| {
        assert!(w.try_find("code-cut").is_none());
        w.click(("code-row", 0usize), cx);
    });
    with(cx, h, |w, _| {
        assert!(w.try_find("code-diff").is_some());
        assert!(w.try_find("code-cut").is_some());
    });
}

/// A minified file is one line of megabytes: the page said both that the change was cut and that
/// there was none (12/23).
#[gpui_kit::test]
fn a_diff_cut_in_its_first_line_does_not_say_nothing_changed(cx: &mut TestAppContext) {
    let mut d = diff("worktree", Some("src/a.rs"));
    d["truncated"] = json!(true);
    d["patch"] = json!(PATCH.split("@@").next().unwrap().to_owned() + "@@ -1 +1 @@\n-var a=1;var");
    let (_now, h) = open_live(cx, d);
    again(cx);
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| {
        assert!(w.try_find("code-diff").is_none());
        assert!(w.try_find("code-cut").is_some());
    });
}

/// GitHub warns about these too: `evil` was shown as `live` with nothing said (12/23).
#[gpui_kit::test]
fn a_line_with_hidden_order_characters_is_pointed_out(cx: &mut TestAppContext) {
    let mut d = diff("worktree", Some("src/a.rs"));
    let (now, h) = open_live(cx, d.clone());
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| assert!(w.try_find("code-flipped").is_none()));
    d["patch"] = json!(PATCH.replace("+new", "+\u{202e}new"));
    *now.borrow_mut() = d;
    again(cx);
    with(cx, h, |w, _| assert!(w.try_find("code-flipped").is_some()));
}

fn with_cut(d: &mut Value) {
    d["truncated"] = json!(true);
    d["patch"] = json!(PATCH.replace("+1,2 @@", "+1,900 @@") + "+hal");
}

/// An agent's edits come with no event, and its commits only when its turn ends: while it works
/// the open tab asks by itself. Not once the agent has stopped, nor behind another tab.
#[gpui_kit::test]
fn the_list_is_kept_current_while_an_agent_works(cx: &mut TestAppContext) {
    let mut d = support::sample();
    let run = |status: &str| Run {
        id: "r_1".into(),
        task_id: Some("t_a".into()),
        state: "working".into(),
        agent_status: Some(status.into()),
        ..Run::default()
    };
    d.runs.insert("r_1".into(), run("done"));
    let idle = d.clone();
    d.runs.insert("r_1".into(), run("working"));
    let app = support::open(cx, d);
    let to = |tab| Route::Task {
        id: "t_a".into(),
        tab,
    };
    app.go(cx, to(TaskTab::Code));
    app.window(cx, |_, _| ());
    let pass = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    };
    let first = list_asks(&app, cx);
    pass(cx);
    assert_eq!(list_asks(&app, cx), first + 1);
    app.go(cx, to(TaskTab::Work));
    pass(cx);
    assert_eq!(list_asks(&app, cx), first + 1, "nobody is looking");
    app.go(cx, to(TaskTab::Code));
    pass(cx);
    let before = list_asks(&app, cx);
    app.set_data(cx, idle);
    pass(cx);
    let after = list_asks(&app, cx);
    assert_eq!(after, before + 1, "what the end of the turn wrote");
    pass(cx);
    assert_eq!(list_asks(&app, cx), after, "nobody is working");
}

/// Lines the agent adds above what the person reads do not push it out of sight.
#[gpui_kit::test]
fn a_diff_that_grows_above_keeps_the_text_in_view(cx: &mut TestAppContext) {
    let long = |above: usize| {
        let lines: String = (0..above)
            .map(|n| format!("+new {n}\n"))
            .chain((0..400).map(|n| format!("+line {n}\n")))
            .collect();
        json!(format!(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,{} @@\n{lines}",
            400 + above
        ))
    };
    let mut d = diff("worktree", Some("src/a.rs"));
    d["patch"] = long(0);
    let (now, h) = open_live(cx, d);
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, cx| {
        let by = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
        w.scroll("code-diff", by, cx);
    });
    with(cx, h, |_, _| ());
    let before = editor_target(cx).unwrap().1.unwrap();
    // More than once: the place must not slip a little each time.
    for above in [30, 33, 36, 39] {
        now.borrow_mut()["patch"] = long(above);
        again(cx);
        with(cx, h, |_, _| ());
        let line = u32::try_from(above).unwrap();
        assert_eq!(editor_target(cx).unwrap().1, Some(before + line));
    }
}
