//! Headless tests of the code tab's 整个仓库 mode: the tree, finding by name, and the changes in
//! the open file (Luke 12/23).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/api/a.rs b/src/api/a.rs\n--- a/src/api/a.rs\n+++ b/src/api/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

fn diff(params: &Value, view: &str) -> Value {
    json!({"taskId": "t_a", "view": view, "base": null, "head": null, "truncated": false,
        "note": null, "patch": params["path"].as_str().map(|_| PATCH), "pending": [],
        "overlaps": [], "files": [{"path": "src/api/a.rs", "oldPath": null, "status": "modified",
        "additions": 1, "deletions": 1, "binary": false, "tasks": ["t_a"]}]})
}

fn open(cx: &mut TestAppContext, content: &'static str, view: &'static str) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => diff(params, view),
                    "code.tree" => json!({"root": {}, "truncated": false,
                        "files": ["README.md", "docs/a.md", "src/api/a.rs", "src/main.rs"]}),
                    "code.read" => {
                        let changed = params["path"] == "src/api/a.rs";
                        let text = if changed { content } else { "plain\n" };
                        json!({"root": {}, "path": params["path"], "size": 9, "binary": false,
                            "tooLarge": false, "content": text})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    app.go(
        cx,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Code,
        },
    );
    app.window(cx, |_, _| ());
    app
}

fn click(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) {
    app.window(cx, |w, cx| w.click(id, cx));
    app.window(cx, |_, _| ());
}

fn rows(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.window(cx, |w, _| {
        (0..20usize)
            .map_while(|i| Some(w.try_find(("repo-row", i))?.label()?.to_owned()))
            .collect()
    })
}

#[gpui_kit::test]
fn the_file_open_in_the_diff_is_open_in_the_repository(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\nrest\n", "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    // Its folders are open, the others shut.
    assert_eq!(
        rows(&app, cx),
        ["docs", "src", "api", "a.rs", "main.rs", "README.md"]
    );
    app.window(cx, |w, _| {
        assert_eq!(w.find(("repo-row", 3usize)).selected(), Some(true));
        assert_eq!(w.find("repo-file").label(), Some("src/api/a.rs"));
        assert!(w.try_find("repo-next").is_some());
        assert!(w.try_find("code-diff").is_none());
    });
    // A folder opens, and a file without changes has nothing to step through.
    app.window(cx, |w, cx| w.click(("repo-row", 0usize), cx));
    app.window(cx, |w, cx| w.click(("repo-row", 1usize), cx));
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        assert_eq!(w.find("repo-file").label(), Some("docs/a.md"));
        assert!(w.try_find("repo-next").is_none());
    });
    click(&app, cx, "code-mode-changes");
    app.window(cx, |w, _| assert!(w.try_find("code-diff").is_some()));
}

#[gpui_kit::test]
fn a_name_finds_a_file_and_enter_opens_it(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| {
        w.click("repo-filter", cx);
        w.input("MAIN", cx);
    });
    assert_eq!(rows(&app, cx), ["src/main.rs"]);
    app.window(cx, |w, cx| w.press("enter", cx));
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        assert_eq!(w.find("repo-file").label(), Some("src/main.rs"));
    });
    app.window(cx, |w, cx| w.input("nothing", cx));
    assert_eq!(rows(&app, cx), Vec::<String>::new());
    app.window(cx, |w, _| assert!(w.try_find("repo-note").is_some()));
}

/// The file moved on between the two reads: shown as it is, and it says the changes are missing.
#[gpui_kit::test]
fn changes_that_do_not_fit_the_file_are_not_marked(cx: &mut TestAppContext) {
    let app = open(cx, "something else\n", "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, _| {
        assert_eq!(w.find("repo-file").label(), Some("src/api/a.rs"));
        assert!(w.try_find("repo-file-note").is_some());
        assert!(w.try_find("repo-next").is_none());
    });
}

/// Added empty, or only renamed: "the lines can't be marked" sent the person to look for some.
#[gpui_kit::test]
fn a_change_without_lines_needs_no_word(cx: &mut TestAppContext) {
    let app = open(cx, "", "worktree");
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "code.diff" => {
                        let mut d = diff(params, "worktree");
                        if d["patch"].is_string() {
                            d["patch"] =
                                "diff --git a/src/api/a.rs b/src/api/a.rs\nnew file mode 100644\n"
                                    .into();
                        }
                        d
                    }
                    "code.tree" => {
                        json!({"root": {}, "truncated": false, "files": ["src/api/a.rs"]})
                    }
                    "code.read" => json!({"root": {}, "path": params["path"], "size": 0,
                        "binary": false, "tooLarge": false, "content": ""}),
                    _ => json!({}),
                })
            });
        });
    });
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, _| {
        assert_eq!(w.find("repo-file").label(), Some("src/api/a.rs"));
        assert!(w.try_find("repo-file-note").is_none());
    });
}

/// It stayed on screen as it last was, with nothing that said so.
#[gpui_kit::test]
fn an_open_file_that_is_deleted_goes(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, _| assert!(w.try_find("repo-file").is_some()));
    let refuse = |code, app: &support::TestApp, cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.store.update(cx, |s, _| {
                s.answer_with(move |method, params| match method {
                    "code.diff" => Ok(diff(params, "worktree")),
                    "code.read" => Err(CaptainError::new(code, "no such file: src/api/a.rs")),
                    _ => Ok(json!({"root": {}, "truncated": false, "files": ["src/main.rs"]})),
                });
            });
        });
        click(app, cx, "code-mode-changes");
        click(app, cx, "code-mode-repo");
        app.window(cx, |w, _| w.try_find("repo-file").is_some())
    };
    assert!(refuse(ErrorCode::DaemonUnavailable, &app, cx));
    assert!(!refuse(ErrorCode::NotFound, &app, cx));
}

#[gpui_kit::test]
fn a_task_without_a_repository_has_no_second_mode(cx: &mut TestAppContext) {
    let app = open(cx, "", "none");
    app.window(cx, |w, _| assert!(w.try_find("code-mode-repo").is_none()));
}
