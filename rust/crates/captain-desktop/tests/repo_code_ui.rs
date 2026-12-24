//! Headless tests of the code tab's 整个仓库 mode: the tree, finding by name, and the changes in
//! the open file (Luke 12/23).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/api/a.rs b/src/api/a.rs\n--- a/src/api/a.rs\n+++ b/src/api/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

const NO_LINES: &str = "diff --git a/src/api/a.rs b/src/api/a.rs\nnew file mode 100644\n";

fn diff(params: &Value, view: &str, patch: &str) -> Value {
    json!({"taskId": "t_a", "view": view, "base": null, "head": null, "truncated": false,
        "note": null, "patch": params["path"].as_str().map(|_| patch), "pending": [],
        "overlaps": [], "files": [{"path": "src/api/a.rs", "oldPath": null, "status": "modified",
        "additions": 1, "deletions": 1, "binary": false, "tasks": ["t_a"]}]})
}

fn open(cx: &mut TestAppContext, content: &'static str, view: &'static str) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => {
                        let patch = if content.is_empty() { NO_LINES } else { PATCH };
                        diff(params, view, patch)
                    }
                    "code.tree" => {
                        let mut files = vec!["README.md", "docs/a.md", "src/main.rs"];
                        files.extend((content != "deleted\n").then_some("src/api/a.rs"));
                        json!({"root": {}, "truncated": content == "many\n", "files": files})
                    }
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

/// A row that starts with its folders shows nothing else when they are long.
#[gpui_kit::test]
fn a_found_file_s_name_is_seen_whatever_its_folders(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| {
        w.click("repo-filter", cx);
        w.input("a.rs", cx);
    });
    app.window(cx, |w, _| {
        assert_eq!(w.find(("repo-row-name", 0usize)).label(), Some("a.rs"));
    });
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

/// What is written over the file that is open in both modes.
fn note(cx: &mut TestAppContext, content: &'static str) -> String {
    let app = open(cx, content, "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, _| {
        let note = w.find("repo-file-note").label().map(str::to_owned);
        note.unwrap_or_default()
    })
}

/// The daemon lists only so many files: one that is not among them may still be there.
#[gpui_kit::test]
fn a_name_not_found_in_a_cut_list_is_not_called_missing(cx: &mut TestAppContext) {
    for (content, says) in [
        ("many\n", "前 4 个文件里"),
        ("keep\nnew\n", "没有这个名字的文件"),
    ] {
        let app = open(cx, content, "worktree");
        click(&app, cx, "code-mode-repo");
        app.window(cx, |w, cx| {
            w.click("repo-filter", cx);
            w.input("nothing", cx);
        });
        app.window(cx, |w, _| {
            let note = w.find("repo-note").label().unwrap_or_default().to_owned();
            assert!(note.starts_with(says), "{note}");
        });
    }
}

#[gpui_kit::test]
fn an_empty_new_file_is_called_empty(cx: &mut TestAppContext) {
    assert_eq!(note(cx, ""), "这个文件是空的");
}

/// The text of a file the agent deleted meanwhile stays, and does not pass for the file of now.
#[gpui_kit::test]
fn a_file_that_went_away_says_so(cx: &mut TestAppContext) {
    assert!(note(cx, "deleted\n").contains("已经不在了"));
}

#[gpui_kit::test]
fn a_task_without_a_repository_has_no_second_mode(cx: &mut TestAppContext) {
    let app = open(cx, "", "none");
    app.window(cx, |w, _| assert!(w.try_find("code-mode-repo").is_none()));
}
