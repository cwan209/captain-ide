//! Headless tests of the code tab's 整个仓库 mode: the tree, finding by name, and the changes in
//! the open file (Luke 12/23).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::test::{ClickOptions, TestWindowExt as _};
use gpui_kit::{Modifiers, TestAppContext, point, px};
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/api/a.rs b/src/api/a.rs\n--- a/src/api/a.rs\n+++ b/src/api/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

const NO_LINES: &str = "diff --git a/src/api/a.rs b/src/api/a.rs\nnew file mode 100644\n";

fn diff(params: &Value, view: &str, patch: &str) -> Value {
    json!({"taskId": "t_a", "view": view, "base": null, "head": null, "truncated": false,
        "note": null, "patch": params["path"].as_str().map(|_| patch), "pending": [],
        "overlaps": [], "files": [{"path": "src/api/a.rs", "oldPath": null, "status": "modified",
        "additions": 1, "deletions": 1, "binary": false, "tasks": ["t_a"]}]})
}

/// One name wide enough to click without knowing the font.
const CALL: &str = "call_a_name_that_is_wide_enough_to_click();\n";

/// `call…` is defined once, in b.rs; the plain words are in two files.
fn search(params: &Value) -> Value {
    let query = params["query"].as_str().unwrap();
    let line =
        |path: &str, line: u32, text: &str| json!({"path": path, "line": line, "text": text});
    let items = match (query.contains("func"), params["regex"] == true) {
        (true, _) if query.contains("call_a") => vec![line("src/api/b.rs", 40, "fn call_a_n() {")],
        (_, true) => vec![],
        _ => vec![
            line("README.md", 1, "  plain words"),
            line("docs/a.md", 1, "plain"),
        ],
    };
    json!({"root": {}, "engine": "git-grep", "truncated": false, "items": items})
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
                        let text = match params["path"].as_str() {
                            _ if changed => content.to_owned(),
                            Some("src/main.rs") => CALL.repeat(12),
                            Some("src/api/b.rs") => "line\n".repeat(80),
                            _ => "plain\n".to_owned(),
                        };
                        let binary = content == "binary\n" && !changed;
                        json!({"root": {}, "path": params["path"], "size": 9, "binary": binary,
                            "tooLarge": false, "content": text})
                    }
                    "code.search" => search(params),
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

/// A list the daemon cut short does not say that a file is not there, and has what was changed.
#[gpui_kit::test]
fn a_list_cut_short_says_so_and_holds_the_changes(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "code.diff" => diff(params, "worktree", PATCH),
                    "code.tree" => json!({"root": {}, "truncated": true, "files": ["README.md"]}),
                    _ => json!({}),
                })
            });
        });
    });
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| {
        w.click("repo-filter", cx);
        w.input("a.rs", cx);
    });
    assert_eq!(rows(&app, cx), ["src/api/a.rs"]);
    app.window(cx, |w, cx| w.input("nothing", cx));
    app.window(cx, |w, _| {
        let note = w.find("repo-note");
        assert_eq!(
            note.label(),
            Some("前 2 个文件里没有这个名字；文件太多，后面的没有列出")
        );
    });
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

#[gpui_kit::test]
fn a_file_that_cannot_be_shown_has_a_way_back(cx: &mut TestAppContext) {
    let app = open(cx, "binary\n", "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| w.click(("repo-row", 5usize), cx));
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| assert!(w.try_find("repo-file").is_none()));
    click(&app, cx, "repo-back");
    app.window(cx, |w, _| {
        assert_eq!(w.find("repo-file").label(), Some("src/api/a.rs"));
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

fn file(app: &support::TestApp, cx: &mut TestAppContext) -> String {
    app.window(cx, |w, _| w.find("repo-file").label().unwrap().to_owned())
}

#[gpui_kit::test]
fn a_name_goes_to_its_definition_and_back(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| {
        w.click("repo-filter", cx);
        w.input("main", cx);
        w.press("enter", cx);
    });
    app.window(cx, |_, _| ());
    let at = ClickOptions::new().with_offset(point(px(180.), px(100.)));
    // A plain click only puts the cursor there.
    app.window(cx, |w, cx| w.click_with_options("repo-file", at, cx));
    assert_eq!(file(&app, cx), "src/main.rs");
    let at = at.with_modifiers(cx.update(|cx| Modifiers::secondary_key(cx)));
    app.window(cx, |w, cx| w.click_with_options("repo-file", at, cx));
    app.window(cx, |_, _| ());
    assert_eq!(file(&app, cx), "src/api/b.rs");
    click(&app, cx, "repo-back");
    assert_eq!(file(&app, cx), "src/main.rs");
    click(&app, cx, "repo-ahead");
    assert_eq!(file(&app, cx), "src/api/b.rs");
}

#[gpui_kit::test]
fn the_text_of_the_files_is_searched_too(cx: &mut TestAppContext) {
    let app = open(cx, "keep\nnew\n", "worktree");
    click(&app, cx, "code-mode-repo");
    app.window(cx, |w, cx| {
        w.click("repo-filter", cx);
        w.input("plain", cx);
    });
    // No file is called that: Enter searches the text, as the button does.
    app.window(cx, |w, cx| w.press("enter", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find(("repo-place", 0usize)).label(), Some("README.md:1"));
    });
    app.window(cx, |w, cx| w.click(("repo-place", 1usize), cx));
    app.window(cx, |_, _| ());
    assert_eq!(file(&app, cx), "docs/a.md");
    // The list stays for the next one, until it is closed.
    app.window(cx, |w, _| assert!(w.try_find("repo-places").is_some()));
    click(&app, cx, "repo-places-close");
    app.window(cx, |w, _| assert!(w.try_find("repo-places").is_none()));
}

#[gpui_kit::test]
fn a_patch_file_is_drawn_as_the_diff_it_holds(cx: &mut TestAppContext) {
    let app = open(cx, PATCH, "worktree");
    app.window(cx, |w, cx| w.click(("code-row", 0usize), cx));
    click(&app, cx, "code-mode-repo");
    let has =
        |cx: &mut TestAppContext, id: &'static str| app.window(cx, |w, _| w.try_find(id).is_some());
    assert!(has(cx, "patch-diff") && has(cx, "repo-next"));
    click(&app, cx, "repo-raw");
    assert!(has(cx, "repo-file") && !has(cx, "patch-diff"));
    click(&app, cx, "repo-raw");
    assert!(has(cx, "patch-diff"));
}
